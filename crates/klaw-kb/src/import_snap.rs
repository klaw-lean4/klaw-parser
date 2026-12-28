//! 오프라인 전체 스냅샷(`snap/<YYYY-MM-DD>`)에서 법령정보 지식베이스(KB) 캐시를 고속 구축한다 (#368, #388).
//!
//! - 네트워크 요청 0건: 로컬에 캐시된 `lstrmAI/list`, `lstrm/body`, `dlytrm/list`,
//!   `lstrmRlt/body`, `dlytrmRlt/body`, `lstrmRltJo/body` XML만 읽는다.
//! - 수집기가 실시간 기록 중인 임시 파일(`.part`, `.tmp`)과 아직 생성되지 않은 디렉터리는 안전하게 건너뛴다.
//! - XML 내부 링크에 포함된 `OC=...` 인증키는 `redact_oc_param`으로 100% `<REDACTED>` 마스킹한다.

use crate::client::{
    parse_article_relations, parse_dlytrm, parse_lstrm_ai, parse_lstrm_dict_body_checked,
    parse_term_relations,
};
use crate::model::{ArticleRelation, DailyTerm, LegalTerm, TermRelation};
use crate::store::{write_atomic_synced, KbStore};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapImportReport {
    pub lstrm_ai_pages: usize,
    pub lstrm_body_files: usize,
    pub dlytrm_pages: usize,
    pub lstrm_rlt_files: usize,
    pub dlytrm_rlt_files: usize,
    pub lstrm_rlt_jo_files: usize,
    pub legal_terms: usize,
    pub daily_terms: usize,
    pub lstrm_relations: usize,
    pub dlytrm_relations: usize,
    pub article_relations: usize,
}

fn collect_settled_xmls(dir: &Path, limit: usize) -> Result<Vec<PathBuf>, String> {
    match fs::metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match fs::symlink_metadata(dir) {
            Err(le) if le.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Ok(_) => {
                return Err(format!(
                    "깨진 스냅샷 디렉터리 심볼릭 링크 ({}): {e}",
                    dir.display()
                ))
            }
            Err(le) => {
                return Err(format!(
                    "스냅샷 디렉터리를 확인할 수 없습니다 ({}): {le}",
                    dir.display()
                ))
            }
        },
        Err(e) => {
            return Err(format!(
                "스냅샷 디렉터리를 확인할 수 없습니다 ({}): {e}",
                dir.display()
            ))
        }
        Ok(meta) if !meta.is_dir() => {
            return Err(format!(
                "스냅샷 타깃 경로가 디렉터리가 아닙니다: {}",
                dir.display()
            ))
        }
        Ok(_) => {}
    }
    let rd = fs::read_dir(dir).map_err(|e| {
        format!(
            "스냅샷 디렉터리를 읽지 못했습니다 ({}): {e}",
            dir.display()
        )
    })?;
    let mut raw_entries: Vec<(PathBuf, fs::Metadata)> = Vec::new();
    for entry in rd {
        let e = entry.map_err(|er| {
            format!(
                "스냅샷 디렉터리 항목을 읽지 못했습니다 ({}): {er}",
                dir.display()
            )
        })?;
        let fname = e.file_name();
        let bytes = fname.as_encoded_bytes();
        if bytes.starts_with(b".")
            || bytes.ends_with(b".part")
            || bytes.ends_with(b".tmp")
            || !bytes.ends_with(b".xml")
        {
            continue;
        }
        let path = e.path();
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(er) if er.kind() == std::io::ErrorKind::NotFound => {
                match fs::symlink_metadata(&path) {
                    Err(le) if le.kind() == std::io::ErrorKind::NotFound => continue,
                    Ok(_) => {
                        return Err(format!(
                            "깨진 스냅샷 심볼릭 링크 ({}): {er}",
                            path.display()
                        ))
                    }
                    Err(le) => {
                        return Err(format!(
                            "스냅샷 파일 메타데이터를 확인할 수 없습니다 ({}): {le}",
                            path.display()
                        ))
                    }
                }
            }
            Err(er) => {
                return Err(format!(
                    "스냅샷 파일 메타데이터를 확인할 수 없습니다 ({}): {er}",
                    path.display()
                ))
            }
        };
        if !meta.is_file() {
            // 하위 디렉터리 및 디렉터리 심볼릭 링크에는 재귀 진입하지 않는다.
            continue;
        }
        raw_entries.push((path, meta));
    }
    // 파일명 사전순으로 먼저 정렬해 동일 타깃을 가리키는 실파일+심볼릭 링크가 공존할 때도
    // 결정적으로 첫 경로만 선택(canonical target dedup)하고 limit 부분집합도 일관되게 유지한다.
    raw_entries.sort_by(|a, b| a.0.cmp(&b.0));
    #[cfg(unix)]
    let mut seen_targets: BTreeSet<(u64, u64)> = BTreeSet::new();
    #[cfg(not(unix))]
    let mut seen_targets: BTreeSet<PathBuf> = BTreeSet::new();
    let mut entries: Vec<(u64, PathBuf)> = Vec::with_capacity(raw_entries.len());
    for (path, meta) in raw_entries {
        #[cfg(unix)]
        let ino = {
            use std::os::unix::fs::MetadataExt;
            if !seen_targets.insert((meta.dev(), meta.ino())) {
                continue;
            }
            meta.ino()
        };
        #[cfg(not(unix))]
        let ino = {
            let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen_targets.insert(canon) {
                continue;
            }
            let _ = meta;
            0u64
        };
        entries.push((ino, path));
    }
    if limit > 0 && entries.len() > limit {
        entries.truncate(limit);
    }
    // HDD 랜덤 seek 병목 방지를 위해 타깃 inode(물리 블록 배치) 순으로 디스크를 읽는다 (출력은 BTreeSet 으로 100% 정렬 결정적).
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(entries.into_iter().map(|(_, p)| p).collect())
}

fn decode_xml_lossless(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::EUC_KR.decode(raw);
            cow.into_owned()
        }
    }
}

type WorkerOutcome<T> = (BTreeSet<T>, Option<(PathBuf, String)>);

fn record_earliest_err(slot: &mut Option<(PathBuf, String)>, path: &Path, err: String) {
    let replace = match slot {
        None => true,
        Some((best_p, _)) => path < best_p.as_path(),
    };
    if replace {
        *slot = Some((path.to_path_buf(), err));
    }
}

fn par_parse_files<T, F>(files: &[PathBuf], jobs: usize, parse_fn: F) -> Result<BTreeSet<T>, String>
where
    T: Ord + Send,
    F: Fn(&str) -> Result<Vec<T>, String> + Sync,
{
    if files.is_empty() {
        return Ok(BTreeSet::new());
    }
    let workers = jobs.max(1).min(files.len());
    let cursor = AtomicUsize::new(0);
    let partials: Vec<WorkerOutcome<T>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        let cursor_ref = &cursor;
        let parse_ref = &parse_fn;
        for _ in 0..workers {
            handles.push(s.spawn(move || {
                let mut local = BTreeSet::new();
                let mut first_err: Option<(PathBuf, String)> = None;
                loop {
                    let start = cursor_ref.fetch_add(64, Ordering::Relaxed);
                    if start >= files.len() {
                        break;
                    }
                    let end = (start + 64).min(files.len());
                    // 이 파일이 처리 순서(collect_settled_xmls 의 inode 순)와 무관하게 오류 선택이
                    // 사전순 최소 경로로 수렴하도록 모든 오류를 record_earliest_err 로 접는다.
                    // ("이미 최소 오류를 찾았으니 p >= best 는 건너뛴다"는 단축은 처리 순서가
                    //  사전순일 때에만 comparator 를 우회해 순서 의존을 가렸으므로 사용하지 않는다.)
                    for p in &files[start..end] {
                        let raw = match fs::read(p) {
                            Ok(raw) => raw,
                            Err(e) => {
                                record_earliest_err(
                                    &mut first_err,
                                    p,
                                    format!("스냅샷 XML 읽기 실패 ({}): {e}", p.display()),
                                );
                                continue;
                            }
                        };
                        let xml = decode_xml_lossless(&raw);
                        match parse_ref(&xml) {
                            Ok(items) => {
                                for item in items {
                                    local.insert(item);
                                }
                            }
                            Err(e) => {
                                record_earliest_err(
                                    &mut first_err,
                                    p,
                                    format!("스냅샷 XML 파싱 실패 ({}): {e}", p.display()),
                                );
                            }
                        }
                    }
                }
                (local, first_err)
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut best_err: Option<(PathBuf, String)> = None;
    let mut merged = BTreeSet::new();
    for (part, err) in partials {
        if let Some((p, msg)) = err {
            record_earliest_err(&mut best_err, &p, msg);
        }
        if best_err.is_none() {
            merged.extend(part);
        }
    }
    if let Some((_, msg)) = best_err {
        return Err(msg);
    }
    Ok(merged)
}

fn write_sorted_jsonl_atomic<T: Serialize>(dst: &Path, items: &BTreeSet<T>) -> Result<(), String> {
    let mut buf = Vec::with_capacity(items.len().saturating_mul(128));
    for item in items {
        serde_json::to_writer(&mut buf, item).map_err(|e| e.to_string())?;
        buf.push(b'\n');
    }
    write_atomic_synced(dst, &buf)
}

/// 스냅샷 루트(`snap/YYYY-MM-DD`)에서 가용한 모든 KB 타깃을 병렬 파싱해 `KbStore` 포맷으로 원자 저장한다.
pub fn import_snapshot_to_cache(
    snap_dir: &Path,
    cache_dir: &Path,
    jobs: usize,
    limit: usize,
) -> Result<SnapImportReport, String> {
    let store = KbStore::open(cache_dir)?;
    let _lock = store.lock()?;

    let lstrm_ai_files = collect_settled_xmls(&snap_dir.join("lstrmAI/list"), limit)?;
    let lstrm_body_files = collect_settled_xmls(&snap_dir.join("lstrm/body"), limit)?;
    let dlytrm_files = collect_settled_xmls(&snap_dir.join("dlytrm/list"), limit)?;
    let lstrm_rlt_files = collect_settled_xmls(&snap_dir.join("lstrmRlt/body"), limit)?;
    let dlytrm_rlt_files = collect_settled_xmls(&snap_dir.join("dlytrmRlt/body"), limit)?;
    let lstrm_rlt_jo_files = collect_settled_xmls(&snap_dir.join("lstrmRltJo/body"), limit)?;

    let mut legal_terms: BTreeSet<LegalTerm> = par_parse_files(&lstrm_ai_files, jobs, |xml| {
        parse_lstrm_ai(xml).map(|o| o.items)
    })?;
    let dict_terms: BTreeSet<LegalTerm> = par_parse_files(&lstrm_body_files, jobs, |xml| {
        parse_lstrm_dict_body_checked(xml).map(|opt| opt.into_iter().collect())
    })?;
    // lstrmAI 에 이미 동일 용어명이 있으면 유지하고, 없는 사전 용어만 보충한다.
    let existing_names: BTreeSet<String> = legal_terms.iter().map(|t| t.name.clone()).collect();
    for dt in dict_terms {
        if !existing_names.contains(&dt.name) {
            legal_terms.insert(dt);
        }
    }

    let daily_terms: BTreeSet<DailyTerm> = par_parse_files(&dlytrm_files, jobs, |xml| {
        parse_dlytrm(xml).map(|o| o.items)
    })?;

    let lstrm_relations: BTreeSet<TermRelation> =
        par_parse_files(&lstrm_rlt_files, jobs, |xml| {
            parse_term_relations(xml, "lstrmRlt", "").map(|o| o.items)
        })?;

    let dlytrm_relations: BTreeSet<TermRelation> =
        par_parse_files(&dlytrm_rlt_files, jobs, |xml| {
            parse_term_relations(xml, "dlytrmRlt", "").map(|o| o.items)
        })?;

    let article_relations: BTreeSet<ArticleRelation> =
        par_parse_files(&lstrm_rlt_jo_files, jobs, |xml| {
            let mut rels = parse_article_relations(xml, "lstrmRltJo", "")?.items;
            for ar in &mut rels {
                if ar.content.chars().count() > 240 {
                    ar.content = ar.content.chars().take(240).collect();
                }
            }
            Ok(rels)
        })?;

    write_sorted_jsonl_atomic(&store.path("lstrm_ai.jsonl"), &legal_terms)?;
    write_sorted_jsonl_atomic(&store.path("dlytrm.jsonl"), &daily_terms)?;
    write_sorted_jsonl_atomic(&store.path("lstrm_rlt.jsonl"), &lstrm_relations)?;
    write_sorted_jsonl_atomic(&store.path("dlytrm_rlt.jsonl"), &dlytrm_relations)?;
    write_sorted_jsonl_atomic(&store.path("article_rlt.jsonl"), &article_relations)?;
    for stale in ["queries_done.jsonl", "failed.jsonl"] {
        let p = store.path(stale);
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "잔류 수집 기록을 지우지 못했습니다 ({}): {e}",
                    p.display()
                ));
            }
        }
    }
    store.write_manifest()?;

    Ok(SnapImportReport {
        lstrm_ai_pages: lstrm_ai_files.len(),
        lstrm_body_files: lstrm_body_files.len(),
        dlytrm_pages: dlytrm_files.len(),
        lstrm_rlt_files: lstrm_rlt_files.len(),
        dlytrm_rlt_files: dlytrm_rlt_files.len(),
        lstrm_rlt_jo_files: lstrm_rlt_jo_files.len(),
        legal_terms: legal_terms.len(),
        daily_terms: daily_terms.len(),
        lstrm_relations: lstrm_relations.len(),
        dlytrm_relations: dlytrm_relations.len(),
        article_relations: article_relations.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn offline_import_snap_parses_cdata_nested_relations_and_redacts_oc() {
        let base = std::env::temp_dir().join(format!("klaw_kb_snap93_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let snap = base.join("snap");
        let cache = base.join("cache");
        for sub in [
            "lstrmAI/list",
            "lstrm/body",
            "dlytrm/list",
            "lstrmRlt/body",
            "lstrmRltJo/body",
        ] {
            fs::create_dir_all(snap.join(sub)).unwrap();
        }
        fs::write(
            snap.join("lstrmAI/list/page_00001.xml"),
            r#"<?xml version="1.0" encoding="UTF-8"?><lstrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="1"><법령용어명>침습적시술</법령용어명><동음이의어존재여부>N</동음이의어존재여부><용어간관계링크><![CDATA[/DRF/lawService.do?OC=MY_SECRET_OC&target=lstrmRlt&type=XML&MST=1476375]]></용어간관계링크></법령용어></lstrmAISearch>"#,
        ).unwrap();
        fs::write(
            snap.join("lstrm/body/100.xml"),
            r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmService><법령용어일련번호>100</법령용어일련번호><법령용어명_한글><![CDATA[보충사전용어]]></법령용어명_한글><법령용어코드명>법령용어사전</법령용어코드명></LsTrmService>"#,
        ).unwrap();
        fs::write(
            snap.join("dlytrm/list/page_00001.xml"),
            r#"<?xml version="1.0" encoding="UTF-8"?><dlytrmSearch><일상용어 id="1"><일상용어명><![CDATA[제대혈정보관리센터]]></일상용어명><용어간관계링크><![CDATA[/DRF/lawService.do?OC=MY_SECRET_OC&target=dlytrmRlt&MST=158927]]></용어간관계링크></일상용어></dlytrmSearch>"#,
        ).unwrap();
        fs::write(
            snap.join("lstrmRlt/body/1476375.xml"),
            r#"<?xml version="1.0" encoding="UTF-8"?><lstrmRltService><법령용어 id="1"><법령용어명>침습적시술</법령용어명><연계용어 id="1"><일상용어명><![CDATA[약물투여]]></일상용어명><용어관계코드>140301</용어관계코드><용어관계>동의어</용어관계><용어간관계링크><![CDATA[/DRF/lawService.do?OC=MY_SECRET_OC&MST=999]]></용어간관계링크></연계용어></법령용어></lstrmRltService>"#,
        ).unwrap();
        fs::write(
            snap.join("lstrmRltJo/body/1324227.xml"),
            r#"<?xml version="1.0" encoding="UTF-8"?><lstrmRltJoService><법령용어 id="1"><법령용어명>출자타당성</법령용어명><연계법령 id="1"><법령명><![CDATA[지방공기업법 시행령]]></법령명><조번호>0047</조번호><조가지번호>02</조가지번호><조문내용><![CDATA[제47조의2 본문]]></조문내용></연계법령></법령용어></lstrmRltJoService>"#,
        ).unwrap();
        // 기록 중인 .part 파일은 무시되어야 함
        fs::write(snap.join("lstrmRltJo/body/999999.xml.part"), b"<broken").unwrap();

        let rep = import_snapshot_to_cache(&snap, &cache, 2, 0).unwrap();
        assert_eq!(rep.legal_terms, 2);
        assert_eq!(rep.daily_terms, 1);
        assert_eq!(rep.lstrm_relations, 1);
        assert_eq!(rep.article_relations, 1);

        let st = KbStore::open(&cache).unwrap();
        let rels = st.read_lstrm_rlt().unwrap();
        assert_eq!(rels[0].legal_term, "침습적시술");
        assert_eq!(rels[0].daily_term, "약물투여");
        let arels = st.read_article_rlt().unwrap();
        assert_eq!(arels[0].term, "출자타당성");
        assert_eq!(arels[0].law_name, "지방공기업법 시행령");
        assert_eq!(arels[0].article_no, "0047-02");

        for fname in ["lstrm_ai.jsonl", "dlytrm.jsonl", "lstrm_rlt.jsonl", "article_rlt.jsonl"] {
            let txt = fs::read_to_string(cache.join(fname)).unwrap();
            assert!(!txt.contains("MY_SECRET_OC"), "OC leaked in {fname}");
        }
        let _ = fs::remove_dir_all(&base);
    }
}
