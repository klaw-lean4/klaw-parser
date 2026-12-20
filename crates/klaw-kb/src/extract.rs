//! 빌드 산출물(`OUT/sem/*.jsonl`)에서 파싱 실패 문장 및 우선 조회 어휘를 스트리밍 추출한다 (#368).
//!
//! 3만 개 이상의 샤드/법령 JSONL 파일을 한꺼번에 메모리에 올리지 않고 줄 단위로 스트리밍한다.
//! 읽을 수 없는 디렉터리·비 JSON 줄·모양이 어긋난 레코드는 전체 실패로 만들지 않고 사유별로
//! 세어 경고로 남긴다 (#756).
use crate::gate::validate_noun;
use crate::model::FailureRecord;
use crate::store::write_atomic_synced;
use ksem_front::grammar::compute_tags;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

type FailKey = (String, String, i64, String, String, String, String);

/// 캐시에 남길 수 있는 최대 건수. 넘는 값은 손상으로 보고 재추출한다.
const MAX_CACHE_COUNT: u64 = 1_000_000_000;
/// 빌드 디렉터리에서 훑을 최대 깊이(`OUT/<sub>/<pNN>/sem`).
const MAX_SCAN_DEPTH: usize = 4;

fn has_jsonl_ext(p: &Path) -> bool {
    p.extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| x.eq_ignore_ascii_case("jsonl"))
}

/// `OUT/sem/*.jsonl` 및 하위(깊이 4까지) `*/sem/*.jsonl`을 모은다.
///
/// - 읽을 수 없는 무관한 디렉터리·메타데이터 실패는 경고만 남기고 건너뛴다.
/// - `a/b/sem`, `a/p1/p2/sem`, 확장자 `.JSONL` 도 찾되, `sem` 디렉터리의 직속 파일만 수집한다 (#12).
/// - 심볼릭 링크로 같은 디렉터리를 가리키는 일반 경로가 먼저 방문되어도 `(정규화 경로, here_is_sem)`
///   쌍으로 방문 여부를 기록해 방문 순서에 따라 `sem` 탐지가 누락되지 않게 한다 (#12).
fn collect_sem_jsonl_files(build_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !build_dir.is_dir() {
        return Err(format!("빌드 디렉터리가 없습니다: {}", build_dir.display()));
    }
    let mut files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut visited_dirs: BTreeSet<(PathBuf, bool)> = BTreeSet::new();
    let mut saw_sem_dir = false;
    let mut stack: Vec<(PathBuf, usize)> = vec![(build_dir.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let here_is_sem = dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s == "sem");
        if here_is_sem {
            saw_sem_dir = true;
        }
        let dir_canon = fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !visited_dirs.insert((dir_canon, here_is_sem)) {
            continue;
        }
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if depth == 0 => {
                return Err(format!("빌드 디렉터리 읽기 실패 ({}): {e}", dir.display()))
            }
            Err(e) => {
                eprintln!(
                    "[klaw-kb] 경고: 디렉터리 읽기 실패로 건너뜀 ({}): {e}",
                    dir.display()
                );
                continue;
            }
        };
        let mut entries = Vec::new();
        for ent in rd {
            match ent {
                Ok(ent) => entries.push(ent),
                Err(e) => {
                    eprintln!(
                        "[klaw-kb] 경고: 디렉터리 항목 읽기 실패로 건너뜀 ({}): {e}",
                        dir.display()
                    );
                }
            }
        }
        entries.sort_by_key(|e| e.file_name());
        for ent in entries {
            let p = ent.path();
            let meta = match fs::metadata(&p) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!(
                        "[klaw-kb] 경고: 항목 메타데이터 읽기 실패로 건너뜀 ({}): {e}",
                        p.display()
                    );
                    continue;
                }
            };
            if meta.is_dir() {
                if depth < MAX_SCAN_DEPTH {
                    stack.push((p, depth + 1));
                }
            } else if meta.is_file() && here_is_sem && has_jsonl_ext(&p) {
                let canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                files.insert(canon);
            }
        }
    }
    if !saw_sem_dir {
        return Err(format!(
            "sem 디렉터리가 없습니다: {}",
            build_dir.join("sem").display()
        ));
    }
    if files.is_empty() {
        return Err(format!(
            "sem JSONL 파일이 없습니다: {}",
            build_dir.display()
        ));
    }
    Ok(files.into_iter().collect())
}

fn compute_build_fingerprint(build_dir: &Path, files: &[PathBuf]) -> Result<String, String> {
    let canon = fs::canonicalize(build_dir).unwrap_or_else(|_| build_dir.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canon.to_string_lossy().as_bytes());
    hasher.update([0u8]);
    let mut buf = [0u8; 64 * 1024];
    for f in files {
        let rel = f.strip_prefix(build_dir).unwrap_or(f);
        hasher.update(rel.to_string_lossy().as_bytes());
        hasher.update([0u8]);
        let mut file = File::open(f)
            .map_err(|e| format!("sem 지문 계산 중 파일 열기 실패 ({}): {e}", f.display()))?;
        let len = file
            .metadata()
            .map_err(|e| format!("sem 지문 계산 중 메타데이터 실패 ({}): {e}", f.display()))?
            .len();
        hasher.update(len.to_le_bytes());
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| format!("sem 지문 계산 중 읽기 실패 ({}): {e}", f.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        hasher.update([0xff]);
    }
    let digest = hasher.finalize();
    let mut hex16 = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(&mut hex16, "{b:02x}");
    }
    Ok(format!("{hex16}:{}", files.len()))
}

fn is_pure_han(s: &str) -> bool {
    let mut n = 0usize;
    for c in s.chars() {
        if !('가'..='힣').contains(&c) {
            return false;
        }
        n += 1;
    }
    (2..=12).contains(&n)
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "경우"
            | "경우에"
            | "경우에는"
            | "때에는"
            | "또는"
            | "및"
            | "그리고"
            | "혹은"
            | "내지"
            | "다만"
            | "따라"
            | "따른"
            | "의한"
            | "관한"
            | "대한"
            | "위한"
            | "한다"
            | "된다"
            | "있다"
            | "없다"
            | "아니한다"
            | "아니하다"
            | "하여야"
            | "할수"
            | "있는"
            | "없는"
            | "하는"
            | "되는"
            | "다음"
            | "각호"
            | "본문"
            | "단서"
            | "삭제"
    )
}

/// 문자열·null 스칼라 값을 문자열로 옮긴다. 불리언·숫자·객체·배열은 `key` 타입 오류다 (#12).
fn scalar_text(v: &serde_json::Value, key: &str) -> Result<String, String> {
    match v {
        serde_json::Value::String(s) => Ok(s.trim().to_string()),
        serde_json::Value::Null => Ok(String::new()),
        _ => Err(format!("{key} 타입 오류")),
    }
}

/// `art` 를 정수로 해석한다. `"12"`, `12.0` 은 12이고 `null` 은 0이다.
/// `2^63` 이상의 값이나 `f64` 정확 정수 범위를 넘는 부동소수점은 포화시키지 않고 거부한다 (#12).
fn int_field(v: &serde_json::Value, key: &str) -> Result<i64, String> {
    match v {
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            if n.as_u64().is_some() {
                return Err(format!("{key} 정수 범위 초과: {n}"));
            }
            let f = n
                .as_f64()
                .ok_or_else(|| format!("{key} 숫자 값 오류: {n}"))?;
            const MAX_EXACT_F64_INT: f64 = (1i64 << 53) as f64;
            if f.is_finite() && f.fract() == 0.0 && f.abs() <= MAX_EXACT_F64_INT {
                Ok(f as i64)
            } else {
                Err(format!("{key} 정수 아님: {n}"))
            }
        }
        serde_json::Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("{key} 문자열 정수 오류: {s}")),
        serde_json::Value::Null => Ok(0),
        _ => Err(format!("{key} 타입 오류")),
    }
}

fn opt_scalar(v: &serde_json::Map<String, serde_json::Value>, key: &str) -> Result<String, String> {
    match v.get(key) {
        Some(x) => scalar_text(x, key),
        None => Ok(String::new()),
    }
}

fn sort_failures(out: &mut [FailureRecord]) {
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.text.cmp(&b.text))
            .then_with(|| a.law.cmp(&b.law))
            .then_with(|| a.art.cmp(&b.art))
            .then_with(|| a.unit.cmp(&b.unit))
            .then_with(|| a.reason.cmp(&b.reason))
            .then_with(|| a.at.cmp(&b.at))
            .then_with(|| a.tail.cmp(&b.tail))
    });
}

/// 실패 레코드 하나를 집계에 넣는다. `reason`·`at`·`tail` 이 다르면 다른 출처로 센다.
fn push_record(agg: &mut HashMap<FailKey, FailureRecord>, rec: FailureRecord) {
    let key: FailKey = (
        rec.text.clone(),
        rec.law.clone(),
        rec.art,
        rec.unit.clone(),
        rec.reason.clone(),
        rec.at.clone(),
        rec.tail.clone(),
    );
    if let Some(cur) = agg.get_mut(&key) {
        cur.count = cur.count.saturating_add(rec.count);
    } else {
        agg.insert(key, rec);
    }
}

/// `OUT/sem/*.jsonl` 및 하위 `*/sem/*.jsonl`을 병렬(최대 4스레드) 스트리밍으로 읽어
/// `(text, law, art, unit, reason, at, tail)` 기준 실패 문장 목록을 빈도 내림차순·사전순으로 반환한다 (#612, #613, #756).
pub fn extract_failures(build_dir: &Path) -> Result<Vec<FailureRecord>, String> {
    let files = collect_sem_jsonl_files(build_dir)?;
    extract_failures_from_files(&files)
}

fn extract_failures_from_files(files: &[PathBuf]) -> Result<Vec<FailureRecord>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let total = files.len();
    let workers = 4usize.min(total);
    let chunk_size = total.div_ceil(workers).max(1);
    let done = std::sync::atomic::AtomicUsize::new(0);

    type PartialExtract = Result<(HashMap<FailKey, FailureRecord>, BTreeMap<String, u64>), String>;

    let partials: Vec<PartialExtract> =
        std::thread::scope(|s| {
            let mut handles = Vec::new();
            for chunk in files.chunks(chunk_size) {
                let done_ref = &done;
                handles.push(s.spawn(
                    move || -> PartialExtract {
                        let mut agg: HashMap<FailKey, FailureRecord> = HashMap::new();
                        let mut skipped: BTreeMap<String, u64> = BTreeMap::new();
                        let skip = |why: &str, skipped: &mut BTreeMap<String, u64>| {
                            *skipped.entry(why.to_string()).or_insert(0) += 1;
                        };
                        for path in chunk {
                            let f = File::open(path).map_err(|e| {
                                format!("sem 파일 열기 실패 ({}): {e}", path.display())
                            })?;
                            let mut rd = BufReader::with_capacity(64 * 1024, f);
                            let mut raw = Vec::new();
                            let mut bad_utf8 = 0usize;
                            let mut bad_json = 0usize;
                            loop {
                                raw.clear();
                                match rd.read_until(b'\n', &mut raw) {
                                    Ok(0) => break,
                                    Ok(_) => {}
                                    Err(e) => {
                                        return Err(format!(
                                            "sem 파일 읽기 실패 ({}): {e}",
                                            path.display()
                                        ));
                                    }
                                }
                                let Ok(line) = std::str::from_utf8(&raw) else {
                                    bad_utf8 += 1;
                                    continue;
                                };
                                // `"ok"` 문자열 자체를 요구하지 않는다. `\u006fk` 처럼 같은 뜻의
                                // 다른 표기도 `false` 를 포함하므로 값으로 판정한다 (#756).
                                if !line.contains("false") {
                                    continue;
                                }
                                let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                                    bad_json += 1;
                                    continue;
                                };
                                if v.get("ok").and_then(|x| x.as_bool()) != Some(false) {
                                    skip("ok 아님", &mut skipped);
                                    continue;
                                }
                                let text = match v.get("text") {
                                    Some(serde_json::Value::String(s)) => s.trim().to_string(),
                                    Some(_) => {
                                        skip("text 문자열 아님", &mut skipped);
                                        continue;
                                    }
                                    None => {
                                        skip("text 없음", &mut skipped);
                                        continue;
                                    }
                                };
                                if text.is_empty() {
                                    skip("text 비어 있음", &mut skipped);
                                    continue;
                                }
                                let Some(obj) = v.as_object() else {
                                    skip("JSON 객체 아님", &mut skipped);
                                    continue;
                                };
                                let law = match opt_scalar(obj, "law") {
                                    Ok(s) => s,
                                    Err(why) => {
                                        skip(&why, &mut skipped);
                                        continue;
                                    }
                                };
                                let art = match v.get("art") {
                                    Some(x) => match int_field(x, "art") {
                                        Ok(n) => n,
                                        Err(why) => {
                                            skip(&why, &mut skipped);
                                            continue;
                                        }
                                    },
                                    None => 0,
                                };
                                let unit = match opt_scalar(obj, "unit") {
                                    Ok(s) => s,
                                    Err(why) => {
                                        skip(&why, &mut skipped);
                                        continue;
                                    }
                                };
                                let reason = match opt_scalar(obj, "reason") {
                                    Ok(s) => s,
                                    Err(why) => {
                                        skip(&why, &mut skipped);
                                        continue;
                                    }
                                };
                                let at = match opt_scalar(obj, "at") {
                                    Ok(s) => s,
                                    Err(why) => {
                                        skip(&why, &mut skipped);
                                        continue;
                                    }
                                };
                                let tail = match opt_scalar(obj, "tail") {
                                    Ok(s) => s,
                                    Err(why) => {
                                        skip(&why, &mut skipped);
                                        continue;
                                    }
                                };
                                let rec = FailureRecord {
                                    text,
                                    count: 1,
                                    reason,
                                    at,
                                    tail,
                                    law,
                                    art,
                                    unit,
                                };
                                push_record(&mut agg, rec);
                            }
                            if bad_utf8 > 0 || bad_json > 0 {
                                eprintln!(
                                    "[klaw-kb] 경고: {} 손상 줄 건너뜀 (UTF-8 {}건, JSON {}건)",
                                    path.display(),
                                    bad_utf8,
                                    bad_json
                                );
                            }
                            let n = done_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                            if n.is_multiple_of(5000) || n == total {
                                eprintln!("[klaw-kb] sem 스캔: {n}/{total}");
                            }
                        }
                        Ok((agg, skipped))
                    },
                ));
            }
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

    let mut agg: HashMap<FailKey, FailureRecord> = HashMap::new();
    let mut skipped_total: BTreeMap<String, u64> = BTreeMap::new();
    for part_res in partials {
        let (part, skipped) = part_res?;
        for (why, n) in skipped {
            *skipped_total.entry(why).or_insert(0) += n;
        }
        for rec in part.into_values() {
            push_record(&mut agg, rec);
        }
    }
    if !skipped_total.is_empty() {
        eprintln!("[klaw-kb] 경고: sem 실패 줄 제외 사유별 건수 {skipped_total:?}");
    }

    let mut out: Vec<FailureRecord> = agg.into_values().collect();
    sort_failures(&mut out);
    Ok(out)
}

fn format_failures_header(build_id: &str, records: usize, total_count: u64) -> String {
    format!("# build_id={build_id} records={records} total_count={total_count}")
}

fn parse_failures_header(line: &str) -> Option<(&str, usize, u64)> {
    let rest = line.strip_prefix("# ")?;
    let mut build_id: Option<&str> = None;
    let mut records: Option<usize> = None;
    let mut total_count: Option<u64> = None;
    for tok in rest.split_whitespace() {
        if let Some(v) = tok.strip_prefix("build_id=") {
            if !v.is_empty() {
                build_id = Some(v);
            }
        } else if let Some(v) = tok.strip_prefix("records=") {
            records = v.parse().ok();
        } else {
            let v = tok.strip_prefix("total_count=")?;
            total_count = v.parse().ok();
        }
    }
    Some((build_id?, records?, total_count?))
}

/// 캐시를 읽지 않고 실패 문장을 새로 추출하면서 추출 전후 빌드 지문이 변하지 않았음을 검증한다 (#12).
pub fn extract_failures_consistent(build_dir: &Path) -> Result<(String, Vec<FailureRecord>), String> {
    for _attempt in 0..2 {
        let files = collect_sem_jsonl_files(build_dir)?;
        let build_id = compute_build_fingerprint(build_dir, &files)?;
        let out = extract_failures_from_files(&files)?;
        let post_files = collect_sem_jsonl_files(build_dir)?;
        let post_id = compute_build_fingerprint(build_dir, &post_files)?;
        if post_id == build_id {
            return Ok((build_id, out));
        }
    }
    Err(format!(
        "sem 실패 문장 추출 중 입력 파일이 변경되었습니다: {}",
        build_dir.display()
    ))
}

/// 추출된 실패 문장 목록을 `build_id`·`records`·`total_count` 헤더와 함께 원자적으로 저장한다 (#12).
pub fn save_failures_cache(
    cache_file: &Path,
    build_id: &str,
    out: &[FailureRecord],
) -> Result<(), String> {
    let total_count: u64 = out.iter().fold(0u64, |acc, r| acc.saturating_add(r.count));
    let header = format_failures_header(build_id, out.len(), total_count);
    let mut data = format!("{header}\n");
    for rec in out {
        let line =
            serde_json::to_string(rec).map_err(|e| format!("failures 직렬화 실패: {e}"))?;
        data.push_str(&line);
        data.push('\n');
    }
    write_atomic_synced(cache_file, data.as_bytes())
}

/// 캐시된 `failures.jsonl`이 동일 빌드 식별자(`build_id`)·레코드 수(`records`)·총건수(`total_count`)와
/// 일치하고 모든 레코드 모양이 온전하면 재사용하고, 그렇지 않으면 재추출해 저장한다 (#541, #612, #613, #756, #12).
pub fn load_or_extract_failures(
    build_dir: &Path,
    cache_file: &Path,
) -> Result<Vec<FailureRecord>, String> {
    let files = collect_sem_jsonl_files(build_dir)?;
    let build_id = compute_build_fingerprint(build_dir, &files)?;

    if cache_file.is_file() {
        let mut raw_records = Vec::new();
        let mut bad_lines = 0usize;
        let mut header_meta: Option<(usize, u64)> = None;
        let mut first_nonempty = true;
        let f = File::open(cache_file).map_err(|e| format!("failures 캐시 열기 실패: {e}"))?;
        let mut rd = BufReader::new(f);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            match rd.read_until(b'\n', &mut raw) {
                Ok(0) => break,
                Ok(_) => {}
                Err(_) => {
                    bad_lines += 1;
                    break;
                }
            }
            let Ok(line) = std::str::from_utf8(&raw) else {
                bad_lines += 1;
                continue;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if first_nonempty {
                first_nonempty = false;
                if let Some((hid, exp_rec, exp_tot)) = parse_failures_header(trimmed) {
                    if hid == build_id {
                        header_meta = Some((exp_rec, exp_tot));
                        continue;
                    }
                }
                break;
            }
            match serde_json::from_str::<FailureRecord>(trimmed) {
                Ok(rec) => raw_records.push(rec),
                Err(_) => bad_lines += 1,
            }
        }
        if let Some((exp_records, exp_total)) = header_meta {
            if bad_lines == 0 && raw_records.len() == exp_records {
                let mut invalid = 0usize;
                let mut merged: HashMap<FailKey, FailureRecord> = HashMap::new();
                for rec in raw_records {
                    let trimmed_text = rec.text.trim();
                    if trimmed_text.is_empty()
                        || rec.text != trimmed_text
                        || rec.count == 0
                        || rec.count > MAX_CACHE_COUNT
                    {
                        invalid += 1;
                        continue;
                    }
                    push_record(&mut merged, rec);
                }
                let sum_count = merged
                    .values()
                    .try_fold(0u64, |acc, r| {
                        if r.count > MAX_CACHE_COUNT {
                            None
                        } else {
                            acc.checked_add(r.count)
                        }
                    });
                if invalid == 0
                    && merged.len() == exp_records
                    && sum_count == Some(exp_total)
                {
                    let mut out: Vec<FailureRecord> = merged.into_values().collect();
                    sort_failures(&mut out);
                    if !out.is_empty() {
                        eprintln!(
                            "[klaw-kb] failures 캐시 재사용: {}종 (총 {}건)",
                            out.len(),
                            exp_total
                        );
                        return Ok(out);
                    }
                } else {
                    eprintln!(
                        "[klaw-kb] 경고: failures 캐시 레코드·건수 검증 실패(invalid={invalid}) → 재추출"
                    );
                }
            } else {
                eprintln!(
                    "[klaw-kb] 경고: failures 캐시 절단·손상 감지(bad={bad_lines}, records={}/{exp_records}) → 재추출",
                    raw_records.len()
                );
            }
        }
    }
    let (verified_id, out) = extract_failures_consistent(build_dir)?;
    save_failures_cache(cache_file, &verified_id, &out)?;
    Ok(out)
}

/// 문장 내부 어절을 나누는 구분자. 가운뎃점·슬래시·붙임표·꺾쇠·물음표·느낌표 등도 나눈다 (#756).
const WORD_DELIMS: &[char] = &[
    ',', '.', ';', ':', '(', ')', '「', '」', '『', '』', '"', '\'', '·', 'ㆍ', '/', '-', '_', '[',
    ']', '{', '}', '<', '>', '?', '!', '~', '…', '`', '“', '”', '‘', '’', '·', '∙', '•',
];

/// 실패 레코드에서 API 조회 우선 어휘(한글 2~12자)를 가중 빈도순으로 추출한다.
///
/// 품사 태거(`compute_tags`)가 명사(`N`)로 보지 않지만 명사 후보 조건(`validate_noun`)을
/// 통과하는 어절에 ×10 가중치를 주어, 제한된 호출 수로 가장 높은 파싱 복구율을 얻는다.
/// 문법 사유가 아닌 실패도 문장 어휘를 버리지 않고 낮은 가중치로 넣는다.
pub fn extract_query_terms(failures: &[FailureRecord], max_queries: usize) -> Vec<String> {
    let mut scores: BTreeMap<String, u64> = BTreeMap::new();
    let add = |scores: &mut BTreeMap<String, u64>, w: &str, count: u64, boost: u64| {
        let e = scores.entry(w.to_string()).or_insert(0);
        *e = e.saturating_add(count.saturating_mul(boost));
    };
    for rec in failures {
        // 표기 규칙으로 고칠 수 있는 문법 실패에만 ×10 가중치를 준다.
        let grammar_reason = rec.reason.is_empty()
            || matches!(
                rec.reason.as_str(),
                "grammar" | "itemGrammar" | "unknownPredicate"
            );
        // 파서가 멈춘 `at` 토큰에 높은 가중치를 부여한다.
        let at = rec
            .at
            .trim()
            .trim_matches(|c: char| !('가'..='힣').contains(&c));
        if is_pure_han(at) && !is_stopword(at) {
            let has_noun = compute_tags(at).iter().any(|(tag, _)| *tag == "N");
            let boost = if !grammar_reason {
                3
            } else if !has_noun && validate_noun(at, false).is_none() {
                10
            } else {
                3
            };
            add(&mut scores, at, rec.count, boost);
        }
        // 문장 내부 한글 어절도 집계(비명사 오태깅 후보는 ×10 가중치).
        for raw in rec
            .text
            .split(|c: char| c.is_whitespace() || WORD_DELIMS.contains(&c))
        {
            let w = raw.trim();
            if is_pure_han(w) && !is_stopword(w) {
                let has_noun = compute_tags(w).iter().any(|(tag, _)| *tag == "N");
                let weight = if !grammar_reason {
                    1
                } else if !has_noun && validate_noun(w, false).is_none() {
                    10
                } else {
                    1
                };
                add(&mut scores, w, rec.count, weight);
            }
        }
    }
    let mut ranked: Vec<(String, u64)> = scores.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if max_queries > 0 && ranked.len() > max_queries {
        ranked.truncate(max_queries);
    }
    ranked.into_iter().map(|(w, _)| w).collect()
}
