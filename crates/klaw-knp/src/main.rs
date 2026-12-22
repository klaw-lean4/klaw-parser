//! klaw-knp: 명사구 층 표와 형태소 대조.
//!
//! klaw-knp table  --texts T.jsonl --out K.jsonl [--templates TPL.jsonl] [--jobs N] [--kiwi-lib F] [--kiwi-model D]
//!   T 의 줄마다(JSON 문자열) `ksemcheck._knp_rows` 의 줄을 같은 차례로 쓴다(klaw-rec·klaw-sem 의 --knp 표).
//!   --templates 를 주면 줄마다 {"text","key","res"}(knp._analyze_body 의 열쇠와 결과)를 쓴다: _knp_cache.pkl 용.
//! klaw-knp bodies --texts B.jsonl [--out F] [--jobs N] …
//!   줄마다 템플릿 열쇠 [body, n_refs] 또는 [body, n_refs, pfx] 를 받아 knp._analyze_body 의 결과를 (대조용).
//! klaw-knp tokens --texts T.jsonl [--out F] [--jobs N] …
//!   줄마다 kiwi.tokenize(text) 를 [[form, tag, start, len], …] 로 (kiwipiepy 와 대조용).
//!
//! 실행 경계(#755, #815): 입력을 절삭하는 경로 조합(`--out`=`--texts`, `--templates` 가 입력·출력과 같음),
//! 명령에 맞지 않는 `--templates`, 빈 줄, 같은 플래그의 반복, `bodies` 의 잘못된 원소, 거대한 `--jobs`·`--window`,
//! 빈 입력, 명시한 빈 `--kiwi-lib`·`--kiwi-model`, UTF-8 이 아닌 인자는 조용히 지나가지 않고 종료 코드 2 로 끝난다.
//! `--out`·`--templates` 파일은 같은 폴더의 임시 파일에 쓰고 모두 성공했을 때만 이름을 바꾼다. 중간에 실패하면
//! 기존 산출물은 그대로 두고 임시 파일을 지운다(예전에는 입력을 검증하기 전에 기존 산출물을 절삭했다).

use klaw_knp::{row_line, row_of, Analyzer};
use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const USAGE: &str = "usage: klaw-knp table|tokens|bodies --texts FILE [--out FILE|-] [--templates FILE|-] [--jobs N (0=default pool)] [--window N] \
[--kiwi-lib FILE] [--kiwi-model DIR]";

/// 스레드 풀을 만들 수 있는 상한(`0`은 기본 rayon 스레드 풀). 이보다 큰 `--jobs` 는 오류다.
const MAX_JOBS: usize = 1024;
/// 배치 크기 상한. 이보다 큰 `--window` 는 오류다(예전에는 그 크기만큼 벡터를 미리 잡다 죽었다).
const MAX_WINDOW: usize = 1_048_576;
/// 배치 벡터의 초기 할당 상한. `--window` 가 커도 이만큼만 미리 잡는다.
const PREALLOC: usize = 4096;
/// 입력 JSONL 한 줄의 원시 바이트 상한(1 MiB). 개행 없는 거대 입력 한 줄이 메모리를 고갈시키지 않게 막는다(#11).
const MAX_LINE_BYTES: usize = 1_048_576;
/// 배치 하나에 쌓는 입력 바이트 합의 목표 상한(16 MiB). 줄당 상한만 있으면 기본 `--window 4096` 에서
/// 배치 하나가 최대 약 4 GiB 가 되어 메모리를 고갈시킨다. 배치 경계는 줄 수와 이 상한 중 먼저 닿는 쪽이다.
const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;

const KNOWN_FLAGS: &[&str] = &[
    "texts",
    "out",
    "templates",
    "jobs",
    "window",
    "kiwi-lib",
    "kiwi-model",
];

fn parse_cli_opts(args: &[String]) -> Result<HashMap<String, String>, String> {
    let mut opt: HashMap<String, String> = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let raw = &args[i];
        let Some(k) = raw.strip_prefix("--") else {
            return Err(format!("알 수 없는 위치 인자: {raw}\n{USAGE}"));
        };
        if !KNOWN_FLAGS.contains(&k) {
            return Err(format!("지원하지 않는 플래그: {raw}\n{USAGE}"));
        }
        let Some(v) = args.get(i + 1) else {
            return Err(format!("플래그 값이 비어 있음: {raw}\n{USAGE}"));
        };
        if v.starts_with("--") {
            return Err(format!(
                "플래그 값이 누락됨: {raw} (다음 인자: {v})\n{USAGE}"
            ));
        }
        if opt.contains_key(k) {
            return Err(format!(
                "같은 플래그를 두 번 줬습니다: {raw} (앞의 값이 조용히 무시됩니다)\n{USAGE}"
            ));
        }
        opt.insert(k.to_string(), v.clone());
        i += 2;
    }
    Ok(opt)
}

fn parse_jobs(v: Option<&String>) -> Result<usize, String> {
    match v {
        None => Ok(0),
        Some(x) => {
            let n: usize = x.parse().map_err(|_| format!("잘못된 --jobs 값: {x}"))?;
            if n > MAX_JOBS {
                return Err(format!("--jobs 상한({MAX_JOBS})을 넘었습니다: {n}"));
            }
            Ok(n)
        }
    }
}

fn parse_window(v: Option<&String>) -> Result<usize, String> {
    match v {
        None => Ok(4096),
        Some(x) => {
            let n: usize = x.parse().map_err(|_| format!("잘못된 --window 값: {x}"))?;
            if n == 0 {
                return Err("--window 는 1 이상이어야 합니다".into());
            }
            if n > MAX_WINDOW {
                return Err(format!("--window 상한({MAX_WINDOW})을 넘었습니다: {n}"));
            }
            Ok(n)
        }
    }
}

/// 명시한 경로 인자가 비어 있으면 오류다. 빈 값을 없는 것으로 보면 환경변수·시스템 탐색으로 조용히
/// 폴백해, 사용자가 고른 라이브러리·모델과 다른 것을 쓰게 된다(#815).
fn check_explicit_path(opt: &HashMap<String, String>, flag: &str) -> Result<(), String> {
    if let Some(v) = opt.get(flag) {
        if v.trim().is_empty() {
            return Err(format!(
                "--{flag} 값이 비어 있습니다: 지정하지 않으려면 플래그를 빼세요"
            ));
        }
    }
    Ok(())
}

/// 같은 파일을 가리키는가. 아직 없는 경로는 부모를 정규화해 견준다.
/// 서로 다른 이름의 하드링크는 정규화한 경로가 달라도 같은 파일이므로, 둘 다 있으면
/// 장치·inode 도 견준다. 한쪽을 출력으로 만들면 다른 쪽 입력이 절삭되기 때문이다.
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

/// 입력·출력·템플릿 경로가 서로를 절삭하지 않는지, 명령에 맞는지 본다.
fn check_paths(
    cmd: &str,
    texts: &Path,
    out: Option<&Path>,
    templates: Option<&Path>,
) -> Result<(), String> {
    let out_file = out.filter(|o| *o != Path::new("-"));
    if let Some(o) = out_file {
        if same_path(texts, o) {
            return Err(format!(
                "--out 와 --texts 가 같은 파일입니다({}): 입력을 연 뒤 출력을 만들면 입력이 0줄이 됩니다",
                o.display()
            ));
        }
    }
    if let Some(t) = templates {
        if cmd != "table" {
            return Err(format!(
                "--templates 는 table 명령에서만 씁니다(지금 {cmd}): 쓰지 않고 파일만 절삭합니다"
            ));
        }
        if t != Path::new("-") && same_path(texts, t) {
            return Err(format!(
                "--templates 와 --texts 가 같은 파일입니다({}): 입력을 절삭합니다",
                t.display()
            ));
        }
        if let Some(o) = out_file {
            if t != Path::new("-") && same_path(o, t) {
                return Err(format!(
                    "--templates 와 --out 이 같은 파일입니다({}): 두 산출물이 뒤섞입니다",
                    t.display()
                ));
            }
        }
        // `-` 는 표준 출력이다. 둘 다 표준 출력이면 두 산출물이 뒤섞인다.
        if t == Path::new("-") && out.map(|o| o == Path::new("-")).unwrap_or(true) {
            return Err(
                "--templates - 와 --out - 을 함께 쓸 수 없습니다(두 산출물이 한 줄기에 뒤섞입니다)"
                    .into(),
            );
        }
    }
    Ok(())
}

/// `bodies` 의 한 줄 `[body, n_refs]` 또는 `[body, n_refs, pfx]`.
fn parse_body_line(line: &str) -> Result<(String, usize, String), String> {
    let k: serde_json::Value =
        serde_json::from_str(line).map_err(|e| format!("JSON 이 아님: {e}"))?;
    let a = k.as_array().ok_or("배열이 아님")?;
    if a.len() != 2 && a.len() != 3 {
        return Err(format!("원소가 2개 또는 3개여야 함(지금 {}개)", a.len()));
    }
    let body = a[0].as_str().ok_or("body 가 문자열이 아님")?.to_string();
    let n64 = a[1].as_u64().ok_or("n_refs 가 0 이상의 정수가 아님")?;
    let n = usize::try_from(n64).map_err(|_| format!("n_refs 가 너무 큼: {n64}"))?;
    if n > klaw_knp::np::MAX_REFS {
        return Err(format!(
            "n_refs 가 상한({})을 넘습니다: {n}",
            klaw_knp::np::MAX_REFS
        ));
    }
    let pfx = match a.get(2) {
        None => "Qref".to_string(),
        Some(v) => v.as_str().ok_or("pfx 가 문자열이 아님")?.to_string(),
    };
    // pfx 는 자리표시자 표기 앞에 붙는 글자열이다. 비었거나 공백·제어 문자를 담으면 자리표시자가
    // `a`·`b` 같은 한 글자가 되거나 본문과 구분되지 않는다(#815).
    if pfx.is_empty() {
        return Err("pfx 가 비었습니다(자리표시자가 `a`·`b` 같은 한 글자가 됩니다)".into());
    }
    if pfx.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("pfx 에 공백이나 제어 문자가 있습니다: {pfx:?}"));
    }
    Ok((body, n, pfx))
}

/// 산출물 하나. 파일이면 같은 폴더의 임시 파일에 쓰고 `commit` 에서 이름을 바꾼다.
/// `commit` 없이 버려지면 임시 파일만 지우므로 기존 산출물이 절삭되지 않는다(#815).
struct Sink {
    w: Option<Box<dyn Write>>,
    tmp: Option<(PathBuf, PathBuf)>,
}

static SINK_SEQ: AtomicU64 = AtomicU64::new(0);

/// 대상과 같은 폴더의 유일한 후보 이름. pid 만으로는 예측할 수 있어 미리 심어 둔 심볼릭 링크를
/// 따라갈 수 있으므로, 호출 차례와 시각을 섞고 `create_new` 로 배타 생성한다.
fn unique_sibling(p: &Path, tag: &str) -> PathBuf {
    let seq = SINK_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut name = OsString::from(".");
    if let Some(n) = p.file_name() {
        name.push(n);
    }
    name.push(format!(".{}.{seq}.{nanos}.{tag}", std::process::id()));
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.join(name),
        _ => PathBuf::from(name),
    }
}

/// 유일 이름으로 임시 파일을 배타 생성한다. 이미 있는 이름·심볼릭 링크는 따라가지 않고 다음 이름으로 넘어간다.
fn create_unique(p: &Path, tag: &str) -> std::io::Result<(File, PathBuf)> {
    for _ in 0..1000 {
        let cand = unique_sibling(p, tag);
        match OpenOptions::new().write(true).create_new(true).open(&cand) {
            Ok(f) => return Ok((f, cand)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "임시 파일 이름을 만들지 못했습니다",
    ))
}

impl Sink {
    fn open(p: Option<&Path>, label: &str) -> Result<Sink, String> {
        match p {
            None => Ok(Sink {
                w: Some(Box::new(BufWriter::new(std::io::stdout()))),
                tmp: None,
            }),
            Some(x) if x == Path::new("-") => Ok(Sink {
                w: Some(Box::new(BufWriter::new(std::io::stdout()))),
                tmp: None,
            }),
            Some(x) => {
                if x.is_dir() {
                    return Err(format!("{label} {}: 디렉터리입니다", x.display()));
                }
                let (f, tmp) =
                    create_unique(x, "tmp").map_err(|e| format!("{label} {}: {e}", x.display()))?;
                Ok(Sink {
                    w: Some(Box::new(BufWriter::new(f))),
                    tmp: Some((tmp, x.to_path_buf())),
                })
            }
        }
    }

    fn write_line(&mut self, s: &str) -> Result<(), String> {
        let w = self.w.as_mut().ok_or("산출물이 이미 닫혔습니다")?;
        w.write_all(s.as_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"\n").map_err(|e| e.to_string())
    }

    #[cfg(test)]
    fn commit(self) -> Result<(), String> {
        Sink::commit_all(vec![self])
    }

    /// 산출물 여럿을 한꺼번에 확정한다. 파일 산출물은 기존 대상을 백업 이름으로 옮긴 뒤
    /// 임시 파일을 제자리에 놓고, 하나라도 실패하면 놓은 것을 치우고 백업을 되돌려
    /// 한쪽만 새 산출물로 바뀐 부분 교체를 남기지 않는다. 표준 출력 등 비임시 스트림은
    /// 백업을 지우기 전에 먼저 비우고, 거기서 실패하면 놓았던 파일 산출물까지 백업으로
    /// 되돌린다(이미 나간 스트림 출력은 되돌릴 수 없다).
    /// 대상 경로가 서로 다름은 호출부(`check_paths`)가 보장한다.
    fn commit_all(mut sinks: Vec<Sink>) -> Result<(), String> {
        // 파일 산출물부터 비우고 닫는다. 실패하면 아직 아무것도 바꾸지 않은 상태다.
        for s in sinks.iter_mut() {
            if s.tmp.is_some() {
                if let Some(mut w) = s.w.take() {
                    w.flush().map_err(|e| e.to_string())?;
                }
            }
        }
        // 대상 자리에 디렉터리가 생겼으면 바꾸기 전에 멈춘다.
        for s in &sinks {
            if let Some((_, dst)) = &s.tmp {
                if std::fs::symlink_metadata(dst)
                    .map(|m| m.is_dir())
                    .unwrap_or(false)
                {
                    return Err(format!("{}: 디렉터리입니다", dst.display()));
                }
            }
        }
        // 기존 대상을 백업으로 옮긴다. 백업 이름은 배타 생성한 자리표시자를 rename 으로
        // 덮어써, 이름이 비는 틈에 남이 끼어들지 못하게 한다.
        let mut backups: Vec<Option<PathBuf>> = Vec::with_capacity(sinks.len());
        for s in &sinks {
            let backup = match &s.tmp {
                Some((_, dst)) if std::fs::symlink_metadata(dst).is_ok() => {
                    let placed = create_unique(dst, "bak").and_then(|(f, bak)| {
                        drop(f);
                        std::fs::rename(dst, &bak)
                            .map(|_| bak.clone())
                            .inspect_err(|_| {
                                let _ = std::fs::remove_file(&bak);
                            })
                    });
                    match placed {
                        Ok(bak) => Some(bak),
                        Err(e) => {
                            rollback(&sinks, &backups, &[]);
                            return Err(format!("{}: {e}", dst.display()));
                        }
                    }
                }
                _ => None,
            };
            backups.push(backup);
        }
        // 임시 파일을 제자리에 놓는다. 기존 일반 파일의 권한은 보존하고, 심볼릭 링크·하드링크 교체는 알린다.
        let mut placed: Vec<usize> = Vec::new();
        for (i, s) in sinks.iter().enumerate() {
            if let Some((tmp, dst)) = &s.tmp {
                #[cfg(unix)]
                if let Some(bak) = &backups[i] {
                    use std::os::unix::fs::MetadataExt;
                    if let Ok(bm) = std::fs::symlink_metadata(bak) {
                        if bm.file_type().is_symlink() {
                            eprintln!(
                                "[주의] 심볼릭 링크 자체를 새 파일로 교체합니다: {}",
                                dst.display()
                            );
                        } else if bm.is_file() {
                            if bm.nlink() > 1 {
                                eprintln!(
                                    "[주의] 하드링크({})의 다른 이름은 이전 내용을 유지합니다: {}",
                                    bm.nlink(),
                                    dst.display()
                                );
                            }
                            if let Err(e) = std::fs::set_permissions(tmp, bm.permissions()) {
                                eprintln!(
                                    "[주의] 기존 파일 권한을 보존하지 못했습니다({}): {e}",
                                    dst.display()
                                );
                            }
                        }
                    }
                }
                if let Err(e) = std::fs::rename(tmp, dst) {
                    rollback(&sinks, &backups, &placed);
                    return Err(format!("{}: {e}", dst.display()));
                }
                placed.push(i);
            }
        }
        // 표준 출력 등 비임시 스트림을 백업 삭제 전에 먼저 비운다. 여기서 실패하면 놓았던 파일 산출물도
        // 백업으로 되돌려 파일만 확정되고 표준 출력은 실패한 부분 확정 상태를 남기지 않는다(#11).
        let mut stream_err = None;
        for s in &mut sinks {
            if s.tmp.is_some() {
                continue;
            }
            let Some(mut w) = s.w.take() else {
                continue;
            };
            if let Err(e) = w.flush() {
                stream_err = Some(e.to_string());
                break;
            }
        }
        if let Some(err) = stream_err {
            rollback(&sinks, &backups, &placed);
            return Err(err);
        }
        for bak in backups.into_iter().flatten() {
            if let Err(e) = std::fs::remove_file(&bak) {
                eprintln!(
                    "[주의] 백업 파일을 지우지 못했습니다: {} ({e})",
                    bak.display()
                );
            }
        }
        for s in sinks.iter_mut() {
            s.tmp = None;
        }
        Ok(())
    }
}

/// 확정 도중 실패했을 때 놓은 새 산출물을 치우고 백업한 기존 산출물을 되돌린다.
fn rollback(sinks: &[Sink], backups: &[Option<PathBuf>], placed: &[usize]) {
    for &i in placed {
        if let Some((_, dst)) = &sinks[i].tmp {
            let _ = std::fs::remove_file(dst);
        }
    }
    for (s, bak) in sinks.iter().zip(backups.iter()) {
        if let (Some((_, dst)), Some(bak)) = (&s.tmp, bak) {
            let _ = std::fs::rename(bak, dst);
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // 파일을 먼저 닫고(버퍼를 버린다) 임시 파일을 지운다. 순서를 바꾸면 윈도우에서 열린 파일을
        // 지우지 못해 임시 파일이 남는다.
        drop(self.w.take());
        if let Some((tmp, _)) = self.tmp.take() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

fn args_utf8() -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.into_string() {
            Ok(s) => out.push(s),
            Err(os) => {
                return Err(format!(
                    "명령행 인자가 UTF-8 이 아닙니다: {}",
                    os.to_string_lossy()
                ))
            }
        }
    }
    Ok(out)
}

/// 줄 하나를 상한(`max_bytes`) 안에서 읽는다. 상한은 줄 내용 바이트 기준으로, 줄바꿈(`\n`)과
/// CRLF 의 `\r` 은 내용 길이에 세지 않는다(정확히 상한 길이인 줄에 CRLF 가 붙어도 받는다).
/// `\r` 은 바로 뒤에 `\n` 이 올 때만 지우며, 개행 없는 마지막 줄 끝의 `\r` 는 기존
/// `BufRead::lines()` 처럼 내용으로 남긴다.
fn read_bounded_line<B: BufRead>(
    rd: &mut B,
    buf: &mut Vec<u8>,
    max_bytes: usize,
    lineno: usize,
) -> Result<Option<String>, String> {
    buf.clear();
    loop {
        let available = rd
            .fill_buf()
            .map_err(|e| format!("texts 줄 {lineno}: {e}"))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            // `\r\n` 은 줄바꿈 두 바이트로 보고 내용에서 뺀다. `\r` 과 `\n` 이 fill_buf 경계로
            // 나뉜 경우(`nl_pos == 0`)에는 buf 끝의 `\r` 이 그 짝이다.
            let mut seg = &available[0..nl_pos];
            if seg.last() == Some(&b'\r') {
                seg = &seg[..seg.len() - 1];
            }
            let pop_buf_cr = nl_pos == 0 && buf.last() == Some(&b'\r');
            let content_len = buf.len() - usize::from(pop_buf_cr) + seg.len();
            if content_len > max_bytes {
                return Err(format!(
                    "texts 줄 {lineno}: 줄 길이가 상한({max_bytes} 바이트)을 넘었습니다"
                ));
            }
            if pop_buf_cr {
                buf.pop();
            }
            buf.extend_from_slice(seg);
            rd.consume(nl_pos + 1);
            break;
        }
        // 아직 줄바꿈을 못 봤다. 끝의 `\r` 하나는 다음 덩이의 `\n` 과 짝일 수 있어 상한 + 1 까지 받는다.
        if buf.len().saturating_add(available.len()) > max_bytes.saturating_add(1) {
            return Err(format!(
                "texts 줄 {lineno}: 줄 길이가 상한({max_bytes} 바이트)을 넘었습니다"
            ));
        }
        buf.extend_from_slice(available);
        let consumed = available.len();
        rd.consume(consumed);
    }
    // 개행 없이 끝난 마지막 줄은 `\r` 도 내용이다(기존 Lines 와 같은 규칙).
    if buf.len() > max_bytes {
        return Err(format!(
            "texts 줄 {lineno}: 줄 길이가 상한({max_bytes} 바이트)을 넘었습니다"
        ));
    }
    String::from_utf8(std::mem::take(buf))
        .map(Some)
        .map_err(|e| format!("texts 줄 {lineno}: UTF-8 이 아닙니다: {e}"))
}

fn read_batch<B: BufRead>(
    rd: &mut B,
    raw_buf: &mut Vec<u8>,
    lineno: &mut usize,
    window: usize,
    cmd: &str,
) -> Result<Vec<String>, String> {
    read_batch_with_limit(rd, raw_buf, lineno, window, cmd, MAX_BATCH_BYTES)
}

fn read_batch_with_limit<B: BufRead>(
    rd: &mut B,
    raw_buf: &mut Vec<u8>,
    lineno: &mut usize,
    window: usize,
    cmd: &str,
    max_batch_bytes: usize,
) -> Result<Vec<String>, String> {
    let mut batch: Vec<String> = Vec::with_capacity(window.min(PREALLOC));
    let mut batch_bytes = 0usize;
    while batch.len() < window {
        let next_no = *lineno + 1;
        let Some(l) = read_bounded_line(rd, raw_buf, MAX_LINE_BYTES, next_no)? else {
            break;
        };
        *lineno = next_no;
        if l.trim().is_empty() {
            // 건너뛰면 입력 N줄이 출력 M줄이 되어 줄 차례 대응이 깨진다.
            return Err(format!(
                "texts 줄 {}: 빈 줄입니다(줄 차례를 지키려면 빈 줄을 넣지 마세요)",
                *lineno
            ));
        }
        batch_bytes = batch_bytes.saturating_add(l.len());
        if cmd == "bodies" {
            batch.push(l);
        } else {
            let text = serde_json::from_str::<String>(&l)
                .map_err(|e| format!("texts 줄 {}: JSON 문자열이 아님: {e}", *lineno))?;
            batch.push(text);
        }
        if batch_bytes >= max_batch_bytes {
            break;
        }
    }
    Ok(batch)
}

fn cache_sig_json() -> String {
    // `serde_json/preserve_order` 피처 활성 여부와 무관하게 고정된 키 순서로 직렬화한다 (`INV-06`, #26).
    format!(
        r#"{{"schema":1,"binary":"klaw-knp","bin_hash":"{}","sub_hashes":{{"np_grammar":"{}","store":"{}"}}}}"#,
        env!("KLAW_KNP_CODE_SEM_HASH"),
        env!("KLAW_KNP_SUB_NP_GRAMMAR_HASH"),
        env!("KLAW_KNP_SUB_STORE_HASH"),
    )
}

fn run() -> Result<(), String> {
    let args = args_utf8()?;
    if args.first().map(String::as_str) == Some("--cache-sig") {
        if args.len() != 1 {
            return Err(format!(
                "--cache-sig 는 추가 인자를 받지 않습니다
{USAGE}"
            ));
        }
        println!("{}", cache_sig_json());
        return Ok(());
    }
    let cmd = args.first().cloned().unwrap_or_default();
    if cmd != "table" && cmd != "tokens" && cmd != "bodies" {
        return Err(USAGE.to_string());
    }
    let opt = parse_cli_opts(&args[1..])?;
    let jobs = parse_jobs(opt.get("jobs"))?;
    if jobs > 0 {
        rayon::ThreadPoolBuilder::new()
            .num_threads(jobs)
            .build_global()
            .map_err(|e| format!("스레드 풀을 만들 수 없습니다(--jobs {jobs}): {e}"))?;
    }
    let window = parse_window(opt.get("window"))?;
    check_explicit_path(&opt, "kiwi-lib")?;
    check_explicit_path(&opt, "kiwi-model")?;
    check_explicit_path(&opt, "out")?;
    check_explicit_path(&opt, "templates")?;

    let texts_path = PathBuf::from(opt.get("texts").ok_or(USAGE)?);
    let out_path = opt.get("out").map(PathBuf::from);
    let tpl_path = opt.get("templates").map(PathBuf::from);
    check_paths(&cmd, &texts_path, out_path.as_deref(), tpl_path.as_deref())?;

    // 입력을 먼저 연다. 모델을 못 열어 실패하더라도 기존 산출물을 절삭하지 않는다.
    let mut rd = BufReader::new(
        File::open(&texts_path).map_err(|e| format!("texts {}: {e}", texts_path.display()))?,
    );
    // 첫 배치를 모델·산출물을 건드리기 전에 읽는다. 빈 입력을 `texts=0` 성공으로 끝내면
    // 기존 산출물을 빈 파일로 만들기 때문이다(#815).
    let mut lineno = 0usize;
    let mut raw_buf = Vec::with_capacity(4096);
    let mut batch = read_batch(&mut rd, &mut raw_buf, &mut lineno, window, &cmd)?;
    if batch.is_empty() {
        return Err(format!(
            "texts {}: 줄이 없습니다(빈 파일): 기존 산출물을 건드리지 않습니다",
            texts_path.display()
        ));
    }

    let an = Analyzer::load(
        opt.get("kiwi-lib").map(|s| s.as_str()),
        opt.get("kiwi-model").map(|s| s.as_str()),
    )?;

    let mut out = Sink::open(out_path.as_deref(), "out")?;
    let mut tpl = match tpl_path.as_deref() {
        None => None,
        Some(p) => Some(Sink::open(Some(p), "templates")?),
    };

    let mut n = 0usize;
    loop {
        // 병렬 처리 오류에 원래 줄 번호를 붙이려면 배치 첫 줄 번호를 기억해 둔다.
        let batch_first = lineno + 1 - batch.len();
        if batch.is_empty() {
            break;
        }
        n += batch.len();
        if cmd == "bodies" {
            let res: Vec<Result<String, String>> = batch
                .par_iter()
                .enumerate()
                .map(|(i, l)| {
                    let line = batch_first + i;
                    let (body, nrefs, pfx) =
                        parse_body_line(l).map_err(|e| format!("bodies 줄 {line}: {e}"))?;
                    let r = klaw_knp::np::analyze_body(&an.kiwi, &body, nrefs, &pfx)
                        .map_err(|e| format!("bodies 줄 {line}: {e}"))?;
                    serde_json::to_string(&r.to_json())
                        .map_err(|e| format!("bodies 줄 {line}: {e}"))
                })
                .collect();
            // 이 배치에서 실패한 줄이 있으면 아무 줄도 내보내지 않는다(배치 안 부분 출력 방지).
            let rows: Result<Vec<String>, String> = res.into_iter().collect();
            for row in rows? {
                out.write_line(&row)?;
            }
            batch = read_batch(&mut rd, &mut raw_buf, &mut lineno, window, &cmd)?;
            continue;
        }
        if cmd == "tokens" {
            let res: Vec<Result<String, String>> = batch
                .par_iter()
                .enumerate()
                .map(|(i, t)| {
                    let line = batch_first + i;
                    if t.len() > klaw_knp::np::MAX_TEXT_BYTES {
                        return Err(format!(
                            "tokens 줄 {line}: 입력 본문이 상한({} 바이트)을 넘었습니다",
                            klaw_knp::np::MAX_TEXT_BYTES
                        ));
                    }
                    let toks = an
                        .kiwi
                        .tokenize(t)
                        .map_err(|e| format!("tokens 줄 {line}: {e}"))?;
                    let v: Vec<serde_json::Value> = toks
                        .into_iter()
                        .map(|k| serde_json::json!([k.form, k.tag, k.start, k.len]))
                        .collect();
                    serde_json::to_string(&v).map_err(|e| format!("tokens 줄 {line}: {e}"))
                })
                .collect();
            let rows: Result<Vec<String>, String> = res.into_iter().collect();
            for row in rows? {
                out.write_line(&row)?;
            }
            batch = read_batch(&mut rd, &mut raw_buf, &mut lineno, window, &cmd)?;
            continue;
        }
        let want_tpl = tpl.is_some();
        let res: Vec<Result<(String, Option<String>), String>> = batch
            .par_iter()
            .enumerate()
            .map(|(i, t)| {
                let line = batch_first + i;
                let a = an.analyze(t).map_err(|e| format!("table 줄 {line}: {e}"))?;
                let row = row_line(t, &row_of(&a.res));
                let tl = match want_tpl {
                    false => None,
                    true => Some(
                        serde_json::to_string(&serde_json::json!({"text": t, "key": a.key.to_json(), "res": a.template.to_json()}))
                            .map_err(|e| format!("table 줄 {line}: {e}"))?,
                    ),
                };
                Ok((row, tl))
            })
            .collect();
        for r in res {
            let (row, tl) = r?;
            out.write_line(&row)?;
            if let (Some(w), Some(tl)) = (tpl.as_mut(), tl) {
                w.write_line(&tl)?;
            }
        }
        // 다음 배치. 마지막이면 빈 벡터를 받아 위에서 빠져나간다.
        batch = read_batch(&mut rd, &mut raw_buf, &mut lineno, window, &cmd)?;
    }
    let mut sinks = vec![out];
    if let Some(t) = tpl {
        sinks.push(t);
    }
    Sink::commit_all(sinks)?;
    // 남은 캐시를 저장한다. 실패해도 결과에는 영향이 없으니 알리고 끝낸다.
    an.flush();
    eprintln!("klaw-knp: {cmd} texts={n}");
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("klaw-knp: {e}");
        std::process::exit(2);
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
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<HashMap<String, String>, String> {
        let v: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse_cli_opts(&v)
    }

    #[test]
    fn parse_cli_opts_rejects_unknown_and_dangling_flags() {
        assert!(parse(&["--texts", "a.jsonl", "--jobs", "2"]).is_ok());

        let unknown = parse(&["--typo-flag", "123"]);
        assert!(unknown.is_err(), "미지원 플래그는 오류여야 함 (#538)");

        let dangling = parse(&["--texts", "--jobs", "2"]);
        assert!(dangling.is_err(), "값 누락 플래그는 오류여야 함 (#538)");

        let pos = parse(&["positional"]);
        assert!(pos.is_err(), "위치 인자는 오류여야 함 (#538)");
    }

    #[test]
    fn parse_cli_opts_rejects_repeated_flag() {
        let r = parse(&["--texts", "a.jsonl", "--texts", "b.jsonl"]);
        assert!(
            r.is_err(),
            "같은 플래그의 반복은 마지막 값이 조용히 이기면 안 됨 (#755)"
        );
    }

    #[test]
    fn jobs_and_window_bounds_are_errors_not_panics() {
        assert_eq!(parse_jobs(None).unwrap(), 0);
        assert!(parse_jobs(Some(&"0".to_string())).unwrap() == 0);
        assert!(parse_jobs(Some(&"abc".to_string())).is_err());
        assert!(
            parse_jobs(Some(&format!("{}0", MAX_JOBS))).is_err(),
            "거대한 --jobs 는 오류여야 함"
        );

        assert_eq!(parse_window(None).unwrap(), 4096);
        assert!(
            parse_window(Some(&"0".to_string())).is_err(),
            "--window 0 은 오류여야 함"
        );
        assert!(parse_window(Some(&"x".to_string())).is_err());
        assert!(
            parse_window(Some(&format!("{}1", MAX_WINDOW))).is_err(),
            "거대한 --window 는 오류여야 함"
        );
        assert_eq!(parse_window(Some(&"8".to_string())).unwrap(), 8);
    }

    #[test]
    fn same_path_detects_input_output_collision() {
        let dir = std::env::temp_dir().join(format!("klaw_knp_main_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.jsonl");
        std::fs::write(&a, "{}\n").unwrap();
        let b = dir.join("b.jsonl");

        assert!(same_path(&a, &a));
        assert!(!same_path(&a, &b));
        // 서로 다른 이름의 하드링크도 같은 파일이다
        #[cfg(unix)]
        {
            let hard = dir.join("hard.jsonl");
            std::fs::hard_link(&a, &hard).unwrap();
            assert!(same_path(&a, &hard), "하드링크 입력·출력 충돌을 잡아야 함");
            assert!(
                check_paths("table", &a, Some(&hard), None).is_err(),
                "--out 이 입력의 하드링크면 오류여야 함"
            );
        }
        // 아직 없는 경로도 같은 디렉터리 안의 같은 이름이면 같다
        assert!(same_path(&a, &dir.join("./a.jsonl")));

        assert!(
            check_paths("table", &a, Some(&a), None).is_err(),
            "--out=--texts 는 오류여야 함"
        );
        assert!(check_paths("table", &a, Some(&b), None).is_ok());
        assert!(
            check_paths("tokens", &a, Some(&b), Some(&dir.join("t.jsonl"))).is_err(),
            "tokens 의 --templates 는 오류여야 함"
        );
        assert!(
            check_paths("bodies", &a, None, Some(&dir.join("t.jsonl"))).is_err(),
            "bodies 의 --templates 는 오류여야 함"
        );
        assert!(
            check_paths("table", &a, None, Some(&a)).is_err(),
            "--templates=--texts 는 오류여야 함"
        );
        assert!(
            check_paths("table", &a, Some(&b), Some(&b)).is_err(),
            "--templates=--out 은 오류여야 함"
        );
        assert!(check_paths("table", &a, Some(&b), Some(&dir.join("t.jsonl"))).is_ok());
        // - 는 stdout 이라 파일과 겹치지 않는다
        assert!(check_paths("table", &a, Some(Path::new("-")), None).is_ok());
        assert!(check_paths("table", &a, Some(&b), Some(Path::new("-"))).is_ok());
        // 둘 다 stdout 이면 한 줄기에 뒤섞인다
        assert!(check_paths("table", &a, Some(Path::new("-")), Some(Path::new("-"))).is_err());
        assert!(check_paths("table", &a, None, Some(Path::new("-"))).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bodies_lines_are_validated() {
        let ok = parse_body_line(r#"["국세청장의 승인", 0]"#).unwrap();
        assert_eq!(ok, ("국세청장의 승인".to_string(), 0, "Qref".to_string()));
        let ok3 = parse_body_line(r#"["본문", 2, "Qz"]"#).unwrap();
        assert_eq!(ok3, ("본문".to_string(), 2, "Qz".to_string()));

        assert!(
            parse_body_line(r#"["본문", 0, 3]"#).is_err(),
            "pfx 가 문자열이 아니면 오류여야 함 (#755)"
        );
        assert!(
            parse_body_line(r#"["본문", 0, "Q", "extra"]"#).is_err(),
            "넷째 원소는 오류여야 함 (#755)"
        );
        assert!(
            parse_body_line(r#"{"body":"본문"}"#).is_err(),
            "배열이 아니면 오류여야 함"
        );
        assert!(
            parse_body_line(r#"["본문", -1]"#).is_err(),
            "n_refs 음수는 오류여야 함"
        );
        assert!(
            parse_body_line(r#"["본문"]"#).is_err(),
            "원소가 모자라면 오류여야 함"
        );
        assert!(parse_body_line("not json").is_err());
        // 거대한 n_refs 는 분석 전에 거부한다(#815).
        assert!(
            parse_body_line(r#"["본문", 4000000000]"#).is_err(),
            "거대한 n_refs 는 오류여야 함"
        );
        // 빈 pfx 는 자리표시자를 `a`·`b` 같은 한 글자로 만든다(#815).
        assert!(
            parse_body_line(r#"["본문", 1, ""]"#).is_err(),
            "빈 pfx 는 오류여야 함"
        );
        assert!(
            parse_body_line(r#"["본문", 1, "Q ref"]"#).is_err(),
            "공백이 든 pfx 는 오류여야 함"
        );
    }

    #[test]
    fn explicit_empty_paths_are_errors() {
        let opt = parse(&["--texts", "a", "--kiwi-lib", ""]).unwrap();
        assert!(
            check_explicit_path(&opt, "kiwi-lib").is_err(),
            "빈 --kiwi-lib 는 오류여야 함(#815)"
        );
        let opt2 = parse(&["--texts", "a", "--kiwi-model", "  "]).unwrap();
        assert!(
            check_explicit_path(&opt2, "kiwi-model").is_err(),
            "공백뿐인 --kiwi-model 은 오류여야 함(#815)"
        );
        let opt3 = parse(&["--texts", "a"]).unwrap();
        assert!(check_explicit_path(&opt3, "kiwi-model").is_ok());
        let opt4 = parse(&["--texts", "a", "--out", ""]).unwrap();
        assert!(
            check_explicit_path(&opt4, "out").is_err(),
            "빈 --out 은 오류여야 함"
        );
        let opt5 = parse(&["--texts", "a", "--templates", "  "]).unwrap();
        assert!(
            check_explicit_path(&opt5, "templates").is_err(),
            "공백뿐인 --templates 는 오류여야 함"
        );
    }

    #[test]
    fn sink_keeps_existing_output_until_commit() {
        let dir = std::env::temp_dir().join(format!("klaw_knp_sink_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("out.jsonl");
        std::fs::write(&p, "이전 산출물\n").unwrap();

        {
            let mut s = Sink::open(Some(&p), "out").unwrap();
            s.write_line("새 줄").unwrap();
            // commit 없이 버린다(오류로 끝난 경우)
        }
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "이전 산출물\n",
            "실패한 실행이 기존 산출물을 절삭했습니다"
        );

        let mut s = Sink::open(Some(&p), "out").unwrap();
        s.write_line("새 줄").unwrap();
        s.commit().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "새 줄\n");

        // 디렉터리 대상은 열기 단계에서 거부하고, rename 이 실패해도 Drop 이 임시 파일을 지운다.
        let sub = dir.join("as_dir");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(
            Sink::open(Some(&sub), "out").is_err(),
            "디렉터리 대상은 거부해야 합니다"
        );

        let p2 = dir.join("race_dir");
        let mut s2 = Sink::open(Some(&p2), "out").unwrap();
        s2.write_line("새 줄").unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        assert!(
            s2.commit().is_err(),
            "대상 자리에 디렉터리가 생기면 commit 은 실패해야 합니다"
        );
        assert_eq!(
            leftover(&dir),
            Vec::<String>::new(),
            "commit 실패 뒤 임시 파일이 남으면 안 됩니다"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn leftover(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp") || n.ends_with(".bak"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn sink_tmp_name_is_not_predictable_or_followed() {
        let dir = std::env::temp_dir().join(format!("klaw_knp_sink_tmp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("out.jsonl");
        // 예전 예측 가능 이름에 미리 심어 둔 파일·링크는 건드리지 않는다.
        let planted = dir.join(format!(".out.jsonl.{}.tmp", std::process::id()));
        std::fs::write(&planted, "심어 둔 파일\n").unwrap();

        let mut s = Sink::open(Some(&p), "out").unwrap();
        s.write_line("새 줄").unwrap();
        s.commit().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "새 줄\n");
        assert_eq!(
            std::fs::read_to_string(&planted).unwrap(),
            "심어 둔 파일\n",
            "예측 가능 이름의 파일을 덮었습니다"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn sink_commit_preserves_existing_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("klaw_knp_sink_perm_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("out.jsonl");
        std::fs::write(&p, "이전 산출물\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();

        let mut s = Sink::open(Some(&p), "out").unwrap();
        s.write_line("새 줄").unwrap();
        s.commit().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "새 줄\n");
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640, "기존 산출물 권한이 바뀌었습니다: {mode:o}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sink_commit_all_rolls_back_partial_replacement() {
        let dir = std::env::temp_dir().join(format!("klaw_knp_sink_pair_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out_p = dir.join("out.jsonl");
        let tpl_p = dir.join("tpl.jsonl");
        std::fs::write(&out_p, "이전 out\n").unwrap();
        std::fs::write(&tpl_p, "이전 tpl\n").unwrap();

        // 둘째 대상 자리에 디렉터리가 생기면 첫째도 새 산출물로 바뀌면 안 된다.
        let mut out = Sink::open(Some(&out_p), "out").unwrap();
        out.write_line("새 out").unwrap();
        let mut tpl = Sink::open(Some(&tpl_p), "templates").unwrap();
        tpl.write_line("새 tpl").unwrap();
        std::fs::remove_file(&tpl_p).unwrap();
        std::fs::create_dir_all(&tpl_p).unwrap();
        assert!(
            Sink::commit_all(vec![out, tpl]).is_err(),
            "디렉터리 대상이면 확정이 실패해야 합니다"
        );
        assert_eq!(
            std::fs::read_to_string(&out_p).unwrap(),
            "이전 out\n",
            "부분 교체가 남았습니다"
        );
        assert!(tpl_p.is_dir());
        assert_eq!(
            leftover(&dir),
            Vec::<String>::new(),
            "실패 뒤 임시·백업 파일이 남으면 안 됩니다"
        );

        // 둘 다 정상이면 한꺼번에 바뀐다.
        std::fs::remove_dir_all(&tpl_p).unwrap();
        std::fs::write(&tpl_p, "이전 tpl\n").unwrap();
        let mut out = Sink::open(Some(&out_p), "out").unwrap();
        out.write_line("새 out").unwrap();
        let mut tpl = Sink::open(Some(&tpl_p), "templates").unwrap();
        tpl.write_line("새 tpl").unwrap();
        Sink::commit_all(vec![out, tpl]).unwrap();
        assert_eq!(std::fs::read_to_string(&out_p).unwrap(), "새 out\n");
        assert_eq!(std::fs::read_to_string(&tpl_p).unwrap(), "새 tpl\n");
        assert_eq!(
            leftover(&dir),
            Vec::<String>::new(),
            "확정 뒤 임시·백업 파일이 남으면 안 됩니다"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "모의 표준 출력 파이프 끊김",
            ))
        }
    }

    #[test]
    fn sink_rolls_back_file_when_stream_flush_fails_and_read_batch_caps_line_bytes() {
        let dir = std::env::temp_dir().join(format!("klaw_knp_sink_rb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let out_file = dir.join("out.jsonl");
        std::fs::write(&out_file, "기존 산출물\n").unwrap();
        let mut file_sink = Sink::open(Some(&out_file), "out").unwrap();
        file_sink.write_line("새 산출물").unwrap();
        let stream_sink = Sink {
            w: Some(Box::new(FailingWriter)),
            tmp: None,
        };
        assert!(Sink::commit_all(vec![file_sink, stream_sink]).is_err());
        assert_eq!(
            std::fs::read_to_string(&out_file).unwrap(),
            "기존 산출물\n",
            "표준 출력 실패 시 파일 산출물이 부분 확정되면 안 됨"
        );
        assert_eq!(leftover(&dir), Vec::<String>::new());

        let fresh_file = dir.join("fresh.jsonl");
        let mut fresh_sink = Sink::open(Some(&fresh_file), "out").unwrap();
        fresh_sink.write_line("새 산출물").unwrap();
        let stream_sink2 = Sink {
            w: Some(Box::new(FailingWriter)),
            tmp: None,
        };
        assert!(Sink::commit_all(vec![fresh_sink, stream_sink2]).is_err());
        assert!(!fresh_file.exists(), "부분 확정된 새 파일이 남으면 안 됨");
        assert_eq!(leftover(&dir), Vec::<String>::new());

        let ok_json = format!("\"{}\"\n", "가".repeat(32));
        let mut ok_rd = std::io::Cursor::new(ok_json.into_bytes());
        let mut buf = Vec::new();
        let mut lineno = 0usize;
        let got = read_batch(&mut ok_rd, &mut buf, &mut lineno, 8, "table").unwrap();
        assert_eq!(got.len(), 1);

        let huge_line = format!("\"{}\"\n", "a".repeat(MAX_LINE_BYTES + 16));
        let mut bad_rd = std::io::Cursor::new(huge_line.into_bytes());
        let mut lineno2 = 0usize;
        let err = read_batch(&mut bad_rd, &mut buf, &mut lineno2, 8, "table").unwrap_err();
        assert!(err.contains("상한"), "상한 초과 오류 메시지 누락: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv10_knp_cache_sig_json_schema_and_subhashes() {
        let raw = cache_sig_json();
        assert!(
            raw.starts_with(r#"{"schema":1,"binary":"klaw-knp","bin_hash":"KLW_KNP_ALL_"#),
            "cache-sig top-level key order must be deterministic: {raw}"
        );
        let p_np = raw.find(r#""np_grammar":"#).expect("np_grammar");
        let p_st = raw.find(r#""store":"#).expect("store");
        assert!(
            p_np < p_st,
            "sub_hashes keys must be strictly ordered: {raw}"
        );

        let v: serde_json::Value = serde_json::from_str(&raw).expect("valid knp cache-sig json");
        assert_eq!(v["schema"], 1);
        assert_eq!(v["binary"], "klaw-knp");
        assert!(v["bin_hash"]
            .as_str()
            .unwrap_or("")
            .starts_with("KLW_KNP_ALL_"));
        assert!(v["sub_hashes"]["np_grammar"]
            .as_str()
            .unwrap_or("")
            .starts_with("KLW_KNP_NP_"));
        assert!(v["sub_hashes"]["store"]
            .as_str()
            .unwrap_or("")
            .starts_with("KLW_KNP_STORE_"));
    }

    #[test]
    fn inv10_knp_subhash_dependency_closure_issue26() {
        let calc = |base: &Path| {
            let np = buildsig_for_test::hash_files(
                base,
                subhash_specs_for_test::NP_GRAMMAR_FILES,
                subhash_specs_for_test::NP_GRAMMAR_PREFIX,
            );
            let st = buildsig_for_test::hash_files(
                base,
                subhash_specs_for_test::STORE_FILES,
                subhash_specs_for_test::STORE_PREFIX,
            );
            (np, st)
        };

        // 실제 컴파일 시 `build.rs`가 구운 `cache_sig_json()`의 서브해시가 `subhash_specs.rs` 계산값과 정확히 일치해야 함
        let real_manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let real_sigs = calc(real_manifest);
        let live_json: serde_json::Value =
            serde_json::from_str(&cache_sig_json()).expect("valid knp cache_sig_json");
        assert_eq!(
            live_json["sub_hashes"]["np_grammar"].as_str().unwrap(),
            real_sigs.0
        );
        assert_eq!(
            live_json["sub_hashes"]["store"].as_str().unwrap(),
            real_sigs.1
        );

        let dir = std::env::temp_dir().join(format!("klaw_knp_subhash_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let knp = dir.join("crates").join("klaw-knp");
        std::fs::create_dir_all(knp.join("src")).unwrap();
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
        std::fs::write(
            dir.join("crates").join("buildsig.rs"),
            include_bytes!("../../buildsig.rs"),
        )
        .unwrap();
        std::fs::write(knp.join("Cargo.toml"), "[package]\nname = \"klaw-knp\"\n").unwrap();
        std::fs::write(knp.join("build.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            knp.join("subhash_specs.rs"),
            include_bytes!("../subhash_specs.rs"),
        )
        .unwrap();
        for f in ["kiwi.rs", "lib.rs", "main.rs", "np.rs", "store.rs"] {
            std::fs::write(
                knp.join("src").join(f),
                format!("pub fn f() -> usize {{ {} }}\n", f.len()),
            )
            .unwrap();
        }
        let s0 = calc(&knp);
        // 양성: np.rs 토큰 변경 시 np_grammar 와 store 둘 다 무효화되어야 함 (`store.rs`가 `np.rs` 검증 함수 및 소스를 사용)
        std::fs::write(knp.join("src/np.rs"), "pub fn f() -> usize { 999 }\n").unwrap();
        let s_np = calc(&knp);
        assert_ne!(s0.0, s_np.0, "np.rs edit must invalidate np_grammar");
        assert_ne!(s0.1, s_np.1, "np.rs edit must invalidate store");

        // 양성 2: kiwi.rs 토큰 변경 시 np_grammar 와 store 둘 다 무효화되어야 함
        std::fs::write(knp.join("src/kiwi.rs"), "pub fn f() -> usize { 888 }\n").unwrap();
        let s_kw = calc(&knp);
        assert_ne!(s_np.0, s_kw.0, "kiwi.rs edit must invalidate np_grammar");
        assert_ne!(s_np.1, s_kw.1, "kiwi.rs edit must invalidate store");

        // 음성: store.rs 전용 변경 시 np_grammar 는 불변이고 store 만 무효화되어야 함
        std::fs::write(knp.join("src/store.rs"), "pub fn f() -> usize { 777 }\n").unwrap();
        let s_st = calc(&knp);
        assert_eq!(s_kw.0, s_st.0, "store.rs edit must preserve np_grammar");
        assert_ne!(s_kw.1, s_st.1, "store.rs edit must invalidate store");

        // 양성 3 (#30): 루트 Cargo.toml([workspace.dependencies]/[profile.release]) 변경 시 서브해시 회전
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n[profile.release]\noverflow-checks = true\n",
        )
        .unwrap();
        let s_ws = calc(&knp);
        assert_ne!(s_st.0, s_ws.0, "root Cargo.toml edit must invalidate np_grammar");
        assert_ne!(s_st.1, s_ws.1, "root Cargo.toml edit must invalidate store");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_bounded_line_crlf_boundary_and_batch_byte_cap() {
        // 1) 정확히 상한 길이인 내용에 CRLF 가 붙어도 받고, \r 은 내용에서 빠진다(음성: 상한+1 은 거부).
        let exact = "a".repeat(8);
        let crlf = format!("{exact}\r\n");
        let mut rd = std::io::Cursor::new(crlf.clone().into_bytes());
        let mut buf = Vec::new();
        let got = read_bounded_line(&mut rd, &mut buf, 8, 1).unwrap();
        assert_eq!(got.as_deref(), Some(exact.as_str()));
        // fill_buf 경계가 \r 과 \n 사이에 걸려도 같다.
        let mut small = BufReader::with_capacity(1, std::io::Cursor::new(crlf.into_bytes()));
        let got_split = read_bounded_line(&mut small, &mut buf, 8, 1).unwrap();
        assert_eq!(got_split.as_deref(), Some(exact.as_str()));
        // 개행 없이 끝난 마지막 줄의 끝 \r 은 기존 Lines 처럼 내용으로 남는다.
        let mut last = std::io::Cursor::new(format!("{exact}\r").into_bytes());
        let got_last = read_bounded_line(&mut last, &mut buf, 9, 1).unwrap();
        assert_eq!(got_last.as_deref(), Some(format!("{exact}\r").as_str()));
        // 상한+1 내용은 거부한다.
        let too_long = format!("\"{}\"\n", "a".repeat(8));
        let mut bad = std::io::Cursor::new(too_long.into_bytes());
        assert!(read_bounded_line(&mut bad, &mut buf, 9, 1).is_err());

        // 2) 배치 총량 상한: 줄당 상한보다 작아도 누적 바이트가 목표를 넘으면 배치를 끊는다.
        let rows = ["\"aaaaaaaaaa\"", "\"bbbbbbbbbb\"", "\"cccccccccc\""];
        let input = rows.join("\n") + "\n";
        let mut rd = std::io::Cursor::new(input.into_bytes());
        let mut lineno = 0usize;
        // 한 줄 12 바이트(따옴표 포함) · 목표 20 → 둘째 줄까지(24) 쌓고 끊는다.
        let first =
            read_batch_with_limit(&mut rd, &mut buf, &mut lineno, 4096, "table", 20).unwrap();
        assert_eq!(
            first,
            vec!["aaaaaaaaaa".to_string(), "bbbbbbbbbb".to_string()]
        );
        let second =
            read_batch_with_limit(&mut rd, &mut buf, &mut lineno, 4096, "table", 20).unwrap();
        assert_eq!(second, vec!["cccccccccc".to_string()]);
        assert_eq!(lineno, 3);
    }
}
