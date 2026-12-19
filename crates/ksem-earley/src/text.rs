//! 파이썬·검증 도구와 주고받는 줄 단위 텍스트 형식(의존성 없이 읽고 쓰기 위해).
//!
//! 입력:
//! ```text
//! G <기호 수> <비단말 마스크> <빈 규칙 기호 마스크> <Elems 또는 -1> <Args 또는 -1>
//! R <좌변> <요구 마스크> <우변 기호...>      (규칙 수만큼)
//! S <시작 기호>                              (문장마다)
//! L <품사 번호...>                           (어절마다)
//! E                                          (문장 끝)
//! ```
//! 출력(문장마다):
//! - `--cert` 사용 시:
//!   `C <인증 항목 수> <근거 없음> <ok|bad@자리> <줄인 인증 항목 수> <비가지치기 항목 수> <closed|오류> <same> <req_same> <pcl>`
//!   (파싱 성공 시 `T <파스 트리 수>` 추가)
//! - 파싱 실패 시: `NO <best_k>`
//! - 파싱 성공 시: `OK <n> <기호 노드 수> <항목 노드 수>` 뒤에
//!   `s <규칙>:<항목|->...` 줄과 `i <앞|->:t<어절>.<후보>|<앞|->:s<노드>...` 줄.
use crate::{extract_dag, recognize, Child, Grammar, Limits, Rule, MAX_SYMS};
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};

/// 텍스트 입력 전체 바이트 상한(16 MiB) 및 한 줄 바이트 상한(256 KiB).
pub const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 256 * 1024;

fn trunc_tok(s: &str) -> String {
    const MAX_CHARS: usize = 32;
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i == MAX_CHARS {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn parse_tok<T: std::str::FromStr>(s: &str, label: &str) -> Result<T, String> {
    s.parse::<T>().map_err(|_| format!("{label}: {}", trunc_tok(s)))
}

fn opt_special(s: &str) -> Result<Option<usize>, String> {
    let v: i64 = parse_tok(s, "수가 아님")?;
    if v == -1 {
        Ok(None)
    } else if v >= 0 {
        usize::try_from(v).map(Some).map_err(|_| format!("범위 밖 기호 번호: {}", trunc_tok(s)))
    } else {
        Err(format!("특수 기호는 -1 또는 0 이상이어야 함: {}", trunc_tok(s)))
    }
}

fn o(v: Option<usize>) -> String {
    v.map_or("-".into(), |x| x.to_string())
}

fn parse_dump_dir(var_name: &str) -> Result<Option<PathBuf>, String> {
    let Some(raw) = std::env::var_os(var_name) else {
        return Ok(None);
    };
    if raw.is_empty() {
        return Err(format!("{var_name} 환경변수가 비어 있음"));
    }
    let dir = PathBuf::from(raw);
    let meta = std::fs::metadata(&dir)
        .map_err(|e| format!("{var_name} 디렉터리 확인 실패: {e}"))?;
    if !meta.is_dir() {
        return Err(format!("{var_name} 경로가 디렉터리가 아님"));
    }
    Ok(Some(dir))
}

/// 디렉터리 안의 기존 `<prefix><NNNNN>.lean` 최대 번호 뒤부터 `create_new(true)`로 배타 생성합니다.
/// 중간 번호가 비어 있어도 기존 파일을 절대 덮어쓰지 않으며 병렬 프로세스 간에도 충돌하지 않습니다.
fn write_exclusive_lean_dump(dir: &Path, prefix: &str, body: &str) -> Result<PathBuf, String> {
    let mut next_idx: usize = 0;
    let entries = std::fs::read_dir(dir).map_err(|e| format!("덤프 디렉터리 읽기 실패: {e}"))?;
    for ent in entries {
        let ent = ent.map_err(|e| format!("덤프 항목 읽기 실패: {e}"))?;
        let name = ent.file_name();
        let Some(s) = name.to_str() else { continue };
        if let Some(rest) = s.strip_prefix(prefix).and_then(|r| r.strip_suffix(".lean")) {
            if let Ok(n) = rest.parse::<usize>() {
                next_idx = next_idx.max(n.saturating_add(1));
            }
        }
    }
    for attempt in 0..10_000usize {
        let idx = next_idx.saturating_add(attempt);
        let candidate = dir.join(format!("{prefix}{idx:05}.lean"));
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(body.as_bytes()).and_then(|()| f.flush()) {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(format!("덤프 파일 쓰기 실패: {e}"));
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("덤프 파일 생성 실패: {e}")),
        }
    }
    Err("덤프 파일 번호 할당 상한 초과".into())
}

/// 입력 전체를 읽어 문장마다 결과를 이어 붙인 문자열을 돌려줍니다.
pub fn run(input: &str, limits: Limits) -> Result<String, String> {
    run_with(input, limits, false)
}

/// `cert` 이면 문장마다 인증서·닫힘 불변식을 검증하고 9필드 `C` 줄(파싱 성공 시 `T` 줄 포함)을 덧붙입니다.
/// 인증 진단이 하나라도 실패하면 조용히 `OK`를 출력하지 않고 즉시 `Err`를 돌려줍니다.
pub fn run_with(input: &str, limits: Limits, cert: bool) -> Result<String, String> {
    let mut out = Vec::new();
    run_streaming(std::io::Cursor::new(input.as_bytes()), &mut out, limits, cert)?;
    String::from_utf8(out).map_err(|_| "내부 출력 UTF-8 변환 실패".into())
}

/// 스트리밍 리더에서 줄 단위로 읽어 문장이 끝날 때마다(`E`) 즉시 `writer`에 기록하고 플러시합니다.
/// 뒤 문장에서 오류가 발생해도 이미 확정된 앞 문장의 출력은 버려지지 않습니다.
pub fn run_streaming<R: BufRead, W: Write>(
    mut reader: R,
    writer: &mut W,
    limits: Limits,
    cert: bool,
) -> Result<(), String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        NeedHead,
        Rules,
        InSent(usize),
        AfterSent,
    }

    if limits.max_rules == 0 {
        return Err("유효하지 않은 상한: max_rules=0".into());
    }

    let mut total_bytes = 0usize;
    let mut buf = Vec::new();
    let mut phase = Phase::NeedHead;

    let mut num_syms = 0usize;
    let mut nonterm = 0u64;
    let mut nullable = 0u64;
    let mut elems_sym: Option<usize> = None;
    let mut args_sym: Option<usize> = None;

    let mut rules: Vec<Rule> = Vec::new();
    let mut g: Option<Grammar> = None;
    let mut lat: Vec<Vec<usize>> = Vec::new();
    let mut sent_out = String::new();

    loop {
        buf.clear();
        let nread = {
            let mut chunk = (&mut reader).take((MAX_LINE_BYTES + 1) as u64);
            chunk.read_until(b'\n', &mut buf).map_err(|e| format!("입력 읽기 오류: {e}"))?
        };
        if nread == 0 {
            break;
        }
        if nread > MAX_LINE_BYTES && !buf.ends_with(b"\n") {
            return Err(format!("한 줄 길이 상한 초과 ({MAX_LINE_BYTES} bytes)"));
        }
        total_bytes = total_bytes
            .checked_add(nread)
            .filter(|&tot| tot <= MAX_TEXT_BYTES)
            .ok_or_else(|| format!("전체 입력 크기 상한 초과 ({MAX_TEXT_BYTES} bytes)"))?;

        let raw_line = std::str::from_utf8(&buf).map_err(|_| "입력이 유효한 UTF-8이 아님".to_string())?;
        let line = raw_line.trim_end_matches(['\r', '\n']);

        if phase == Phase::NeedHead {
            let mut w = line.split_whitespace();
            if w.next() != Some("G") {
                return Err("첫 줄은 G".into());
            }
            let g_toks: Vec<&str> = w.take(6).collect();
            if g_toks.len() != 5 {
                return Err("G 줄은 값 5개".into());
            }
            num_syms = parse_tok(g_toks[0], "수가 아님(기호 수)")?;
            if num_syms == 0 || num_syms > MAX_SYMS {
                return Err(format!("기호 수 범위 초과: {num_syms}"));
            }
            nonterm = parse_tok(g_toks[1], "유효하지 않은 비단말 마스크")?;
            nullable = parse_tok(g_toks[2], "유효하지 않은 빈 규칙 마스크")?;
            elems_sym = opt_special(g_toks[3])?;
            args_sym = opt_special(g_toks[4])?;
            phase = Phase::Rules;
            continue;
        }

        let mut w = line.split_whitespace();
        match w.next() {
            Some("R") => {
                if phase != Phase::Rules {
                    return Err("S 뒤에는 R 줄을 둘 수 없음".into());
                }
                if rules.len() >= limits.max_rules {
                    return Err(format!("규칙 수 상한 초과: {}", limits.max_rules));
                }
                let Some(lhs_tok) = w.next() else { return Err("R 줄이 짧음".into()) };
                let Some(req_tok) = w.next() else { return Err("R 줄이 짧음".into()) };
                let lhs: usize = parse_tok(lhs_tok, "수가 아님(R 좌변)")?;
                let req: u64 = parse_tok(req_tok, "수가 아님(R 요구 마스크)")?;
                let mut rhs = Vec::new();
                for tok in w {
                    if rhs.len() >= limits.max_rhs {
                        return Err(format!("우변 길이 상한 초과: {}", limits.max_rhs));
                    }
                    rhs.push(parse_tok::<usize>(tok, "수가 아님(R 우변)")?);
                }
                rules.push(Rule { lhs, req, rhs });
            }
            Some("S") => {
                if matches!(phase, Phase::InSent(_)) {
                    return Err("이전 문장 E 없이 S 중복".into());
                }
                let Some(st_tok) = w.next() else { return Err("S 줄은 시작 기호 1개여야 함".into()) };
                if w.next().is_some() {
                    return Err("S 줄은 시작 기호 1개여야 함".into());
                }
                let start: usize = parse_tok(st_tok, "수가 아님(시작 기호)")?;
                if g.is_none() {
                    g = Some(
                        Grammar::new(
                            num_syms,
                            nonterm,
                            nullable,
                            std::mem::take(&mut rules),
                            elems_sym,
                            args_sym,
                            limits,
                        )
                        .map_err(|e| format!("문법 오류: {e:?}"))?,
                    );
                }
                lat.clear();
                phase = Phase::InSent(start);
            }
            Some("L") => {
                if !matches!(phase, Phase::InSent(_)) {
                    return Err("열린 문장(S) 없이 L".into());
                }
                if lat.len() >= limits.max_len {
                    return Err(format!("문장 길이 상한 초과: {}", limits.max_len));
                }
                let mut cell = Vec::new();
                for tok in w {
                    if cell.len() >= num_syms {
                        return Err(format!("어절 품사 후보 수 상한 초과: {num_syms}"));
                    }
                    cell.push(parse_tok::<usize>(tok, "수가 아님(품사 번호)")?);
                }
                lat.push(cell);
            }
            Some("E") => {
                if w.next().is_some() {
                    return Err("E 줄에 여분 토큰이 있음".into());
                }
                let Phase::InSent(start) = phase else {
                    return Err("열린 문장(S) 없이 E".into());
                };
                phase = Phase::AfterSent;
                let cur_lat = std::mem::take(&mut lat);
                let gr = g.as_ref().ok_or("S 없이 E")?;
                let c = recognize(gr, &cur_lat, start).map_err(|e| format!("인식 오류: {e:?}"))?;
                sent_out.clear();
                if cert {
                    let closed_dir = parse_dump_dir("KSEM_CLOSED_LEAN_DIR")?;
                    let cert_dir = parse_dump_dir("KSEM_CERT_LEAN_DIR")?;

                    let (ct, missing) = crate::certificate(&c);
                    if missing > 0 {
                        return Err(format!("인증서 근거 누락: {missing}건"));
                    }
                    if let Err(bad_at) = crate::check_certificate(gr, &cur_lat, &ct) {
                        return Err(format!("인증서 검증 실패: bad@{bad_at}"));
                    }
                    let pruned_cert = if c.parsed(start) {
                        let Some(r) = crate::root_index(&c, &ct, start) else {
                            return Err("파싱 성공 차트에 인증서 루트 없음".into());
                        };
                        let pc = crate::prune_certificate(&ct, r);
                        if pc.is_empty() || crate::check_certificate(gr, &cur_lat, &pc).is_err() {
                            return Err("줄인 인증서 검사 실패".into());
                        }
                        Some(pc)
                    } else {
                        None
                    };
                    let pruned_len = pruned_cert.as_ref().map_or(0, |pc| pc.len());
                    let full = crate::recognize_with(gr, &cur_lat, start, false)
                        .map_err(|e| format!("비가지치기 인식 오류: {e:?}"))?;
                    crate::check_closed(gr, &cur_lat, start, &full.items)
                        .map_err(|e| format!("비가지치기 차트 닫힘 실패: {e}"))?;
                    let same = full.parsed(start) == c.parsed(start);
                    if !same {
                        return Err("가지치기 전후 파싱 결과 불일치".into());
                    }
                    let req_same = {
                        let sr = crate::sym_req(gr);
                        gr.rules.iter().all(|r| r.req == r.rhs.iter().fold(0u64, |a, &x| a | sr[x]))
                    };
                    if !req_same {
                        return Err("규칙 요구 마스크가 고정점과 불일치".into());
                    }
                    crate::check_closed_with(gr, &cur_lat, start, &c.items, true)
                        .map_err(|e| format!("줄인 차트 닫힘 실패: {e}"))?;

                    let mut written_closed: Option<PathBuf> = None;
                    if let Some(ref dir) = closed_dir {
                        let (ts, bs, ws) = crate::lean_closed_tables(gr, &c.items, c.n)
                            .map_err(|e| format!("Lean 표 직렬화 실패: {e}"))?;
                        let (srs, rrs) = crate::lean_req(gr);
                        let (gs, ls, _) = crate::lean_cert(gr, &cur_lat, &[]);
                        let body = format!(
                            "import KLawC.Theories.EarleyCert\nopen KLawC.EarleyCert\nset_option maxRecDepth 1000000\n\n-- 항목 {}\ndef g : Gram := {gs}\ndef lat : Lat := {ls}\ndef T : Table := {ts}\ndef byLhs : List (List Nat) := {bs}\ndef W : Waits := {ws}\ndef symReq : List (List Nat) := {srs}\ndef ruleReq : List (List Nat) := {rrs}\n\nexample : reqOk g symReq ruleReq = true := by decide +kernel\nexample : closedT g lat {start} T byLhs W ruleReq = true := by decide +kernel\n",
                            c.items.len()
                        );
                        written_closed = Some(write_exclusive_lean_dump(dir, "Closed", &body)?);
                    }
                    if let (Some(ref dir), Some(ref pc)) = (cert_dir, &pruned_cert) {
                        let (gs, ls, cs) = crate::lean_cert(gr, &cur_lat, pc);
                        let body = format!(
                            "import KLawC.Theories.EarleyCert\nopen KLawC.EarleyCert\nset_option maxRecDepth 100000\n\ndef g : Gram := {gs}\ndef lat : Lat := {ls}\ndef cert : List Entry := {cs}\n\nexample : valid g lat cert = true := by decide +kernel\n"
                        );
                        if let Err(e) = write_exclusive_lean_dump(dir, "Cert", &body) {
                            if let Some(p) = written_closed {
                                let _ = std::fs::remove_file(p);
                            }
                            return Err(e);
                        }
                    }

                    writeln!(
                        sent_out,
                        "C {} 0 ok {} {} closed true true true",
                        ct.len(),
                        pruned_len,
                        full.items.len()
                    )
                    .unwrap();
                }
                if !c.parsed(start) {
                    writeln!(sent_out, "NO {}", c.best_prefix()).unwrap();
                } else {
                    let d = extract_dag(&c, start);
                    if cert {
                        writeln!(sent_out, "T {}", crate::count_trees(&d)).unwrap();
                    }
                    writeln!(sent_out, "OK {} {} {}", c.n, d.sym_nodes.len(), d.item_nodes.len()).unwrap();
                    for s in &d.sym_nodes {
                        sent_out.push('s');
                        for &(ri, iid) in s {
                            write!(sent_out, " {}:{}", ri, o(iid)).unwrap();
                        }
                        sent_out.push('\n');
                    }
                    for it in &d.item_nodes {
                        sent_out.push('i');
                        for &(p, ch) in it {
                            match ch {
                                Child::Term { m, stem } => write!(sent_out, " {}:t{}.{}", o(p), m, stem).unwrap(),
                                Child::Sym(s) => write!(sent_out, " {}:s{}", o(p), s).unwrap(),
                            }
                        }
                        sent_out.push('\n');
                    }
                }
                writer
                    .write_all(sent_out.as_bytes())
                    .and_then(|()| writer.flush())
                    .map_err(|e| format!("출력 쓰기 오류: {e}"))?;
            }
            Some(x) => return Err(format!("모르는 줄: {}", trunc_tok(x))),
            None => {}
        }
    }
    match phase {
        Phase::AfterSent => Ok(()),
        Phase::NeedHead => Err("빈 입력".into()),
        Phase::InSent(_) => Err("문장 끝 E 누락".into()),
        Phase::Rules => Err("문장(S..E)이 없음".into()),
    }
}
