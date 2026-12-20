//! `klaw-kb`: 국가법령정보센터 법령정보 지식베이스 수집·게이트·단건 추적 CLI (#368).
//!
//! 인자는 명령마다 정해진 것만 받는다. 알 수 없는 옵션·위치 인자·중복 옵션·값 없는 옵션은
//! 조용히 버리지 않고 시작 전에 실패한다 (#756).
use klaw_kb::client::{
    validate_base_url, validate_rps, KbClient, PageOutcome, DEFAULT_BASE_URL, DEFAULT_RPS,
    MAX_PAGES, PAGE_DISPLAY,
};
use klaw_kb::extract::{
    extract_failures_consistent, extract_query_terms, load_or_extract_failures, save_failures_cache,
};
use klaw_kb::gate::{compute_unique_rescued, run_gate, verify_emitted_table};
use klaw_kb::import_snap::import_snapshot_to_cache;
use klaw_kb::store::{write_atomic_synced, KbStore};
use ksem_front::kterm::TermTable;
use ksem_front::{analyze_item_with_table, analyze_text_with_table};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// 수집 대상 API 타깃.
const KNOWN_TARGETS: &[&str] = &[
    "lstrmAI",
    "dlytrm",
    "dlytrmRlt",
    "lstrmRlt",
    "lstrmRltJo",
    "joRltLstrm",
];
/// 기본 수집 타깃: 게이트가 실제 소비하는 3종만 기본값으로 두고, 미소비 타깃(`dlytrm`, `lstrmRltJo`, `joRltLstrm`)은 명시 지정 시에만 수집한다 (#12).
const DEFAULT_TARGETS: &[&str] = &["lstrmAI", "dlytrmRlt", "lstrmRlt"];
/// 질의 수 상한 기본값.
const DEFAULT_MAX_QUERIES: u64 = 300;
/// 규칙 하나가 새로 읽어야 하는 최소 가중 건수 기본값.
const DEFAULT_MIN_GAIN: u64 = 2;

fn usage() {
    eprintln!(
        "사용법: klaw-kb <명령> [인자...]\n\
         \n\
         명령:\n\
           fetch        --cache <DIR> [--from-build <OUT>] [--queries <FILE>] [--targets lstrmAI,dlytrmRlt,lstrmRlt]\n\
                        [--max-queries N] [--rps 4] [--oc <KEY>] [--base-url <URL>] [--refresh]\n\
           import-snap  --snap <SNAP_DIR> --cache <DIR> [--jobs N] [--limit N]\n\
           gate         --cache <DIR> --build <OUT> --work <DIR> [--min-gain 2] [--accept <OUT_JSON>]\n\
           inspect      --rules <JSON> --text <문장> [--item]\n\
         \n\
         숫자 옵션:\n\
           --max-queries  최대 질의 수(1 이상, 기본 300). 0 은 허용하지 않는다.\n\
           --min-gain     규칙 하나가 새로 읽어야 하는 최소 가중 건수(1 이상, 기본 2).\n\
           --rps          초당 요청 상한(0.01 이상 1000 이하, 기본 4).\n\
         \n\
         알 수 없는 옵션·위치 인자·중복 옵션·값 없는 옵션은 시작 전에 오류로 끝난다."
    );
}

struct Spec {
    opts: &'static [&'static str],
    flags: &'static [&'static str],
}

fn spec_for(cmd: &str) -> Spec {
    match cmd {
        "fetch" => Spec {
            opts: &[
                "cache",
                "from-build",
                "queries",
                "targets",
                "max-queries",
                "rps",
                "oc",
                "base-url",
            ],
            flags: &["refresh", "help"],
        },
        "gate" => Spec {
            opts: &["cache", "build", "work", "min-gain", "accept"],
            flags: &["help"],
        },
        "inspect" => Spec {
            opts: &["rules", "text"],
            flags: &["item", "help"],
        },
        "import-snap" => Spec {
            opts: &["snap", "cache", "jobs", "limit"],
            flags: &["help"],
        },
        _ => Spec {
            opts: &[],
            flags: &["help"],
        },
    }
}

fn is_known_command(cmd: &str) -> bool {
    matches!(cmd, "fetch" | "import-snap" | "gate" | "inspect")
}

fn looks_like_swallowed_option(spec: &Spec, key: &str, v: &str) -> bool {
    let Some(rest) = v.strip_prefix("--") else {
        return false;
    };
    if key != "text" {
        return true;
    }
    let name = rest.split('=').next().unwrap_or(rest);
    name.is_empty() || spec.opts.contains(&name) || spec.flags.contains(&name)
}

fn parse_args(
    cmd: &str,
    args: &[String],
) -> Result<(BTreeMap<String, String>, BTreeSet<String>), String> {
    let spec = spec_for(cmd);
    let mut opts = BTreeMap::new();
    let mut flags = BTreeSet::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let Some(key) = a.strip_prefix("--") else {
            return Err(format!("알 수 없는 위치 인자: {a}"));
        };
        if key.is_empty() {
            return Err("빈 옵션 이름입니다".to_string());
        }
        if key.contains('=') {
            return Err(format!(
                "옵션에 값을 붙여 쓸 수 없습니다(값은 띄어 씁니다): {a}"
            ));
        }
        if spec.flags.contains(&key) {
            if !flags.insert(key.to_string()) {
                return Err(format!("옵션이 중복되었습니다: {a}"));
            }
            i += 1;
            continue;
        }
        if !spec.opts.contains(&key) {
            return Err(format!("알 수 없거나 이 명령에서 쓰지 않는 옵션: {a}"));
        }
        let Some(v) = args.get(i + 1) else {
            return Err(format!("옵션 값이 없습니다: {a}"));
        };
        if v.is_empty() || looks_like_swallowed_option(&spec, key, v) {
            return Err(format!("옵션 값이 없습니다: {a}"));
        }
        if opts.insert(key.to_string(), v.clone()).is_some() {
            return Err(format!("옵션이 중복되었습니다: {a}"));
        }
        i += 2;
    }
    Ok((opts, flags))
}

fn parse_u64_opt(
    opts: &BTreeMap<String, String>,
    key: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    let Some(s) = opts.get(key) else {
        return Ok(default);
    };
    let n: u64 = s
        .trim()
        .parse()
        .map_err(|_| format!("--{key} 는 정수여야 합니다: {s}"))?;
    if n < min || n > max {
        return Err(format!("--{key} 는 {min} 이상 {max} 이하여야 합니다: {n}"));
    }
    Ok(n)
}

fn parse_rps(opts: &BTreeMap<String, String>) -> Result<f64, String> {
    let Some(s) = opts.get("rps") else {
        return Ok(DEFAULT_RPS);
    };
    let v: f64 = s
        .trim()
        .parse()
        .map_err(|_| format!("--rps 는 수여야 합니다: {s}"))?;
    validate_rps(v)
}

fn parse_targets(opts: &BTreeMap<String, String>) -> Result<Vec<String>, String> {
    let Some(s) = opts.get("targets") else {
        return Ok(DEFAULT_TARGETS.iter().map(|t| (*t).to_string()).collect());
    };
    let mut out: Vec<String> = Vec::new();
    for raw in s.split(',') {
        let t = raw.trim();
        if t.is_empty() {
            return Err("--targets 에 빈 항목이 있습니다".to_string());
        }
        if !KNOWN_TARGETS.contains(&t) {
            return Err(format!(
                "지원하지 않는 target: {t} (가능: {})",
                KNOWN_TARGETS.join(",")
            ));
        }
        if out.iter().any(|x| x == t) {
            return Err(format!("--targets 에 같은 타깃이 두 번 있습니다: {t}"));
        }
        out.push(t.to_string());
    }
    if out.is_empty() {
        return Err("--targets 가 비어 있습니다".to_string());
    }
    Ok(out)
}

type FreshFailures = Option<(String, Vec<klaw_kb::model::FailureRecord>)>;

fn load_queries(
    opts: &BTreeMap<String, String>,
    cache_dir: &Path,
    max_q: usize,
    refresh: bool,
) -> Result<(Vec<String>, FreshFailures), String> {
    if opts.contains_key("queries") && opts.contains_key("from-build") {
        return Err(
            "--queries 와 --from-build 는 함께 쓸 수 없습니다(하나만 지정하세요)".to_string(),
        );
    }
    if let Some(qf) = opts.get("queries") {
        let f = File::open(qf).map_err(|e| format!("질의 파일 열기 실패: {e}"))?;
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        let mut qs = Vec::new();
        let mut seen = BTreeSet::new();
        let mut dup_count = 0usize;
        let mut line_no = 0usize;
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    return Err(format!("질의 파일 읽기 실패 ({qf}): {e}"));
                }
            }
            line_no += 1;
            let line = std::str::from_utf8(&raw)
                .map_err(|_| format!("질의 파일 {line_no}행이 UTF-8 이 아닙니다: {qf}"))?;
            let line = if line_no == 1 {
                line.strip_prefix('\u{feff}').unwrap_or(line)
            } else {
                line
            };
            let t = line.trim();
            if !t.is_empty() && !t.starts_with('#') {
                if seen.insert(t.to_string()) {
                    qs.push(t.to_string());
                } else {
                    dup_count += 1;
                }
            }
        }
        if dup_count > 0 {
            eprintln!("[klaw-kb] 참고: 질의 파일 중복 질의 {dup_count}건을 제거했습니다");
        }
        if qs.len() > max_q {
            eprintln!(
                "[klaw-kb] 경고: 질의 {}건 중 --max-queries 상한({max_q})을 넘는 {}건을 제외합니다",
                qs.len(),
                qs.len() - max_q
            );
            qs.truncate(max_q);
        }
        return Ok((qs, None));
    }
    if let Some(build) = opts.get("from-build") {
        if refresh {
            let (build_id, failures) = extract_failures_consistent(Path::new(build))?;
            let qs = extract_query_terms(&failures, max_q);
            return Ok((qs, Some((build_id, failures))));
        }
        let failures =
            load_or_extract_failures(Path::new(build), &cache_dir.join("failures.jsonl"))?;
        return Ok((extract_query_terms(&failures, max_q), None));
    }
    Err("--queries <FILE> 또는 --from-build <OUT> 중 하나가 필요합니다.".to_string())
}

fn collect_pages<T, F>(
    store: &KbStore,
    file: &str,
    target: &str,
    query: &str,
    mut fetch: F,
) -> Result<usize, String>
where
    T: serde::Serialize,
    F: FnMut(u32) -> Result<PageOutcome<T>, String>,
{
    let mut page: u32 = 1;
    let mut fetched_rows: u64 = 0;
    let mut known_total: u64 = 0;
    let mut seen_pages: BTreeSet<String> = BTreeSet::new();
    let mut seen_items: BTreeSet<String> = BTreeSet::new();
    let mut skipped: BTreeMap<String, u64> = BTreeMap::new();
    let mut pending: Vec<T> = Vec::new();
    loop {
        let p = fetch(page)?;
        for (why, n) in &p.skipped {
            *skipped.entry(why.clone()).or_insert(0) += n;
        }
        if !p.items.is_empty() {
            let fingerprint = serde_json::to_string(&p.items).unwrap_or_default();
            if !seen_pages.insert(fingerprint) {
                return Err(format!(
                    "같은 페이지가 반복되었습니다(page={page}). 수집을 중단합니다"
                ));
            }
            let mut new_in_page = 0usize;
            for item in p.items {
                let item_key = serde_json::to_string(&item).unwrap_or_default();
                if seen_items.insert(item_key) {
                    pending.push(item);
                    new_in_page += 1;
                }
            }
            if new_in_page == 0 {
                return Err(format!(
                    "같은 페이지 항목이 반복되었습니다(page={page}). 수집을 중단합니다"
                ));
            }
        }
        fetched_rows += p.raw_rows;
        known_total = known_total.max(p.total);
        if known_total > 0 && fetched_rows >= known_total {
            break;
        }
        if p.raw_rows == 0 || p.raw_rows < PAGE_DISPLAY as u64 {
            if known_total > 0 && fetched_rows < known_total {
                return Err(format!(
                    "응답 총건수({})에 못 미치는 {}행만 받았습니다(page={page}). 수집을 중단합니다",
                    known_total, fetched_rows
                ));
            }
            break;
        }
        if page >= MAX_PAGES {
            return Err(format!(
                "총건수 없이 {MAX_PAGES}페이지를 넘겨 수집을 중단합니다(총건수 누락 응답)"
            ));
        }
        page += 1;
    }
    let written = pending.len();
    if !pending.is_empty() {
        store.append_jsonl(file, &pending)?;
    }
    if !skipped.is_empty() {
        eprintln!("[klaw-kb] 경고: {target} '{query}' 응답 {fetched_rows}행 중 제외 {skipped:?}");
    }
    Ok(written)
}

fn resolve_oc_value(
    cli: Option<&str>,
    klaw_oc: Option<&str>,
    law_oc: Option<&str>,
) -> Option<String> {
    // klaw-fetch 와 같은 계약(#903): 앞뒤 공백을 다듬고, 빈 값·공백뿐인 값은 다음 출처로 넘어간다.
    for v in [cli, klaw_oc, law_oc] {
        if let Some(t) = v.map(str::trim).filter(|t| !t.is_empty()) {
            return Some(t.to_string());
        }
    }
    None
}

fn cmd_fetch(opts: &BTreeMap<String, String>, flags: &BTreeSet<String>) -> Result<(), String> {
    let cache_dir = opts
        .get("cache")
        .ok_or_else(|| "--cache <DIR>가 필요합니다.".to_string())?;
    let klaw_oc = std::env::var("KLAW_OC").ok();
    let law_oc = std::env::var("LAW_OC").ok();
    let oc = resolve_oc_value(
        opts.get("oc").map(String::as_str),
        klaw_oc.as_deref(),
        law_oc.as_deref(),
    )
    .ok_or_else(|| {
        "인증키(OC)가 없습니다. --oc 인자 또는 KLAW_OC/LAW_OC 환경변수를 설정하세요."
            .to_string()
    })?;
    let base_url = opts
        .get("base-url")
        .map(String::as_str)
        .unwrap_or(DEFAULT_BASE_URL);
    validate_base_url(base_url)?;
    let rps = parse_rps(opts)?;
    let targets = parse_targets(opts)?;
    let max_q = parse_u64_opt(opts, "max-queries", DEFAULT_MAX_QUERIES, 1, 100_000)? as usize;
    let refresh = flags.contains("refresh");

    let store = KbStore::open(Path::new(cache_dir))?;
    let _lock = store.lock()?;
    let (queries, fresh_failures) = load_queries(opts, Path::new(cache_dir), max_q, refresh)?;
    if queries.is_empty() {
        return Err("수집할 질의어가 비어 있습니다.".to_string());
    }
    if refresh {
        let moved = store.reset_collected()?;
        if !moved.is_empty() {
            eprintln!(
                "[klaw-kb] --refresh: 기존 수집 파일 {}건을 *.prev 로 옮겼습니다 ({moved:?})",
                moved.len()
            );
        }
        if let Some((build_id, failures)) = &fresh_failures {
            save_failures_cache(&store.path("failures.jsonl"), build_id, failures)?;
        }
    }
    let mut done: BTreeSet<(String, String)> = if refresh {
        BTreeSet::new()
    } else {
        store.load_done_strict()?.into_keys().collect()
    };
    let mut client = KbClient::new(base_url, oc, rps, 20)?;

    let total_calls = (targets.len() * queries.len()) as u64;
    let mut ok_calls = 0u64;
    let mut fail_calls = 0u64;
    let mut skip_calls = 0u64;
    let mut fails_by_target: BTreeMap<String, u64> = BTreeMap::new();

    for target in &targets {
        for q in &queries {
            let key = (target.clone(), q.clone());
            if done.contains(&key) {
                skip_calls += 1;
                let done_now = ok_calls + fail_calls + skip_calls;
                if done_now.is_multiple_of(500) || done_now == total_calls {
                    eprintln!("[klaw-kb fetch] 진행: {done_now}/{total_calls} (성공 {ok_calls}, 건너뜀 {skip_calls}, 실패 {fail_calls})");
                }
                continue;
            }
            let res: Result<usize, String> = match target.as_str() {
                "lstrmAI" => collect_pages(&store, "lstrm_ai.jsonl", target, q, |page| {
                    client.fetch_lstrm_ai(q, page, PAGE_DISPLAY)
                }),
                "dlytrm" => collect_pages(&store, "dlytrm.jsonl", target, q, |page| {
                    client.fetch_dlytrm(q, page, PAGE_DISPLAY)
                }),
                "dlytrmRlt" => client.fetch_dlytrm_rlt(q).and_then(|p| {
                    let n = p.items.len();
                    if !p.skipped.is_empty() {
                        eprintln!(
                            "[klaw-kb] 경고: {target} '{q}' 응답 {}행 중 제외 {:?}",
                            p.raw_rows, p.skipped
                        );
                    }
                    store.append_jsonl("dlytrm_rlt.jsonl", &p.items)?;
                    Ok(n)
                }),
                "lstrmRlt" => client.fetch_lstrm_rlt(q).and_then(|p| {
                    let n = p.items.len();
                    if !p.skipped.is_empty() {
                        eprintln!(
                            "[klaw-kb] 경고: {target} '{q}' 응답 {}행 중 제외 {:?}",
                            p.raw_rows, p.skipped
                        );
                    }
                    store.append_jsonl("lstrm_rlt.jsonl", &p.items)?;
                    Ok(n)
                }),
                "lstrmRltJo" => client.fetch_lstrm_rlt_jo(q).and_then(|p| {
                    let n = p.items.len();
                    if !p.skipped.is_empty() {
                        eprintln!(
                            "[klaw-kb] 경고: {target} '{q}' 응답 {}행 중 제외 {:?}",
                            p.raw_rows, p.skipped
                        );
                    }
                    store.append_jsonl("article_rlt.jsonl", &p.items)?;
                    Ok(n)
                }),
                "joRltLstrm" => client.fetch_jo_rlt_lstrm(q).and_then(|p| {
                    let n = p.items.len();
                    if !p.skipped.is_empty() {
                        eprintln!(
                            "[klaw-kb] 경고: {target} '{q}' 응답 {}행 중 제외 {:?}",
                            p.raw_rows, p.skipped
                        );
                    }
                    store.append_jsonl("article_rlt.jsonl", &p.items)?;
                    Ok(n)
                }),
                other => Err(format!("지원하지 않는 target: {other}")),
            };
            match res {
                Ok(n) => match store.mark_done(target, q, n) {
                    Ok(()) => {
                        done.insert(key);
                        ok_calls += 1;
                    }
                    Err(e) => {
                        // 이어받기 기록 실패로 남은 질의를 건너뛰지 않는다 (#756).
                        let redacted = client.redact(&e);
                        eprintln!(
                            "[klaw-kb] 경고: 완료 기록 실패 ({target}, {q}): {redacted}. 다음 실행에서 다시 조회합니다."
                        );
                        if let Err(e2) = store.append_failed(target, q, &redacted) {
                            eprintln!("[klaw-kb] 경고: 실패 기록도 남기지 못했습니다: {e2}");
                        }
                        fail_calls += 1;
                        *fails_by_target.entry(target.clone()).or_insert(0) += 1;
                    }
                },
                Err(e) => {
                    let redacted = client.redact(&e);
                    // 실패 기록 실패도 삼키지 않고 알린다.
                    if let Err(e2) = store.append_failed(target, q, &redacted) {
                        eprintln!("[klaw-kb] 경고: 실패 기록을 남기지 못했습니다: {e2}");
                    }
                    eprintln!("[klaw-kb] 실패 ({target}, {q}): {redacted}");
                    fail_calls += 1;
                    *fails_by_target.entry(target.clone()).or_insert(0) += 1;
                }
            }
            let done_now = ok_calls + fail_calls + skip_calls;
            if done_now.is_multiple_of(100) || done_now == total_calls {
                eprintln!("[klaw-kb fetch] 진행: {done_now}/{total_calls} (성공 {ok_calls}, 건너뜀 {skip_calls}, 실패 {fail_calls})");
            }
        }
    }
    // 게이트가 읽지 않는 타깃의 실패도 수집 실패로 세는 정책을 숨기지 않는다 (#756).
    for target in ["dlytrm", "lstrmRltJo", "joRltLstrm"] {
        if let Some(n) = fails_by_target.get(target) {
            eprintln!(
                "[klaw-kb] 참고: 게이트가 읽지 않는 타깃 {target} 의 실패 {n}건도 수집 실패로 셉니다."
            );
        }
    }
    // 전건 실패해도 manifest 를 갱신해 옛 counts 가 남지 않게 한다.
    // 갱신 실패를 경고만 찍고 종료 코드 0 으로 끝내면 게이트가 낡은 manifest 를 읽는다(#904).
    let manifest_result = store.write_manifest();
    if let Err(e) = &manifest_result {
        eprintln!("[klaw-kb] 경고: manifest 갱신 실패: {e}");
    }
    println!(
        "[klaw-kb fetch] 완료: 질의 {}개, 타깃 {:?}, 성공 {ok_calls}, 건너뜀 {skip_calls}, 실패 {fail_calls}",
        queries.len(),
        targets
    );
    if fail_calls > 0 {
        return Err(format!(
            "수집 중 실패 {fail_calls}건 발생 (성공 {ok_calls}, 건너뜀 {skip_calls})"
        ));
    }
    if let Err(e) = manifest_result {
        return Err(format!("manifest 갱신 실패: {e}"));
    }
    Ok(())
}

fn normalize_path_for_compare(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(p)
    };
    let mut cleaned = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    if let Ok(c) = fs::canonicalize(&cleaned) {
        return c;
    }
    let mut cur = cleaned.as_path();
    let mut tail = Vec::new();
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            let mut out = canon_parent;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return out;
        }
        cur = parent;
    }
    cleaned
}

fn check_accept_path_safe(
    accept_path: &Path,
    cache_dir: &Path,
    build_dir: &Path,
    work_dir: &Path,
    verdict_path: &Path,
) -> Result<(), String> {
    if accept_path.as_os_str().is_empty() || accept_path.to_string_lossy().trim().is_empty() {
        return Err("--accept 경로가 비어 있습니다".to_string());
    }
    if accept_path.is_dir() {
        return Err(format!(
            "--accept 경로가 디렉터리입니다: {}",
            accept_path.display()
        ));
    }
    let acc = normalize_path_for_compare(accept_path);
    let cache_norm = normalize_path_for_compare(cache_dir);
    let build_norm = normalize_path_for_compare(build_dir);
    let work_norm = normalize_path_for_compare(work_dir);
    let verdict_norm = normalize_path_for_compare(verdict_path);
    if acc == verdict_norm || acc == work_norm {
        return Err(format!(
            "--accept 경로가 판정 작업 경로와 충돌합니다: {}",
            accept_path.display()
        ));
    }
    if acc.starts_with(&cache_norm) {
        return Err(format!(
            "--accept 경로가 캐시 디렉터리 내부를 가리킵니다: {}",
            accept_path.display()
        ));
    }
    if acc.starts_with(&build_norm) {
        return Err(format!(
            "--accept 경로가 빌드 입력 디렉터리 내부를 가리킵니다: {}",
            accept_path.display()
        ));
    }
    Ok(())
}

fn cmd_gate(opts: &BTreeMap<String, String>) -> Result<(), String> {
    let cache_dir = opts
        .get("cache")
        .ok_or_else(|| "--cache <DIR>가 필요합니다.".to_string())?;
    let build_dir = opts
        .get("build")
        .ok_or_else(|| "--build <OUT>이 필요합니다.".to_string())?;
    let work_dir = opts
        .get("work")
        .ok_or_else(|| "--work <DIR>가 필요합니다.".to_string())?;
    let min_gain = parse_u64_opt(opts, "min-gain", DEFAULT_MIN_GAIN, 1, 1_000_000)?;

    let verdict_path = PathBuf::from(work_dir).join("verdict.jsonl");
    if let Some(out_json) = opts.get("accept") {
        check_accept_path_safe(
            Path::new(out_json),
            Path::new(cache_dir),
            Path::new(build_dir),
            Path::new(work_dir),
            &verdict_path,
        )?;
    }

    let store = KbStore::open_existing(Path::new(cache_dir))?;
    let (legal_terms, relations) = store.verify_and_read_for_gate()?;
    if legal_terms.is_empty() && relations.is_empty() {
        return Err(format!(
            "캐시에 유효한 용어·연계 데이터가 없습니다: {cache_dir}"
        ));
    }
    let failures = load_or_extract_failures(Path::new(build_dir), &store.path("failures.jsonl"))?;
    if failures.is_empty() {
        return Err(format!("추출된 실패 문장이 0건입니다: {build_dir}"));
    }

    let (table, verdicts) = run_gate(&legal_terms, &relations, &failures, min_gain);
    let (unique_kinds, unique_gain) = compute_unique_rescued(&table, &failures);

    let mut verdict_buf = String::new();
    let mut reject_reasons: BTreeMap<String, u64> = BTreeMap::new();
    let mut rule_gain_sum = 0u64;
    let mut accepted = 0u64;
    for v in &verdicts {
        let line = serde_json::to_string(v).map_err(|e| format!("verdict 직렬화 실패: {e}"))?;
        verdict_buf.push_str(&line);
        verdict_buf.push('\n');
        if v.ok {
            accepted += 1;
            rule_gain_sum = rule_gain_sum.saturating_add(v.gain);
        } else if let Some(why) = &v.why {
            *reject_reasons.entry(why.clone()).or_insert(0) += 1;
        }
    }

    if let Some(out_json) = opts.get("accept") {
        if table.nouns.is_empty() && table.substitutions.is_empty() {
            return Err(format!(
                "채택 규칙이 0건이라 규칙 표와 판정 기록을 갱신하지 않았습니다(기존 표 유지): {out_json}"
            ));
        }
        let data = serde_json::to_string_pretty(&table)
            .map_err(|e| format!("규칙 표 직렬화 실패: {e}"))?;
        let payload = format!("{data}\n");
        verify_emitted_table(&table, &payload)?;
        // 두 산출물(verdict.jsonl, --accept)은 서로 다른 디렉터리에 놓일 수 있어 단일 rename 으로 묶을 수 없다.
        // 메모리에서 직렬화·소비자 왕복 검증(verify_emitted_table)을 먼저 끝낸 뒤 판정 기록을 먼저 교체하고,
        // 규칙 표 교체에 실패하면 직전 판정 기록을 복원(없었으면 제거)해 불일치 조합이 남는 창을 최소화한다 (INV-07).
        let prev_verdict = fs::read(&verdict_path).ok();
        write_atomic_synced(&verdict_path, verdict_buf.as_bytes())?;
        if let Err(e) = write_atomic_synced(Path::new(out_json), payload.as_bytes()) {
            match prev_verdict {
                Some(prev) => {
                    let _ = write_atomic_synced(&verdict_path, &prev);
                }
                None => {
                    let _ = fs::remove_file(&verdict_path);
                }
            }
            return Err(e);
        }
        println!(
            "[klaw-kb gate] 실패 문장 {}종, 후보 {}건, 채택 {}건(명사 {}·치환 {}), 새로 읽힌 건수(고유 가중합) {}({}종, 규칙별 단순합 {}), 탈락 사유: {:?}",
            failures.len(),
            verdicts.len(),
            accepted,
            table.nouns.len(),
            table.substitutions.len(),
            unique_gain,
            unique_kinds,
            rule_gain_sum,
            reject_reasons
        );
        println!("[klaw-kb gate] 규칙 표 저장 완료: {out_json}");
    } else {
        write_atomic_synced(&verdict_path, verdict_buf.as_bytes())?;
        println!(
            "[klaw-kb gate] 실패 문장 {}종, 후보 {}건, 채택 {}건(명사 {}·치환 {}), 새로 읽힌 건수(고유 가중합) {}({}종, 규칙별 단순합 {}), 탈락 사유: {:?}",
            failures.len(),
            verdicts.len(),
            accepted,
            table.nouns.len(),
            table.substitutions.len(),
            unique_gain,
            unique_kinds,
            rule_gain_sum,
            reject_reasons
        );
    }
    Ok(())
}

fn cmd_inspect(opts: &BTreeMap<String, String>, flags: &BTreeSet<String>) -> Result<(), String> {
    let rules_path = opts
        .get("rules")
        .ok_or_else(|| "--rules <JSON>이 필요합니다(빈 표로 분석하지 않습니다).".to_string())?;
    let text = opts
        .get("text")
        .ok_or_else(|| "--text <문장>이 필요합니다.".to_string())?;
    if text.trim().is_empty() {
        return Err("--text 가 비어 있습니다.".to_string());
    }
    let raw = fs::read_to_string(rules_path).map_err(|e| format!("규칙 표 읽기 실패: {e}"))?;
    let table = TermTable::from_json(&raw)?;
    let is_item = flags.contains("item");
    let mut s = String::new();
    if is_item {
        let (ok, v) = analyze_item_with_table(text, &table);
        v.dumps(&mut s);
        println!("{{\"ok\": {ok}, \"res\": {s}}}");
    } else {
        let vs = analyze_text_with_table(text, false, &table);
        let parts: Vec<String> = vs
            .into_iter()
            .map(|v| {
                let mut buf = String::new();
                v.dumps(&mut buf);
                buf
            })
            .collect();
        println!("[{}]", parts.join(","));
    }
    Ok(())
}

fn cmd_import_snap(opts: &BTreeMap<String, String>) -> Result<(), String> {
    let snap_dir = opts
        .get("snap")
        .ok_or_else(|| "--snap <SNAP_DIR>가 필요합니다.".to_string())?;
    let cache_dir = opts
        .get("cache")
        .ok_or_else(|| "--cache <DIR>가 필요합니다.".to_string())?;
    let jobs: usize = opts
        .get("jobs")
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get().clamp(1, 8))
                .unwrap_or(4)
        });
    let limit: usize = opts.get("limit").and_then(|s| s.parse().ok()).unwrap_or(0);
    let rep = import_snapshot_to_cache(Path::new(snap_dir), Path::new(cache_dir), jobs, limit)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&rep).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// argv 를 UTF-8 로 읽는다. 비UTF-8 인자는 패닉(101)이 아니라 사용법 오류(2)다 (#904).
fn args_utf8() -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.into_string() {
            Ok(s) => out.push(s),
            Err(os) => return Err(format!("인자가 UTF-8 이 아닙니다: {}", os.to_string_lossy())),
        }
    }
    Ok(out)
}

fn main() -> ExitCode {
    let args = match args_utf8() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("[klaw-kb] 오류: {e}");
            return ExitCode::from(2);
        }
    };
    let Some(cmd) = args.first().map(String::as_str) else {
        usage();
        return ExitCode::from(2);
    };
    if matches!(cmd, "-h" | "--help") {
        usage();
        return ExitCode::SUCCESS;
    }
    if !is_known_command(cmd) {
        eprintln!("[klaw-kb] 오류: 알 수 없는 명령: {cmd}");
        usage();
        return ExitCode::from(2);
    }
    let (opts, flags) = match parse_args(cmd, &args[1..]) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[klaw-kb] 오류: {e}");
            return ExitCode::from(2);
        }
    };
    if flags.contains("help") {
        usage();
        return ExitCode::SUCCESS;
    }
    let res = match cmd {
        "fetch" => cmd_fetch(&opts, &flags),
        "import-snap" => cmd_import_snap(&opts),
        "gate" => cmd_gate(&opts),
        "inspect" => cmd_inspect(&opts, &flags),
        other => Err(format!("알 수 없는 명령: {other}")),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[klaw-kb] 오류: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> (PathBuf, KbStore) {
        let dir = std::env::temp_dir().join(format!(
            "klaw-kb-main-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let store = KbStore::open(&dir).expect("임시 저장소 열기");
        (dir, store)
    }

    /// 전부 제외된 페이지가 두 번 와도 반복 페이지로 오판하지 않는다 (#770 리뷰 차단).
    #[test]
    fn collect_pages_accepts_two_all_skipped_pages() {
        let (dir, store) = temp_store("all-skipped");
        let mut calls = 0u32;
        let written = collect_pages(&store, "out.jsonl", "lstrmAI", "질의", |_page| {
            calls += 1;
            let mut skipped = BTreeMap::new();
            skipped.insert("이름 없음".to_string(), u64::from(PAGE_DISPLAY));
            Ok(PageOutcome::<String> {
                items: Vec::new(),
                total: 100,
                raw_rows: u64::from(PAGE_DISPLAY),
                skipped,
            })
        })
        .expect("전부 제외된 두 페이지는 정상 종료해야 한다");
        assert_eq!(written, 0);
        assert_eq!(calls, 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn issue_903_resolve_oc_trims_and_skips_blank_sources() {
        // 빈 KLAW_OC 가 LAW_OC 를 가리지 않는다.
        assert_eq!(
            resolve_oc_value(None, Some(""), Some(" law123 ")),
            Some("law123".to_string())
        );
        assert_eq!(
            resolve_oc_value(None, Some("   "), Some("law123")),
            Some("law123".to_string())
        );
        // 앞뒤 공백을 다듬는다.
        assert_eq!(
            resolve_oc_value(Some("  k  "), None, None),
            Some("k".to_string())
        );
        // 빈 --oc 는 다음 출처로 넘어간다(klaw-fetch 와 같음).
        assert_eq!(
            resolve_oc_value(Some(" "), Some("klaw"), Some("law")),
            Some("klaw".to_string())
        );
        assert_eq!(resolve_oc_value(None, None, None), None);
        assert_eq!(resolve_oc_value(None, Some(""), Some("  ")), None);
    }

    /// 항목이 있는 같은 페이지 반복은 여전히 오류다.
    #[test]
    fn collect_pages_rejects_repeated_nonempty_page() {
        let (dir, store) = temp_store("repeated");
        let err = collect_pages(&store, "out.jsonl", "lstrmAI", "질의", |_page| {
            Ok(PageOutcome::<String> {
                items: vec!["같은 항목".to_string()],
                total: 100,
                raw_rows: u64::from(PAGE_DISPLAY),
                skipped: BTreeMap::new(),
            })
        })
        .expect_err("반복 페이지는 오류여야 한다");
        assert!(err.contains("같은 페이지가 반복"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// #915: 뒷페이지 조회가 실패하면 앞페이지 행을 파일에 남기지 않아, 재실행이 같은 페이지를
    /// 다시 받아 중복·구버전 행을 쌓지 않는다.
    #[test]
    fn issue_915_collect_pages_does_not_append_partial_pages_on_failure() {
        let (dir, store) = temp_store("partial-pages");
        let file = "partial.jsonl";
        let err = collect_pages(&store, file, "lstrmAI", "질의", |page| match page {
            1 => Ok(PageOutcome::<String> {
                items: vec!["첫 페이지 A".to_string(), "첫 페이지 B".to_string()],
                total: 100,
                raw_rows: u64::from(PAGE_DISPLAY),
                skipped: BTreeMap::new(),
            }),
            _ => Err("뒷페이지 조회 실패".to_string()),
        })
        .expect_err("뒷페이지 실패는 오류여야 한다");
        assert!(err.contains("뒷페이지"), "{err}");
        let p = store.path(file);
        let body = fs::read_to_string(&p).unwrap_or_default();
        assert!(body.trim().is_empty(), "실패한 수집의 앞페이지가 파일에 남았다: {body:?}");

        // 재실행이 성공하면 이번 실행의 행만 한 번 씩 들어간다.
        // 총건수는 실제로 받는 행 수(PAGE_DISPLAY+1)와 같아야 한다 (#904 짧은 페이지 거부).
        let written = collect_pages(&store, file, "lstrmAI", "질의", |page| match page {
            1 => Ok(PageOutcome::<String> {
                items: vec!["첫 페이지 A2".to_string(), "첫 페이지 B2".to_string()],
                total: u64::from(PAGE_DISPLAY) + 1,
                raw_rows: u64::from(PAGE_DISPLAY),
                skipped: BTreeMap::new(),
            }),
            _ => Ok(PageOutcome::<String> {
                items: vec!["둘째 페이지 C".to_string()],
                total: u64::from(PAGE_DISPLAY) + 1,
                raw_rows: 1,
                skipped: BTreeMap::new(),
            }),
        })
        .expect("재실행은 성공해야 한다");
        assert_eq!(written, 3);
        let body = fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines.len(), 3, "중복 없이 3행이어야 한다: {body}");
        assert!(!body.contains("첫 페이지 A\""), "구버전 행이 남았다: {body}");
        assert!(body.contains("첫 페이지 A2") && body.contains("둘째 페이지 C"), "{body}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// #904: 응답 총건수(250)보다 적은 짧은 페이지(50+20행)가 오면 성공으로 끝내지 않는다.
    /// 예전에는 짧은 페이지라는 이유로 break 해 완료 기록이 남고 나머지를 영영 다시 받지 못했다.
    #[test]
    fn collect_pages_rejects_short_page_before_total_904() {
        let (dir, store) = temp_store("short-total");
        let mut calls = 0u32;
        let err = collect_pages(&store, "out.jsonl", "lstrmAI", "질의", |page| {
            calls += 1;
            let rows = if page == 1 { PAGE_DISPLAY as usize } else { 20 };
            Ok(PageOutcome::<String> {
                items: (0..rows).map(|i| format!("항목 {page}-{i}")).collect(),
                total: 250,
                raw_rows: rows as u64,
                skipped: BTreeMap::new(),
            })
        })
        .expect_err("총건수에 못 미치는 짧은 페이지는 오류여야 한다");
        assert!(err.contains("총건수(250)"), "{err}");
        assert!(err.contains("70"), "받은 행 수를 밝힌다: {err}");
        assert_eq!(calls, 2);
        let _ = fs::remove_dir_all(&dir);
    }

    /// #904: 2페이지가 total 을 누락(0)해도 1페이지 총건수(250)로 짧은 페이지를 거부한다.
    #[test]
    fn collect_pages_rejects_missing_total_on_later_page_904() {
        let (dir, store) = temp_store("missing-total");
        let err = collect_pages(&store, "out.jsonl", "lstrmAI", "질의", |page| {
            let rows = if page == 1 { PAGE_DISPLAY as usize } else { 20 };
            Ok(PageOutcome::<String> {
                items: (0..rows).map(|i| format!("항목 {page}-{i}")).collect(),
                total: if page == 1 { 250 } else { 0 },
                raw_rows: rows as u64,
                skipped: BTreeMap::new(),
            })
        })
        .expect_err("후속 페이지 total 누락이 총건수 검사를 우회하면 안 된다");
        assert!(err.contains("총건수(250)"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
