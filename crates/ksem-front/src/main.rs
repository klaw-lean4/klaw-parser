//! `ksem-front` CLI:
//! - `ksem-front run [--jobs N]`: 표준 입력 JSONL 요청을 줄마다 처리해 동일 순서로 표준 출력에 쓴다.
//! - `ksem-front sentence-ir [--input FILE|-] [--out FILE|-] [--jobs N] [--producer NAME] [--require-all-parsed]`:
//!   `klaw.spec.v1.ast` 스트림을 읽어 단위 보존(`input_units == ok + failed + skipped`)을 검증하고
//!   `klaw.spec.v1.sentence_ir` 스트림을 원자적으로 방출한다.
//!   `--out` 이 원자적 교체 대상을 정규 파일에만 허용한다(심볼릭 링크·디바이스·디렉터리는 거부, 표준출력은 `--out -`).
//! - `ksem-front verify-ir [--input FILE|-] [--expected-units N] [--require-all-parsed]`:
//!   `klaw.spec.v1.sentence_ir` 스트림의 헤더·행 수·비공허·단위 보존 등식을 검증한다.
use ksem_front::sentence_ir::{
    emit_sentence_ir_stream, ensure_all_parsed, read_sentence_ir_reader, SentenceIrError,
    SENTENCE_IR_PRODUCER,
};
use rayon::prelude::*;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const USAGE: &str = "\
쓰기: ksem-front run [--jobs N] < 요청.jsonl > 결과.jsonl
      ksem-front sentence-ir [--input FILE|-] [--out FILE|-] [--jobs N] [--producer NAME] [--require-all-parsed]
      ksem-front verify-ir [--input FILE|-] [--expected-units N] [--require-all-parsed]";
/// 스레드 수 상한. 다른 바이너리(`klaw-xml`·`klaw-knp`)와 같은 값이다(#904).
const MAX_JOBS: usize = 1024;
static SINK_SEQ: AtomicU64 = AtomicU64::new(0);

/// 사용법을 stderr 에 안내하고 종료 코드 2로 거부한다(패닉 금지).
fn usage_error(msg: &str) -> ! {
    eprintln!("{msg}\n{USAGE}");
    std::process::exit(2);
}

fn data_error(err: impl std::fmt::Display) -> ! {
    eprintln!("ksem-front: {err}");
    std::process::exit(1);
}

/// 표준 입력에 지금 바로 읽을 수 있는 데이터(또는 EOF)가 있는지 논블로킹으로 본다.
/// 대화형 호출자가 한 줄을 보내고 응답을 기다릴 때 다음 줄을 기다리며 멈추지 않게 한다(#904).
#[cfg(unix)]
fn stdin_ready_now() -> bool {
    #[cfg(target_vendor = "apple")]
    type Nfds = u32;
    #[cfg(not(target_vendor = "apple"))]
    type Nfds = std::ffi::c_ulong;
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    extern "C" {
        fn poll(fds: *mut PollFd, nfds: Nfds, timeout: i32) -> i32;
    }
    const POLLIN: i16 = 0x001;
    let mut p = PollFd {
        fd: 0,
        events: POLLIN,
        revents: 0,
    };
    unsafe { poll(&mut p, 1, 0) > 0 }
}

#[cfg(not(unix))]
fn stdin_ready_now() -> bool {
    // 비Unix 에서는 준비 여부를 알 수 없으므로 버퍼가 비었으면 창을 flush 한다.
    // true 상수는 대화형 flush 를 무력화한다 (#904).
    false
}

/// argv 를 UTF-8 로 읽는다. 비UTF-8 인자는 패닉(101)이 아니라 사용법 오류(2)다(#904).
fn args_utf8() -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.into_string() {
            Ok(s) => out.push(s),
            Err(os) => {
                return Err(format!(
                    "인자가 UTF-8 이 아닙니다: {}",
                    os.to_string_lossy()
                ))
            }
        }
    }
    Ok(out)
}

fn parse_jobs_value(v: &str) -> usize {
    match v.parse::<usize>() {
        Ok(n) if n > 0 && n <= MAX_JOBS => n,
        Ok(n) if n > MAX_JOBS => usage_error(&format!("--jobs 상한({MAX_JOBS})을 넘었습니다: {n}")),
        _ => usage_error(&format!(
            "잘못된 --jobs 값: {v} (1..={MAX_JOBS} 정수 N 필요)"
        )),
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            if x.dev() == y.dev() && x.ino() == y.ino() {
                return true;
            }
        }
    }
    if let (Ok(x), Ok(y)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return x == y;
    }
    normalize_path(a) == normalize_path(b)
}

fn normalize_path(p: &Path) -> PathBuf {
    let parent = match p.parent() {
        Some(x) if !x.as_os_str().is_empty() => x,
        _ => Path::new("."),
    };
    let base = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    match p.file_name() {
        Some(f) => base.join(f),
        None => base,
    }
}

struct AtomicFileSink {
    writer: Option<BufWriter<File>>,
    tmp_path: Option<PathBuf>,
    dst_path: PathBuf,
}

/// `--out` 대상은 원자적 `rename` 교체가 안전한 **정규 파일**(또는 아직 없는 경로)만 허용한다.
/// - 심볼릭 링크: `rename` 이 링크를 따라가지 않고 링크 자체를 일반 파일로 바꿔 버리므로 거부한다.
/// - 디렉터리: 교체 대상이 될 수 없다.
/// - `/dev/null` 같은 비정규 파일(디바이스·FIFO·소켓): `rename` 으로 교체할 대상이 아니다.
fn validate_output_target(dst: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dst) {
        Ok(m) => {
            let ft = m.file_type();
            if ft.is_symlink() {
                return Err(format!(
                    "출력 경로 {}: 심볼릭 링크입니다. 원자적 교체는 링크를 따라가지 않고 링크 자체를 일반 파일로 바꾸므로 거부합니다. 링크 대상을 지정하거나 --out - 로 표준출력을 쓰세요",
                    dst.display()
                ));
            }
            if ft.is_dir() {
                return Err(format!("출력 경로 {}: 디렉터리입니다", dst.display()));
            }
            if !ft.is_file() {
                return Err(format!(
                    "출력 경로 {}: 정규 파일이 아닙니다. --out - 로 표준출력을 쓰세요",
                    dst.display()
                ));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("출력 경로 확인 실패 ({}): {e}", dst.display())),
    }
}

impl AtomicFileSink {
    fn create(dst: &Path) -> Result<Self, String> {
        validate_output_target(dst)?;
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("출력 디렉터리 생성 실패 ({}): {e}", parent.display()))?;
            }
        }
        let pid = std::process::id();
        for _ in 0..1000 {
            let seq = SINK_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mut name = OsString::from(".");
            if let Some(n) = dst.file_name() {
                name.push(n);
            } else {
                return Err(format!("잘못된 출력 파일 경로: {}", dst.display()));
            }
            name.push(format!(".{pid}.{seq}.{nanos}.tmp"));
            let cand = match dst.parent() {
                Some(d) if !d.as_os_str().is_empty() => d.join(name),
                _ => PathBuf::from(name),
            };
            match OpenOptions::new().write(true).create_new(true).open(&cand) {
                Ok(f) => {
                    return Ok(Self {
                        writer: Some(BufWriter::new(f)),
                        tmp_path: Some(cand),
                        dst_path: dst.to_path_buf(),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("임시 파일 생성 실패 ({}): {e}", dst.display())),
            }
        }
        Err(format!("임시 파일 이름 할당 실패: {}", dst.display()))
    }

    fn writer_mut(&mut self) -> &mut BufWriter<File> {
        self.writer.as_mut().expect("AtomicFileSink writer active")
    }

    fn commit(mut self) -> Result<(), String> {
        let mut bw = self.writer.take().ok_or("출력 스트림이 이미 닫혔습니다")?;
        bw.flush().map_err(|e| format!("출력 flush 실패: {e}"))?;
        let file = bw
            .into_inner()
            .map_err(|e| format!("출력 버퍼 확정 실패: {}", e.error()))?;
        file.sync_all()
            .map_err(|e| format!("출력 fsync 실패: {e}"))?;
        drop(file);

        // `create` 이후 `rename` 직전에 대상이 링크·디바이스로 바뀐 경우를 한 번 더 걸러내는 방어선이다.
        // 다만 `validate_output_target` 과 `rename` 사이 TOCTOU 창은 좁힐 뿐 제거하지 못한다.
        // `rename` 은 심볼릭 링크를 따라가지 않고 링크 항목 자체를 교체하므로 링크 대상 파일은 오염되지 않는다.
        // 부모 디렉터리가 심볼릭 링크인 경로·하드링크 분리는 이 검증의 범위 밖이다.
        // `rename` 후 부모 디렉터리 fsync 는 아래에서 수행한다(INV-07).
        validate_output_target(&self.dst_path)?;
        let tmp = self.tmp_path.take().expect("tmp_path active");
        if let Err(e) = std::fs::rename(&tmp, &self.dst_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!(
                "출력 원자 교체 실패 ({}): {e}",
                self.dst_path.display()
            ));
        }
        // rename 내구성: 부모 디렉터리의 디렉터리 항목 변경도 fsync 한다 (unix 한정, INV-07).
        #[cfg(unix)]
        if let Some(parent) = self.dst_path.parent() {
            let parent_is_empty = parent.as_os_str().is_empty();
            if !parent_is_empty {
                match std::fs::File::open(parent) {
                    Ok(dir) => {
                        let _ = dir.sync_all();
                    }
                    Err(_) => {}
                }
            }
        }
        Ok(())
    }
}

impl Drop for AtomicFileSink {
    fn drop(&mut self) {
        drop(self.writer.take());
        if let Some(tmp) = self.tmp_path.take() {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

fn require_non_empty_flag_val<'a>(args: &'a [String], idx: usize, flag: &str) -> &'a str {
    let Some(v) = args.get(idx + 1) else {
        usage_error(&format!("{flag} 뒤에 값이 필요합니다"));
    };
    if v.trim().is_empty() {
        usage_error(&format!("{flag} 값이 비어 있습니다"));
    }
    v.as_str()
}

fn open_input_reader(input_opt: Option<&str>) -> Box<dyn BufRead> {
    match input_opt {
        None | Some("-") => Box::new(BufReader::new(std::io::stdin())),
        Some(p) => {
            let path = Path::new(p);
            if path.is_dir() {
                data_error(format!("입력 경로 {}: 디렉터리입니다", path.display()));
            }
            let f = File::open(path).unwrap_or_else(|e| {
                data_error(format!("입력 열기 실패 ({}): {e}", path.display()))
            });
            Box::new(BufReader::new(f))
        }
    }
}

fn run_sentence_ir(args: &[String]) {
    let mut input: Option<String> = None;
    let mut out: Option<String> = None;
    let mut jobs: Option<usize> = None;
    let mut producer: Option<String> = None;
    let mut require_all_parsed = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" => {
                if input.is_some() {
                    usage_error("--input 을 두 번 줬습니다");
                }
                input = Some(require_non_empty_flag_val(args, i, "--input").to_string());
                i += 2;
            }
            "--out" => {
                if out.is_some() {
                    usage_error("--out 을 두 번 줬습니다");
                }
                out = Some(require_non_empty_flag_val(args, i, "--out").to_string());
                i += 2;
            }
            "--jobs" => {
                if jobs.is_some() {
                    usage_error("--jobs 를 두 번 줬습니다 (앞의 값이 조용히 무시됩니다)");
                }
                let Some(v) = args.get(i + 1) else {
                    usage_error("--jobs 뒤에 양의 정수 N이 필요하다");
                };
                jobs = Some(parse_jobs_value(v));
                i += 2;
            }
            "--producer" => {
                if producer.is_some() {
                    usage_error("--producer 를 두 번 줬습니다");
                }
                producer = Some(require_non_empty_flag_val(args, i, "--producer").to_string());
                i += 2;
            }
            "--require-all-parsed" => {
                if require_all_parsed {
                    usage_error("--require-all-parsed 를 두 번 줬습니다");
                }
                require_all_parsed = true;
                i += 1;
            }
            other => usage_error(&format!("모르는 인자: {other}")),
        }
    }

    if let (Some(in_s), Some(out_s)) = (input.as_deref(), out.as_deref()) {
        if in_s != "-" && out_s != "-" && same_path(Path::new(in_s), Path::new(out_s)) {
            usage_error("--input 과 --out 이 같은 파일입니다");
        }
    }

    let reader = open_input_reader(input.as_deref());
    let prod = producer.as_deref().unwrap_or(SENTENCE_IR_PRODUCER);
    let jobs_n = jobs.unwrap_or(1);

    match out.as_deref() {
        None | Some("-") => {
            let mut mem_buf = Vec::new();
            if let Err(e) =
                emit_sentence_ir_stream(reader, &mut mem_buf, prod, jobs_n, require_all_parsed)
            {
                data_error(e);
            }
            let stdout = std::io::stdout();
            let mut lock = BufWriter::new(stdout.lock());
            if let Err(e) = lock.write_all(&mem_buf).and_then(|_| lock.flush()) {
                data_error(format!("표준출력 쓰기 실패: {e}"));
            }
        }
        Some(out_p) => {
            let mut sink =
                AtomicFileSink::create(Path::new(out_p)).unwrap_or_else(|e| data_error(e));
            if let Err(e) =
                emit_sentence_ir_stream(reader, sink.writer_mut(), prod, jobs_n, require_all_parsed)
            {
                drop(sink);
                data_error(e);
            }
            if let Err(e) = sink.commit() {
                data_error(e);
            }
        }
    }
}

fn run_verify_ir(args: &[String]) {
    let mut input: Option<String> = None;
    let mut expected_units: Option<u64> = None;
    let mut require_all_parsed = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" => {
                if input.is_some() {
                    usage_error("--input 을 두 번 줬습니다");
                }
                input = Some(require_non_empty_flag_val(args, i, "--input").to_string());
                i += 2;
            }
            "--expected-units" => {
                if expected_units.is_some() {
                    usage_error("--expected-units 를 두 번 줬습니다");
                }
                let raw = require_non_empty_flag_val(args, i, "--expected-units");
                let n = match raw.parse::<u64>() {
                    Ok(v) if v > 0 => v,
                    _ => usage_error(&format!(
                        "잘못된 --expected-units 값: {raw} (1 이상의 정수 필요)"
                    )),
                };
                expected_units = Some(n);
                i += 2;
            }
            "--require-all-parsed" => {
                if require_all_parsed {
                    usage_error("--require-all-parsed 를 두 번 줬습니다");
                }
                require_all_parsed = true;
                i += 1;
            }
            other => usage_error(&format!("모르는 인자: {other}")),
        }
    }

    let reader = open_input_reader(input.as_deref());
    let (header, _rows, report) = match read_sentence_ir_reader(reader) {
        Ok(ok) => ok,
        Err(e) => data_error(e),
    };
    if let Some(exp_u) = expected_units {
        if report.units.input != exp_u {
            data_error(SentenceIrError::UnitCountMismatch {
                expected: exp_u,
                actual: report.units.input,
            });
        }
    }
    if require_all_parsed {
        if let Err(e) = ensure_all_parsed(&report) {
            data_error(e);
        }
    }

    let summary = serde_json::json!({
        "ok": true,
        "schema_id": header.schema_id,
        "producer": header.producer,
        "expected_rows": header.expected_rows,
        "units": report.units,
        "clauses": report.clauses,
    });
    let mut stdout = std::io::stdout().lock();
    if let Err(e) = serde_json::to_writer(&mut stdout, &summary)
        .map_err(std::io::Error::other)
        .and_then(|_| stdout.write_all(b"\n"))
        .and_then(|_| stdout.flush())
    {
        data_error(format!("표준출력 쓰기 실패: {e}"));
    }
}

fn run_legacy_streaming(args: &[String]) {
    let mut jobs = 1usize;
    let mut seen_run = false;
    let mut seen_jobs = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "run" => {
                if seen_run {
                    usage_error("run 은 한 번만 씁니다");
                }
                seen_run = true;
            }
            "--jobs" => {
                if seen_jobs {
                    usage_error("--jobs 를 두 번 줬습니다 (앞의 값이 조용히 무시됩니다)");
                }
                seen_jobs = true;
                let Some(v) = args.get(i + 1) else {
                    usage_error("--jobs 뒤에 양의 정수 N이 필요하다");
                };
                jobs = parse_jobs_value(v);
                i += 1;
            }
            a => usage_error(&format!("모르는 인자: {a}")),
        }
        i += 1;
    }
    if !seen_run {
        usage_error("run 명령이 필요합니다");
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(jobs)
        .build()
        .unwrap_or_else(|e| usage_error(&format!("스레드 풀을 만들 수 없다: {e}")));
    let mut out = BufWriter::new(std::io::stdout().lock());
    #[cfg(unix)]
    let stdin_raw = {
        use std::os::unix::io::FromRawFd;
        std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) })
    };
    #[cfg(unix)]
    let mut reader = std::io::BufReader::new(&*stdin_raw);
    #[cfg(not(unix))]
    let stdin = std::io::stdin();
    #[cfg(not(unix))]
    let mut reader = std::io::BufReader::new(stdin.lock());
    const WIN: usize = 2048; // 창 단위로 읽고 내보내 전체를 들고 있지 않는다
    loop {
        let mut buf: Vec<Result<String, String>> = Vec::with_capacity(WIN);
        let mut eof = false;
        // `lines()` 의 `expect` 패닉 대신 줄마다 바이트로 읽는다. 비UTF-8 줄 하나가
        // 같은 창의 정상 요청 출력까지 날리지 않고 `err` 한 줄로 개수 대응을 지킨다(#904).
        while buf.len() < WIN {
            // 최소 한 줄은 기다리되, 사용자 공간 BufReader 버퍼와 커널 fd 0 둘 다에
            // 바로 읽을 다음 데이터가 없을 때만 이 창을 처리·flush 한다(#904).
            if !buf.is_empty() && reader.buffer().is_empty() && !stdin_ready_now() {
                break;
            }
            let mut raw: Vec<u8> = Vec::new();
            match reader.read_until(b'\n', &mut raw) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(_) => {
                    if raw.last() == Some(&b'\n') {
                        raw.pop();
                        if raw.last() == Some(&b'\r') {
                            raw.pop();
                        }
                    }
                    match String::from_utf8(raw) {
                        Ok(s) => buf.push(Ok(s)),
                        Err(_) => buf.push(Err("입력 줄이 UTF-8 이 아닙니다".to_string())),
                    }
                }
                Err(e) => {
                    eprintln!("ksem-front: 표준입력 읽기 실패: {e}");
                    std::process::exit(1);
                }
            }
        }
        if buf.is_empty() {
            break;
        }
        let res: Vec<String> = pool.install(|| {
            buf.par_iter()
                .map(|l| match l {
                    Ok(s) => ksem_front::handle(s),
                    Err(e) => ksem_front::err_line(e),
                })
                .collect()
        });
        for r in res {
            if let Err(e) = out
                .write_all(r.as_bytes())
                .and_then(|_| out.write_all(b"\n"))
            {
                eprintln!("ksem-front: 표준출력 쓰기 실패: {e}");
                std::process::exit(1);
            }
        }
        // 창마다 flush 한다. 요청 1줄을 보내고 응답을 기다리는 대화형 호출자가
        // EOF 까지 기다리지 않게 한다(#904).
        if let Err(e) = out.flush() {
            eprintln!("ksem-front: 표준출력 flush 실패: {e}");
            std::process::exit(1);
        }
        if eof {
            break;
        }
    }
}

fn cache_sig_json() -> String {
    // 워크스페이스 피처 통합(`serde_json/preserve_order`) 활성 여부에 무관하게
    // 항상 동일한 키 순서의 JSON 바이트열을 방출한다 (`INV-06`, #26).
    format!(
        concat!(
            r#"{{"schema":1,"binary":"ksem-front","bin_hash":"{}","sub_hashes":{{"#,
            r#""builtin_kb_terms":"{}","earley_cfg":"{}","eval_ir":"{}","#,
            r#""lex_pred":"{}","norm_rules":"{}","tagger":"{}"}}}}"#,
        ),
        env!("KSEM_FRONT_CODE_SEM_HASH"),
        env!("KSEM_FRONT_SUB_BUILTIN_KB_TERMS_HASH"),
        env!("KSEM_FRONT_SUB_EARLEY_CFG_HASH"),
        env!("KSEM_FRONT_SUB_EVAL_IR_HASH"),
        env!("KSEM_FRONT_SUB_LEX_PRED_HASH"),
        env!("KSEM_FRONT_SUB_NORM_RULES_HASH"),
        env!("KSEM_FRONT_SUB_TAGGER_HASH"),
    )
}

fn main() {
    let args = args_utf8().unwrap_or_else(|msg| usage_error(&msg));
    match args.first().map(String::as_str) {
        Some("--cache-sig") => {
            if args.len() != 1 {
                usage_error("--cache-sig 는 추가 인자를 받지 않습니다");
            }
            println!("{}", cache_sig_json());
        }
        Some("sentence-ir") => run_sentence_ir(&args[1..]),
        Some("verify-ir") => run_verify_ir(&args[1..]),
        _ => run_legacy_streaming(&args),
    }
}

#[cfg(test)]
#[path = "../../buildsig.rs"]
mod buildsig_for_test;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../subhash_specs.rs"]
mod subhash_specs_for_test;

#[cfg(test)]
mod cache_sig_tests {
    use super::*;

    #[test]
    fn inv10_ksem_front_cache_sig_json_schema_and_subhashes() {
        let raw = cache_sig_json();
        assert!(
            raw.starts_with(r#"{"schema":1,"binary":"ksem-front","bin_hash":"KSEM_ALL_"#),
            "cache-sig top-level key order must be deterministic regardless of serde_json features: {raw}"
        );
        let sub_pos: Vec<usize> = [
            r#""builtin_kb_terms":"#,
            r#""earley_cfg":"#,
            r#""eval_ir":"#,
            r#""lex_pred":"#,
            r#""norm_rules":"#,
            r#""tagger":"#,
        ]
        .iter()
        .map(|k| raw.find(k).expect(k))
        .collect();
        for w in sub_pos.windows(2) {
            assert!(
                w[0] < w[1],
                "sub_hashes keys must be strictly ordered: {raw}"
            );
        }

        let v: serde_json::Value = serde_json::from_str(&raw).expect("valid cache-sig json");
        assert_eq!(v["schema"], 1);
        assert_eq!(v["binary"], "ksem-front");
        let subs = v["sub_hashes"].as_object().expect("sub_hashes object");
        for key in [
            "lex_pred",
            "tagger",
            "earley_cfg",
            "eval_ir",
            "norm_rules",
            "builtin_kb_terms",
        ] {
            let h = subs.get(key).and_then(|x| x.as_str()).unwrap_or("");
            assert!(h.len() > 16, "missing or short sub_hash for {key}: {h}");
        }
    }

    #[test]
    fn inv10_buildsig_text_invariants_and_subhash_closure_issue26() {
        // 1) buildsig.rs 는 리터럴 NUL 바이트와 CRLF 가 없는 순수 UTF-8 LF 텍스트여야 한다 (#26 차단 4).
        let buildsig_bytes = include_bytes!("../../buildsig.rs");
        assert!(
            !buildsig_bytes.contains(&0u8),
            "crates/buildsig.rs must not contain literal NUL bytes"
        );
        #[cfg(not(windows))]
        assert!(
            !buildsig_bytes.windows(2).any(|w| w == b"\r\n"),
            "crates/buildsig.rs must use LF line endings in git tree, not CRLF"
        );
        assert!(std::str::from_utf8(buildsig_bytes).is_ok());

        // 2) 도메인 접두사 암호학적 바인딩, 데이터 CRLF 정규화, TOML 다중 줄 문자열 보존 검증.
        let h_a = buildsig_for_test::hash_str("payload", "P1");
        let h_b = buildsig_for_test::hash_str("payload", "P2");
        assert_ne!(
            &h_a[3..],
            &h_b[3..],
            "domain prefix must be mixed into SHA-256 preimage, not only prepended"
        );
        assert_eq!(
            buildsig_for_test::normalize_text_crlf_if_utf8(b"{\"a\": 1}\r\n"),
            b"{\"a\": 1}\n"
        );
        let toml_a =
            "name = \"x\" # comment\ndesc = \"\"\"\n  keep   spaces # not comment\n\"\"\"\n";
        let toml_b = "name = \"x\" # changed comment\ndesc = \"\"\"\n  keep   spaces # not comment\n\"\"\"\n";
        let toml_c = "name = \"x\"\ndesc = \"\"\"\n  keep spaces # not comment\n\"\"\"\n";
        assert_eq!(
            buildsig_for_test::strip_toml_comments(toml_a),
            buildsig_for_test::strip_toml_comments(toml_b),
            "inline TOML comment changes outside strings must be stripped"
        );
        assert_ne!(
            buildsig_for_test::strip_toml_comments(toml_a),
            buildsig_for_test::strip_toml_comments(toml_c),
            "whitespace changes inside TOML multi-line strings must change normalized output"
        );

        // 3) 서브해시 전이 의존 폐쇄 및 `build.rs` 공유 명세(`subhash_specs.rs`) + `--cache-sig` 산출 일치 검증 (#26):
        let calc = |base: &std::path::Path| {
            let lex = buildsig_for_test::hash_files(
                base,
                subhash_specs_for_test::LEX_PRED_FILES,
                subhash_specs_for_test::LEX_PRED_PREFIX,
            );
            let tag = buildsig_for_test::hash_files(
                base,
                subhash_specs_for_test::TAGGER_FILES,
                subhash_specs_for_test::TAGGER_PREFIX,
            );
            let cfg = buildsig_for_test::hash_files(
                base,
                subhash_specs_for_test::EARLEY_CFG_FILES,
                subhash_specs_for_test::EARLEY_CFG_PREFIX,
            );
            let ev = buildsig_for_test::hash_files(
                base,
                subhash_specs_for_test::EVAL_IR_FILES,
                subhash_specs_for_test::EVAL_IR_PREFIX,
            );
            (lex, tag, cfg, ev)
        };

        // 실제 컴파일 시 `build.rs`가 구운 `cache_sig_json()`의 서브해시가 `subhash_specs.rs` 계산값과 정확히 일치해야 함
        let real_manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let real_sigs = calc(real_manifest);
        let live_json: serde_json::Value =
            serde_json::from_str(&cache_sig_json()).expect("valid cache_sig_json");
        assert_eq!(
            live_json["sub_hashes"]["lex_pred"].as_str().unwrap(),
            real_sigs.0
        );
        assert_eq!(
            live_json["sub_hashes"]["tagger"].as_str().unwrap(),
            real_sigs.1
        );
        assert_eq!(
            live_json["sub_hashes"]["earley_cfg"].as_str().unwrap(),
            real_sigs.2
        );
        assert_eq!(
            live_json["sub_hashes"]["eval_ir"].as_str().unwrap(),
            real_sigs.3
        );

        let dir = std::env::temp_dir().join(format!("ksem_front_subhash_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let front = dir.join("crates").join("ksem-front");
        let earley = dir.join("crates").join("ksem-earley");
        std::fs::create_dir_all(front.join("src")).unwrap();
        std::fs::create_dir_all(earley.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("Cargo.lock"), "version = 3\n").unwrap();
        std::fs::write(
            dir.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.100.1\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("crates").join("buildsig.rs"), buildsig_bytes).unwrap();
        std::fs::write(
            front.join("Cargo.toml"),
            "[package]\nname = \"ksem-front\"\n",
        )
        .unwrap();
        std::fs::write(front.join("build.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            front.join("subhash_specs.rs"),
            include_bytes!("../subhash_specs.rs"),
        )
        .unwrap();
        std::fs::write(
            earley.join("Cargo.toml"),
            "[package]\nname = \"ksem-earley\"\n",
        )
        .unwrap();
        std::fs::write(earley.join("src/lib.rs"), "pub fn earley() -> u32 { 1 }\n").unwrap();
        std::fs::write(earley.join("src/text.rs"), "pub fn text() -> u32 { 1 }\n").unwrap();
        // 실제 `src/*.rs` 파일 전수가 `EVAL_IR_FILES` 또는 명시적 CLI/래퍼 제외 목록 3종에만 속하는지 검증해
        // 신규 모듈 추가 시 `subhash_specs.rs` 누락으로 인한 과소 무효화를 원천 차단한다 (`INV-06`, #52).
        const WRAPPER_ONLY_FILES: &[&str] = &["src/delta_rules.rs", "src/lib.rs", "src/main.rs"];
        for rel in buildsig_for_test::collect_rs_rel(real_manifest, "src", &[]) {
            assert!(
                subhash_specs_for_test::EVAL_IR_FILES.contains(&rel.as_str())
                    || WRAPPER_ONLY_FILES.contains(&rel.as_str()),
                "unregistered ksem-front source file in subhash_specs.rs: {rel}"
            );
        }

        for f in [
            "lexer.rs",
            "brackets.rs",
            "karith.rs",
            "py.rs",
            "pytables.rs",
            "grammar.rs",
            "analyze.rs",
            "topic.rs",
            "eval.rs",
            "sentence_ir.rs",
            "prov.rs",
            "knorm.rs",
            "kterm.rs",
            "gpu_client.rs",
        ] {
            std::fs::write(
                front.join("src").join(f),
                format!("pub fn m() -> usize {{ {} }}\n", f.len()),
            )
            .unwrap();
        }

        let base_sigs = calc(&front);
        // 양성: pytables.rs 토큰 변경 시 4개 계층 서브해시 모두 변경되어야 함
        std::fs::write(
            front.join("src/pytables.rs"),
            "pub fn m() -> usize { 999 }\n",
        )
        .unwrap();
        let after_pytables = calc(&front);
        assert_ne!(
            base_sigs.0, after_pytables.0,
            "pytables edit must invalidate lex_pred"
        );
        assert_ne!(
            base_sigs.1, after_pytables.1,
            "pytables edit must invalidate tagger"
        );
        assert_ne!(
            base_sigs.2, after_pytables.2,
            "pytables edit must invalidate earley_cfg"
        );
        assert_ne!(
            base_sigs.3, after_pytables.3,
            "pytables edit must invalidate eval_ir"
        );

        // 음성: eval.rs 전용 변경 시 L1/L2 서브해시는 불변이고 L3 eval_ir 만 변경되어야 함
        std::fs::write(front.join("src/eval.rs"), "pub fn m() -> usize { 777 }\n").unwrap();
        let after_eval = calc(&front);
        assert_eq!(
            after_pytables.0, after_eval.0,
            "eval.rs edit must preserve lex_pred"
        );
        assert_eq!(
            after_pytables.1, after_eval.1,
            "eval.rs edit must preserve tagger"
        );
        assert_eq!(
            after_pytables.2, after_eval.2,
            "eval.rs edit must preserve earley_cfg"
        );
        assert_ne!(
            after_pytables.3, after_eval.3,
            "eval.rs edit must invalidate eval_ir"
        );

        // 양성 2 (#30): 루트 Cargo.toml([workspace.dependencies]/[profile.release]) 변경 시 4개 계층 서브해시 모두 회전
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n[profile.release]\noverflow-checks = true\n",
        )
        .unwrap();
        let after_ws = calc(&front);
        assert_ne!(after_eval.0, after_ws.0, "root Cargo.toml edit must invalidate lex_pred");
        assert_ne!(after_eval.1, after_ws.1, "root Cargo.toml edit must invalidate tagger");
        assert_ne!(after_eval.2, after_ws.2, "root Cargo.toml edit must invalidate earley_cfg");
        assert_ne!(after_eval.3, after_ws.3, "root Cargo.toml edit must invalidate eval_ir");

        // 양성·음성 3 (#52): brackets.rs 변경 시 lex_pred·eval_ir 회전, tagger·earley_cfg 불변
        std::fs::write(
            front.join("src/brackets.rs"),
            "pub fn m() -> usize { 4548 }\n",
        )
        .unwrap();
        let after_brackets = calc(&front);
        assert_ne!(
            after_ws.0, after_brackets.0,
            "brackets.rs edit must invalidate lex_pred"
        );
        assert_eq!(
            after_ws.1, after_brackets.1,
            "brackets.rs edit must preserve tagger"
        );
        assert_eq!(
            after_ws.2, after_brackets.2,
            "brackets.rs edit must preserve earley_cfg"
        );
        assert_ne!(
            after_ws.3, after_brackets.3,
            "brackets.rs edit must invalidate eval_ir"
        );

        // 양성·음성 4 (#54): topic.rs 변경 시 eval_ir 만 회전하고 lex_pred·tagger·earley_cfg 는 불변
        std::fs::write(
            front.join("src/topic.rs"),
            "pub fn m() -> usize { 4754 }\n",
        )
        .unwrap();
        let after_topic = calc(&front);
        assert_eq!(
            after_brackets.0, after_topic.0,
            "topic.rs edit must preserve lex_pred"
        );
        assert_eq!(
            after_brackets.1, after_topic.1,
            "topic.rs edit must preserve tagger"
        );
        assert_eq!(
            after_brackets.2, after_topic.2,
            "topic.rs edit must preserve earley_cfg"
        );
        assert_ne!(
            after_brackets.3, after_topic.3,
            "topic.rs edit must invalidate eval_ir"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
