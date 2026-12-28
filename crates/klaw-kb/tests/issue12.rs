//! 이슈 #12 재현 및 양·음성 대조 테스트:
//! failures 캐시 건수 헤더·절단 거부, 수집·manifest·완료 기록 대조, 응답 봉투·마스킹·XML 경계,
//! 게이트 허용/의무/금지 양방향 양상 검사·조합 검증·고유 복구량, CLI 및 원자적 스테이징.
use klaw_kb::client::{
    parse_dlytrm, parse_lstrm_ai, parse_term_relations, KbClient, DEFAULT_RPS,
};
use klaw_kb::extract::{extract_failures, load_or_extract_failures};
use klaw_kb::gate::{
    compute_unique_rescued, modality_ok, run_gate, validate_sub, verify_emitted_table,
};
use klaw_kb::model::{
    FailureRecord, LegalTerm, NounRule, RuleSource, RuleTable, SubRule, TermRelation, REL_SYNONYM,
};
use klaw_kb::store::KbStore;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "klaw-kb-12-{tag}-{}-{:?}",
        std::process::id(),
        thread::current().id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn kb_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_klaw-kb"))
}

fn try_run_kb_bin(
    bin: &Path,
    args: &[&str],
    suite: &str,
) -> Result<(i32, String, String), String> {
    let out = Command::new(bin).args(args).output().map_err(|e| {
        format!(
            "klaw-kb 실행 실패 (경로: {}, 오류: {e}; `cargo test -p klaw-kb --test {suite}` 로 실행하세요)",
            bin.display()
        )
    })?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn fail_kb_spawn_no_panic(msg: &str) -> ! {
    static EXIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = EXIT_LOCK.lock();
    let line = format!("assertion failed: {msg}\n");
    #[cfg(unix)]
    {
        extern "C" {
            fn write(
                fd: std::os::raw::c_int,
                buf: *const std::os::raw::c_void,
                count: usize,
            ) -> isize;
        }
        // SAFETY: fd 2(표준 에러)로 유효한 바이트 버퍼를 직접 기록해 `--nocapture` 없는 직접 실행에서도 진단을 출력한다.
        let _ = unsafe { write(2, line.as_ptr().cast(), line.len()) };
    }
    #[cfg(not(unix))]
    {
        eprint!("{line}");
    }
    std::process::exit(1);
}

fn run_kb_with_bin(bin: &Path, args: &[&str], suite: &str) -> (i32, String, String) {
    match try_run_kb_bin(bin, args, suite) {
        Ok(res) => res,
        Err(msg) => fail_kb_spawn_no_panic(&msg),
    }
}

fn run_kb(args: &[&str]) -> (i32, String, String) {
    run_kb_with_bin(kb_bin(), args, "issue12")
}

fn write_shard(path: &Path, lines: &[&str]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut body = String::new();
    for l in lines {
        body.push_str(l);
        body.push('\n');
    }
    fs::write(path, body).unwrap();
}

#[test]
fn failures_cache_header_counts_truncation_untrimmed_and_extract_types() {
    let root = tmpdir("failures-cache");
    let build = root.join("build");
    write_shard(
        &build.join("sem/s1.jsonl"),
        &[
            r#"{"ok":false,"text":"적극 또는 소극의 요건","law":"000001","art":10,"unit":"item"}"#,
            r#"{"ok":false,"text":"주식의 쪼개거나 또는 병합","law":"000001","art":12.0,"unit":"item"}"#,
            r#"{"ok":false,"text":"주식의 쪼개거나 또는 병합","law":"000001","art":"12","unit":"item"}"#,
            // 타입·범위 오류 줄은 건너뛰어야 한다: law:true, reason:123, art:2^63
            r#"{"ok":false,"text":"불리언법령","law":true,"art":1,"unit":"item"}"#,
            r#"{"ok":false,"text":"숫자사유","law":"000001","art":1,"unit":"item","reason":123}"#,
            r#"{"ok":false,"text":"오버플로조문","law":"000001","art":9223372036854775808,"unit":"item"}"#,
        ],
    );
    // sem 하위 중첩 디렉터리(`sem/nested/ignored.jsonl`)는 범위 밖이므로 읽지 않아야 한다.
    write_shard(
        &build.join("sem/nested/ignored.jsonl"),
        &[r#"{"ok":false,"text":"중첩하위무시문장","law":"000009","art":99,"unit":"item"}"#],
    );

    let cache_file = root.join("cache/failures.jsonl");
    let extracted = load_or_extract_failures(&build, &cache_file).unwrap();
    assert_eq!(extracted.len(), 2, "{extracted:?}");
    assert!(extracted.iter().all(|r| r.text != "불리언법령"
        && r.text != "숫자사유"
        && r.text != "오버플로조문"
        && r.text != "중첩하위무시문장"));

    let raw_cache = fs::read_to_string(&cache_file).unwrap();
    let lines: Vec<&str> = raw_cache.lines().collect();
    assert!(
        lines[0].contains("records=2") && lines[0].contains("total_count=3"),
        "헤더에 레코드 수와 총건수가 기록되어야 함: {}",
        lines[0]
    );

    // 음성 대조 1: 줄 경계에서 온전하게 잘려 1건만 남은 캐시는 재사용하지 않고 재추출해야 한다.
    fs::write(&cache_file, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    let after_trunc = load_or_extract_failures(&build, &cache_file).unwrap();
    assert_eq!(after_trunc.len(), 2, "줄 경계 절단 캐시가 그대로 재사용됨");

    // 음성 대조 2: 앞뒤 공백이 붙은 text 가 들어간 캐시는 재추출되어 정규화되어야 한다.
    let untrimmed = format!(
        "{}\n{}\n{}\n",
        lines[0],
        lines[1].replace("주식의 쪼개거나 또는 병합", "  주식의 쪼개거나 또는 병합  "),
        lines[2]
    );
    fs::write(&cache_file, untrimmed).unwrap();
    let after_ws = load_or_extract_failures(&build, &cache_file).unwrap();
    assert!(after_ws.iter().all(|r| r.text == r.text.trim()));

    // --refresh 초기화 대상에 failures.jsonl 이 포함되어야 한다.
    let store = KbStore::open(&root.join("cache")).unwrap();
    assert!(store.path("failures.jsonl").is_file());
    let moved = store.reset_collected().unwrap();
    assert!(moved.contains(&"failures.jsonl".to_string()), "{moved:?}");
    assert!(!store.path("failures.jsonl").exists());
    assert!(store.path("failures.jsonl.prev").is_file());

    // Unix 심볼릭 링크: 사전순으로 앞서는 일반 경로(`00_real`)가 먼저 방문되어도 `sem -> 00_real` 을 놓치지 않아야 한다.
    #[cfg(unix)]
    {
        let build_sym = root.join("build_sym");
        write_shard(
            &build_sym.join("00_real/s.jsonl"),
            &[r#"{"ok":false,"text":"심볼릭순서독립문장","law":"000001","art":1,"unit":"item"}"#],
        );
        std::os::unix::fs::symlink(build_sym.join("00_real"), build_sym.join("sem")).unwrap();
        let sym_out = extract_failures(&build_sym).unwrap();
        assert_eq!(sym_out.len(), 1);
        assert_eq!(sym_out[0].text, "심볼릭순서독립문장");
    }
    #[cfg(not(unix))]
    let _ = extract_failures;

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn store_lock_token_load_done_strict_and_manifest_gate_reconciliation() {
    let root = tmpdir("store-contract");
    let store = KbStore::open(&root.join("cache")).unwrap();

    // 1) 잠금 토큰 소유권 확인: 이전 잠금이 수동 삭제된 뒤 새 잠금이 잡히면 옛 KbLock::drop 이 새 잠금을 지우면 안 된다.
    let stale_guard = store.lock().unwrap();
    fs::remove_file(store.path(".klaw-kb.lock")).unwrap();
    let active_guard = store.lock().unwrap();
    drop(stale_guard);
    assert!(
        store.path(".klaw-kb.lock").is_file(),
        "옛 잠금 해제가 새 잠금 파일을 지우면 안 됨"
    );
    assert!(store.lock().is_err(), "새 잠금이 살아 있어야 함");
    drop(active_guard);
    assert!(!store.path(".klaw-kb.lock").exists(), "본인 잠금은 해제 시 삭제되어야 함");

    // 2) 완료 기록과 실제 적재 파일 대조
    store.mark_done("lstrmAI", "분할", 1).unwrap();
    assert!(
        store.load_done_strict().is_err(),
        "데이터 파일이 없는데 count=1 완료 기록만 있으면 오류여야 함"
    );
    let term = LegalTerm {
        term_id: "1".into(),
        name: "적극".into(),
        homonym: false,
        note: String::new(),
        term_rel_link: String::new(),
        article_rel_link: String::new(),
    };
    store.append_jsonl("lstrm_ai.jsonl", &[term]).unwrap();
    assert_eq!(store.load_done_strict().unwrap().len(), 1);

    // manifest 가 없을 때 게이트 검증은 거부해야 한다.
    assert!(store.verify_and_read_for_gate().is_err());
    store.write_manifest().unwrap();
    let (terms, rels) = store.verify_and_read_for_gate().unwrap();
    assert_eq!(terms.len(), 1);
    assert!(rels.is_empty());

    // 손상된 failed.jsonl 줄은 manifest 를 다시 써 건수가 맞아도 게이트 검증이 거부해야 한다.
    fs::write(store.path("failed.jsonl"), "{broken\n").unwrap();
    store.write_manifest().unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "손상된 failed.jsonl 줄을 침묵 통과시키면 안 됨"
    );
    fs::remove_file(store.path("failed.jsonl")).unwrap();
    store.write_manifest().unwrap();
    assert!(store.verify_and_read_for_gate().is_ok());

    // 의미상 빈 failed 레코드(공백 target/query, 빈·공백 error, 알 수 없는 target)도
    // manifest 를 다시 써 건수가 맞아도 게이트 검증이 거부해야 한다 (INV-01/02/05).
    for bad_line in [
        r#"{"target":" ","query":"q","error":"e"}"#,
        r#"{"target":"lstrmAI","query":" ","error":"e"}"#,
        r#"{"target":"lstrmAI","query":"q","error":""}"#,
        r#"{"target":"lstrmAI","query":"q","error":"   "}"#,
        r#"{"target":"nope","query":"q","error":"e"}"#,
    ] {
        fs::write(store.path("failed.jsonl"), format!("{bad_line}\n")).unwrap();
        store.write_manifest().unwrap();
        let err = store
            .verify_and_read_for_gate()
            .expect_err("의미상 빈 failed 레코드를 침묵 통과시키면 안 됨");
        assert!(err.contains("failed.jsonl"), "{bad_line}: {err}");
    }
    // 양성 대조: 알려진 target 의 온전한 failed 레코드는 manifest 재작성 뒤 통과해야 한다.
    fs::write(
        store.path("failed.jsonl"),
        "{\"target\":\"lstrmAI\",\"query\":\"q\",\"error\":\"HTTP 500\"}\n",
    )
    .unwrap();
    store.write_manifest().unwrap();
    assert!(store.verify_and_read_for_gate().is_ok());
    fs::remove_file(store.path("failed.jsonl")).unwrap();
    store.write_manifest().unwrap();
    assert!(store.verify_and_read_for_gate().is_ok());

    // manifest 작성 뒤 데이터 파일이 삭제·절단되거나 손상 줄이 끼면 게이트 검증이 거부해야 한다.
    fs::write(store.path("dlytrm_rlt.jsonl"), "{broken_json\n").unwrap();
    assert!(store.verify_and_read_for_gate().is_err());
    fs::remove_file(store.path("dlytrm_rlt.jsonl")).unwrap();
    fs::remove_file(store.path("lstrm_ai.jsonl")).unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "manifest 에 기록된 lstrm_ai.jsonl 이 사라졌는데 통과하면 안 됨"
    );

    // 완료 기록도 공백뿐인 query 는 의미상 빈 레코드라 엄격 검증이 거부해야 한다.
    fs::write(
        store.path("queries_done.jsonl"),
        "{\"target\":\"lstrmAI\",\"query\":\" \",\"count\":0}\n",
    )
    .unwrap();
    assert!(
        store.load_done_strict().is_err(),
        "공백뿐인 query 완료 기록을 침묵 통과시키면 안 됨"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn client_envelope_status_target_null_items_defaults_homonym_redact_and_xml() {
    // 1) 봉투 바깥 루트 상태 오류 및 다른 타깃 봉투 거부
    assert!(
        parse_lstrm_ai(r#"{"error":true,"LsTrmSearch":{"검색결과개수":0}}"#).is_err(),
        "루트 error:true 를 무시하면 안 됨"
    );
    assert!(
        parse_lstrm_ai(r#"{"DlytrmSearch":{"검색결과개수":0}}"#).is_err(),
        "다른 타깃(DlytrmSearch) 봉투를 lstrmAI 로 받아들이면 안 됨"
    );
    assert!(
        parse_dlytrm("<LsTrmSearch><검색결과개수>0</검색결과개수></LsTrmSearch>").is_err(),
        "다른 타깃 XML 루트를 받아들이면 안 됨"
    );
    // 2^64 부동소수점 총건수 포화 거부
    assert!(
        parse_lstrm_ai(r#"{"LsTrmSearch":{"totalCnt":18446744073709551616.0}}"#).is_err(),
        "2^64 총건수가 u64::MAX 로 포화되면 안 됨"
    );

    // 2) 첫 항목 키가 null 이고 둘째 항목 키에 실제 배열이 있는 응답 보존 + 다중 동음이의어 키 충돌 보수 판정
    let p = parse_lstrm_ai(
        r#"{"LsTrmSearch":{"검색결과개수":1,"법령용어":null,"item":[{"법령용어명":"선의","법령용어ID":"10","동음이의어 존재여부":"N","동음이의어여부":"Y"}]}}"#,
    )
    .unwrap();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].name, "선의");
    assert!(p.items[0].homonym, "둘째 동음이의어 키 'Y'가 무시되면 안 됨");

    // 3) 연계 응답 봉투의 빈 일상용어명이 query 기본값을 지우지 않고, 일부 제외 행이 있어도 원본 행 수가 맞으면 성공
    let rel_ok = parse_term_relations(
        r#"{"DlytrmRltService":{"검색결과개수":"2","일상용어명":"","연계용어":[{"연계용어 id":"1","법령용어명":"분할","용어관계코드":"140301","용어관계":"동의어"},{"연계용어 id":"2","법령용어명":"","용어관계코드":"140301"}]}}"#,
        "dlytrmRlt",
        "쪼개어",
    )
    .unwrap();
    assert_eq!(rel_ok.raw_rows, 2);
    assert_eq!(rel_ok.items.len(), 1);
    assert_eq!(rel_ok.items[0].daily_term, "쪼개어");
    assert_eq!(rel_ok.skipped.get("용어명 없음"), Some(&1));

    // 반대로 원본 행 수 자체가 총건수보다 적으면 절단 응답이므로 실패해야 한다.
    assert!(
        parse_term_relations(
            r#"{"DlytrmRltService":{"검색결과개수":"2","연계용어":[{"연계용어 id":"1","법령용어명":"분할","용어관계코드":"140301"}]}}"#,
            "dlytrmRlt",
            "쪼개어",
        )
        .is_err(),
        "원본 행 수(1) < 총건수(2) 절단 응답은 실패해야 함"
    );

    // 4) XML 빈 필드 태그 value 속성 보존 및 상충 총건수·상태 덮어쓰기 거부
    let xml_val = r#"<LsTrmSearch><검색결과개수 value="1"/><법령용어><법령용어명 value="가압류"/><법령용어ID value="77"/></법령용어></LsTrmSearch>"#;
    let xml_p = parse_lstrm_ai(xml_val).unwrap();
    assert_eq!(xml_p.total, 1);
    assert_eq!(xml_p.items.len(), 1);
    assert_eq!(xml_p.items[0].name, "가압류");
    assert_eq!(xml_p.items[0].term_id, "77");

    assert!(
        parse_lstrm_ai("<LsTrmSearch><검색결과개수>1</검색결과개수><검색결과개수>2</검색결과개수><법령용어><법령용어명>선의</법령용어명></법령용어></LsTrmSearch>").is_err(),
        "상충하는 중복 총건수 태그는 거부해야 함"
    );
    assert!(
        parse_lstrm_ai("<LsTrmSearch><resultCode>99</resultCode><resultCode>00</resultCode><검색결과개수>0</검색결과개수></LsTrmSearch>").is_err(),
        "앞선 오류 resultCode 가 뒤 값으로 덮이면 안 됨"
    );

    // 5) base_url 앞뒤 공백 정규화 및 자리별 혼합 대소문자 percent-encoding 마스킹
    let scheme = "ht".to_string() + "tp";
    let padded_base = format!("  {scheme}://127.0.0.1:1/DRF/  ");
    let client = KbClient::new(&padded_base, "key/a:b c".to_string(), DEFAULT_RPS, 5).unwrap();
    let mixed = format!("실패 url={scheme}://127.0.0.1:1/DRF?OC=key%2Fa%3ab+c&x=1");
    let redacted = client.redact(&mixed);
    assert!(
        !redacted.contains("key") && redacted.contains("OC=<REDACTED>&x=1"),
        "혼합 대소문자 percent-encoding 이 노출됨: {redacted}"
    );
}

#[test]
fn gate_modality_bidirectional_multiword_verdict_empty_id_and_consumer_contract() {
    // 1) 허용 표현 `할 수 있다`는 부정이 아니므로 PERM 통과, 치환 정적 검사에서는 양상 표현으로 차단
    assert!(modality_ok(&[(
        "사업자는 지체 없이 신고할 수 있다.".to_string(),
        "PERM".to_string()
    )]));
    assert!(modality_ok(&[(
        "하자가 없는 경우에는 허가를 신청할 수 있다.".to_string(),
        "PERM".to_string()
    )]));
    assert!(validate_sub("신고할 수", "신고", REL_SYNONYM, false, 1).is_some());

    // 양방향 양상 모순(금지/부정->OBL/PERM, 의무->PROH/PERM, 허용->PROH/OBL)은 모두 거부
    for (clause, bad_mod) in [
        ("사업자는 신고하여서는 아니 된다.", "OBL"),
        ("사업자는 신고할 수 없다.", "OBL"),
        ("사업자는 신고할 수 없다.", "PERM"),
        ("사업자는 신고하여야 한다.", "PROH"),
        ("사업자는 신고하여야 한다.", "PERM"),
        ("사업자는 신고할 수 있다.", "PROH"),
        ("사업자는 신고할 수 있다.", "OBL"),
    ] {
        assert!(
            !modality_ok(&[(clause.to_string(), bad_mod.to_string())]),
            "양상 모순이 통과함: {clause} -> {bad_mod}"
        );
    }

    // 2) 공백 포함 법령용어와 빈 term_id 법령용어도 조용히 누락되지 않고 명시적 탈락 판정을 남겨야 함
    let terms = vec![
        LegalTerm {
            term_id: "100".into(),
            name: "민원 사무".into(),
            homonym: false,
            note: String::new(),
            term_rel_link: String::new(),
            article_rel_link: String::new(),
        },
        LegalTerm {
            term_id: "   ".into(),
            name: "적극".into(),
            homonym: false,
            note: String::new(),
            term_rel_link: String::new(),
            article_rel_link: String::new(),
        },
    ];
    let fails = vec![
        FailureRecord {
            text: "민원 사무의 쪼개거나 또는 병합".into(),
            count: 3,
            reason: "itemGrammar".into(),
            at: "민원".into(),
            tail: String::new(),
            law: "000001".into(),
            art: 100,
            unit: "item".into(),
        },
        FailureRecord {
            text: "적극 또는 소극의 요건".into(),
            count: 3,
            reason: "itemGrammar".into(),
            at: "적극".into(),
            tail: String::new(),
            law: "000001".into(),
            art: 200,
            unit: "item".into(),
        },
    ];
    let (table, verdicts) = run_gate(&terms, &[], &fails, 2);
    assert!(table.nouns.is_empty(), "{table:?}");
    let v_space = verdicts
        .iter()
        .find(|v| v.rule == "N:민원 사무")
        .expect("공백 포함 법령용어 판정이 누락됨");
    assert!(!v_space.ok);
    let v_empty_id = verdicts
        .iter()
        .find(|v| v.rule == "N:적극")
        .expect("빈 term_id 판정이 누락됨");
    assert_eq!(v_empty_id.why.as_deref(), Some("용어 식별자(term_id) 없음"));

    // 3) 소비자 재해석 계약 및 고유 복구량 계산 검증
    let valid_terms = vec![LegalTerm {
        term_id: "101".into(),
        name: "적극".into(),
        homonym: false,
        note: String::new(),
        term_rel_link: String::new(),
        article_rel_link: String::new(),
    }];
    let rels = vec![
        TermRelation {
            source: "dlytrmRlt".into(),
            daily_term: "쪼개거나".into(),
            legal_term: "분할".into(),
            rel_id: "r1".into(),
            rel_cd: REL_SYNONYM.into(),
            rel_name: "동의어".into(),
            homonym: false,
            note: String::new(),
        },
        TermRelation {
            source: "dlytrmRlt".into(),
            daily_term: "주식의 쪼개거나".into(),
            legal_term: "주식 분할".into(),
            rel_id: "r2".into(),
            rel_cd: REL_SYNONYM.into(),
            rel_name: "동의어".into(),
            homonym: false,
            note: String::new(),
        },
    ];
    let overlap_fails = vec![
        FailureRecord {
            text: "적극 또는 소극의 요건".into(),
            count: 2,
            reason: "itemGrammar".into(),
            at: "적극".into(),
            tail: String::new(),
            law: "000001".into(),
            art: 1,
            unit: "item".into(),
        },
        FailureRecord {
            text: "주식의 쪼개거나 또는 병합".into(),
            count: 3,
            reason: "itemGrammar".into(),
            at: "쪼개거나".into(),
            tail: String::new(),
            law: "000001".into(),
            art: 2,
            unit: "item".into(),
        },
        FailureRecord {
            text: "채권의 쪼개거나 또는 병합".into(),
            count: 2,
            reason: "itemGrammar".into(),
            at: "쪼개거나".into(),
            tail: String::new(),
            law: "000001".into(),
            art: 3,
            unit: "item".into(),
        },
    ];
    let (adopted, adopted_verdicts) = run_gate(&valid_terms, &rels, &overlap_fails, 2);
    let json = serde_json::to_string_pretty(&adopted).unwrap();
    verify_emitted_table(&adopted, &json).expect("소비자 재해석 검증 통과");
    let rule_gain_sum: u64 = adopted_verdicts
        .iter()
        .filter(|v| v.ok)
        .map(|v| v.gain)
        .sum();
    let (kinds, uniq_gain) = compute_unique_rescued(&adopted, &overlap_fails);
    assert_eq!(kinds, 3);
    assert_eq!(uniq_gain, 7, "고유 복구량은 전체 실패 가중합(7)과 정확히 일치해야 함");
    assert!(
        rule_gain_sum > uniq_gain,
        "중복 구제 시 규칙별 단순합({rule_gain_sum})과 고유 복구량({uniq_gain})이 구분되어야 함"
    );

    // 중복 명사 또는 빈 출처가 있는 표는 verify_emitted_table 이 거부해야 한다.
    let mut bad_table = RuleTable::default();
    let dummy_rule = NounRule {
        noun: "적극".into(),
        term_id: "1".into(),
        source: "lstrmAI".into(),
        src: RuleSource {
            law: "000001".into(),
            art: 1,
            text: "적극 또는 소극".into(),
        },
    };
    bad_table.nouns.push(dummy_rule.clone());
    bad_table.nouns.push(dummy_rule);
    let bad_json = serde_json::to_string(&bad_table).unwrap();
    assert!(verify_emitted_table(&bad_table, &bad_json).is_err());

    // 명사 단독 다건 표도 최종 결합 재검증 대상이며, 간섭 치환 없이 명사 자체가 결합 표에서 깨지면
    // 해당 명사를 탈락시키고 판정 기록(GateVerdict)도 갱신해야 한다.
    let ok_fail = FailureRecord {
        text: "적극 또는 소극의 요건".to_string(),
        count: 2,
        reason: "itemGrammar".to_string(),
        at: "적극".to_string(),
        tail: String::new(),
        law: "000001".to_string(),
        art: 1,
        unit: "item".to_string(),
    };
    let broken_fail = FailureRecord {
        text: "엉터리 또는".to_string(),
        count: 2,
        reason: "danglingConj".to_string(),
        at: "또는".to_string(),
        tail: String::new(),
        law: "000002".to_string(),
        art: 2,
        unit: "item".to_string(),
    };
    let mut noun_only_table = RuleTable {
        version: 1,
        nouns: vec![
            NounRule {
                noun: "적극".to_string(),
                term_id: "1".to_string(),
                source: "lstrmAI".to_string(),
                src: RuleSource {
                    law: "000001".to_string(),
                    art: 1,
                    text: ok_fail.text.clone(),
                },
            },
            NounRule {
                noun: "엉터리".to_string(),
                term_id: "2".to_string(),
                source: "lstrmAI".to_string(),
                src: RuleSource {
                    law: "000002".to_string(),
                    art: 2,
                    text: broken_fail.text.clone(),
                },
            },
        ],
        substitutions: Vec::new(),
    };
    let mut noun_verdicts = vec![
        klaw_kb::model::GateVerdict {
            rule: "N:적극".to_string(),
            to: None,
            ok: true,
            why: None,
            gain: 2,
            examples: vec![ok_fail.text.clone()],
        },
        klaw_kb::model::GateVerdict {
            rule: "N:엉터리".to_string(),
            to: None,
            ok: true,
            why: None,
            gain: 2,
            examples: vec![broken_fail.text.clone()],
        },
    ];
    let active_refs = vec![&ok_fail, &broken_fail];
    klaw_kb::gate::reverify_combined_table(
        &mut noun_only_table,
        &mut noun_verdicts,
        &active_refs,
        &[],
        2,
    );
    assert_eq!(noun_only_table.nouns.len(), 1);
    assert_eq!(noun_only_table.nouns[0].noun, "적극");
    let dropped_v = noun_verdicts.iter().find(|v| v.rule == "N:엉터리").unwrap();
    assert!(!dropped_v.ok);
    assert_eq!(
        dropped_v.why.as_deref(),
        Some("최종 조합 표 간섭으로 재검증 탈락")
    );
    assert_eq!(dropped_v.gain, 0);
    assert!(dropped_v.examples.is_empty());

    // 규칙이 1건뿐인 표도 재검증 대상이다. 출처 문장이 읽히지 않는 단일 명사는 탈락해야 한다.
    let mut single_table = RuleTable {
        version: 1,
        nouns: vec![NounRule {
            noun: "엉터리".to_string(),
            term_id: "2".to_string(),
            source: "lstrmAI".to_string(),
            src: RuleSource {
                law: "000002".to_string(),
                art: 2,
                text: broken_fail.text.clone(),
            },
        }],
        substitutions: Vec::new(),
    };
    let mut single_verdicts = vec![klaw_kb::model::GateVerdict {
        rule: "N:엉터리".to_string(),
        to: None,
        ok: true,
        why: None,
        gain: 2,
        examples: vec![broken_fail.text.clone()],
    }];
    klaw_kb::gate::reverify_combined_table(
        &mut single_table,
        &mut single_verdicts,
        &[&broken_fail],
        &[],
        2,
    );
    assert!(single_table.nouns.is_empty(), "{single_table:?}");
    assert!(!single_verdicts[0].ok);

    // 깨진 명사 2건: 첫 탈락 뒤 남은 단일 규칙까지 재검증해 둘 다 탈락해야 한다.
    // 탈락 뒤 규칙 1건에서 멈추는 조기 break 가 되살아나면 이 케이스가 실패한다.
    let broken_fail2 = FailureRecord {
        text: "엉망 또는".to_string(),
        count: 2,
        reason: "danglingConj".to_string(),
        at: "또는".to_string(),
        tail: String::new(),
        law: "000003".to_string(),
        art: 3,
        unit: "item".to_string(),
    };
    let mut two_broken_table = RuleTable {
        version: 1,
        nouns: vec![
            NounRule {
                noun: "엉터리".to_string(),
                term_id: "2".to_string(),
                source: "lstrmAI".to_string(),
                src: RuleSource {
                    law: "000002".to_string(),
                    art: 2,
                    text: broken_fail.text.clone(),
                },
            },
            NounRule {
                noun: "엉망".to_string(),
                term_id: "3".to_string(),
                source: "lstrmAI".to_string(),
                src: RuleSource {
                    law: "000003".to_string(),
                    art: 3,
                    text: broken_fail2.text.clone(),
                },
            },
        ],
        substitutions: Vec::new(),
    };
    let mut two_broken_verdicts = vec![
        klaw_kb::model::GateVerdict {
            rule: "N:엉터리".to_string(),
            to: None,
            ok: true,
            why: None,
            gain: 2,
            examples: vec![broken_fail.text.clone()],
        },
        klaw_kb::model::GateVerdict {
            rule: "N:엉망".to_string(),
            to: None,
            ok: true,
            why: None,
            gain: 2,
            examples: vec![broken_fail2.text.clone()],
        },
    ];
    klaw_kb::gate::reverify_combined_table(
        &mut two_broken_table,
        &mut two_broken_verdicts,
        &[&broken_fail, &broken_fail2],
        &[],
        2,
    );
    assert!(two_broken_table.nouns.is_empty(), "{two_broken_table:?}");
    assert!(two_broken_verdicts.iter().all(|v| !v.ok && v.gain == 0));

    // 단일 깨진 치환도 재검증 대상이다. 치환 뒤에도 출처 문장이 읽히지 않으면 탈락해야 한다.
    let broken_sub_fail = FailureRecord {
        text: "주식의 쪼개거나 또는".to_string(),
        count: 2,
        reason: "danglingConj".to_string(),
        at: "또는".to_string(),
        tail: String::new(),
        law: "000004".to_string(),
        art: 4,
        unit: "item".to_string(),
    };
    let broken_sub = SubRule {
        find: "쪼개거나".to_string(),
        to: "분할".to_string(),
        term_id: "r9".to_string(),
        rel_cd: REL_SYNONYM.to_string(),
        source: "dlytrmRlt".to_string(),
        src: RuleSource {
            law: "000004".to_string(),
            art: 4,
            text: broken_sub_fail.text.clone(),
        },
    };
    let broken_sub_verdict = klaw_kb::model::GateVerdict {
        rule: "S:쪼개거나->분할".to_string(),
        to: Some("분할".to_string()),
        ok: true,
        why: None,
        gain: 2,
        examples: vec![broken_sub_fail.text.clone()],
    };
    let mut single_sub_table = RuleTable {
        version: 1,
        nouns: Vec::new(),
        substitutions: vec![broken_sub.clone()],
    };
    let mut single_sub_verdicts = vec![broken_sub_verdict.clone()];
    klaw_kb::gate::reverify_combined_table(
        &mut single_sub_table,
        &mut single_sub_verdicts,
        &[],
        &[&broken_sub_fail],
        2,
    );
    assert!(
        single_sub_table.substitutions.is_empty(),
        "{single_sub_table:?}"
    );
    assert!(!single_sub_verdicts[0].ok);
    assert_eq!(single_sub_verdicts[0].gain, 0);
    assert!(single_sub_verdicts[0].examples.is_empty());

    // 깨진 치환 + 깨진 명사: 치환 탈락 뒤 남은 단일 명사까지 재검증해 둘 다 탈락해야 한다.
    // 치환 탈락 뒤 규칙 1건에서 멈추는 조기 break 가 되살아나면 이 케이스가 실패한다.
    let mut sub_noun_table = RuleTable {
        version: 1,
        nouns: vec![NounRule {
            noun: "엉터리".to_string(),
            term_id: "2".to_string(),
            source: "lstrmAI".to_string(),
            src: RuleSource {
                law: "000002".to_string(),
                art: 2,
                text: broken_fail.text.clone(),
            },
        }],
        substitutions: vec![broken_sub],
    };
    let mut sub_noun_verdicts = vec![
        broken_sub_verdict,
        klaw_kb::model::GateVerdict {
            rule: "N:엉터리".to_string(),
            to: None,
            ok: true,
            why: None,
            gain: 2,
            examples: vec![broken_fail.text.clone()],
        },
    ];
    klaw_kb::gate::reverify_combined_table(
        &mut sub_noun_table,
        &mut sub_noun_verdicts,
        &[&broken_fail],
        &[&broken_sub_fail],
        2,
    );
    assert!(sub_noun_table.nouns.is_empty(), "{sub_noun_table:?}");
    assert!(
        sub_noun_table.substitutions.is_empty(),
        "{sub_noun_table:?}"
    );
    assert!(sub_noun_verdicts.iter().all(|v| !v.ok && v.gain == 0));
}

#[test]
fn cli_unknown_help_dash_text_bom_partial_overlap_and_atomic_gate_staging() {
    let root = tmpdir("cli-e2e");

    // 1) 모르는 명령 + --help 는 성공(0)으로 끝나면 안 되고 종료 코드 2 여야 한다.
    let (code, _, err) = run_kb(&["bogus-cmd", "--help"]);
    assert_eq!(code, 2, "{err}");
    let (code_ok, _, _) = run_kb(&["fetch", "--help"]);
    assert_eq!(code_ok, 0);

    // 2) inspect --text 값이 `--` 로 시작하는 일반 문장이어도 추적할 수 있어야 하며, 실제 옵션 삼킴은 계속 거부한다.
    let rules_file = root.join("empty_rules.json");
    fs::write(&rules_file, r#"{"version":1,"nouns":[],"substitutions":[]}"#).unwrap();
    let (code_dash, out_dash, err_dash) = run_kb(&[
        "inspect",
        "--rules",
        rules_file.to_str().unwrap(),
        "--text",
        "-- 사업자는 신고하여야 한다.",
    ]);
    assert_eq!(code_dash, 0, "{err_dash}");
    assert!(out_dash.contains("\"ok\""), "{out_dash}");

    let (code_swallow, _, _) = run_kb(&[
        "inspect",
        "--rules",
        rules_file.to_str().unwrap(),
        "--text",
        "--item",
    ]);
    assert_eq!(code_swallow, 2, "실제 플래그 삼킴은 거부해야 함");

    // 3) UTF-8 BOM + 중복 질의 파일 + 기본 타깃(dlytrm 제외 3종) + 부분 중복 페이지 수집
    let queries_file = root.join("queries.txt");
    fs::write(&queries_file, "\u{feff}적극\n적극\n# 주석\n").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let scheme = "ht".to_string() + "tp";
    let base_url = format!("{scheme}://{addr}/DRF");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_c = Arc::clone(&stop);
    let dlytrm_hits = Arc::new(AtomicUsize::new(0));
    let dlytrm_hits_c = Arc::clone(&dlytrm_hits);
    let lstrm_calls = Arc::new(AtomicUsize::new(0));
    let lstrm_calls_c = Arc::clone(&lstrm_calls);

    let handle = thread::spawn(move || {
        while !stop_c.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("");
                    assert!(
                        !path.contains("%EF%BB%BF"),
                        "질의어에 UTF-8 BOM 이 섞여 전송됨: {path}"
                    );
                    let body = if path.contains("target=dlytrm&") {
                        dlytrm_hits_c.fetch_add(1, Ordering::SeqCst);
                        r#"{"DlytrmSearch":{"검색결과개수":0}}"#.to_string()
                    } else if path.contains("target=lstrmAI") {
                        let c = lstrm_calls_c.fetch_add(1, Ordering::SeqCst);
                        if c == 0 {
                            let rows: Vec<String> = (1..=50)
                                .map(|i| {
                                    let name = if i == 1 {
                                        "적극".to_string()
                                    } else {
                                        format!("용어{i}")
                                    };
                                    format!(r#"{{"법령용어 id":"{i}","법령용어명":"{name}"}}"#)
                                })
                                .collect();
                            format!(
                                r#"{{"LsTrmSearch":{{"검색결과개수":60,"법령용어":[{}]}}}}"#,
                                rows.join(",")
                            )
                        } else {
                            let rows: Vec<String> = (46..=55)
                                .map(|i| {
                                    format!(r#"{{"법령용어 id":"{i}","법령용어명":"용어{i}"}}"#)
                                })
                                .collect();
                            format!(
                                r#"{{"LsTrmSearch":{{"검색결과개수":60,"법령용어":[{}]}}}}"#,
                                rows.join(",")
                            )
                        }
                    } else if path.contains("target=dlytrmRlt") {
                        r#"{"DlytrmRltService":{"검색결과개수":0}}"#.to_string()
                    } else {
                        r#"{"LstrmRltService":{"검색결과개수":0}}"#.to_string()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(std::time::Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let cache_dir = root.join("cache");
    let (f_code, _, f_err) = run_kb(&[
        "fetch",
        "--cache",
        cache_dir.to_str().unwrap(),
        "--oc",
        "TEST_OC",
        "--queries",
        queries_file.to_str().unwrap(),
        "--base-url",
        &base_url,
        "--rps",
        "500",
    ]);
    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();

    assert_eq!(f_code, 0, "{f_err}");
    assert_eq!(
        dlytrm_hits.load(Ordering::SeqCst),
        0,
        "게이트 미소비 타깃 dlytrm 은 기본 수집 대상에서 빠져야 함"
    );
    assert_eq!(
        lstrm_calls.load(Ordering::SeqCst),
        2,
        "중복 질의가 제거되어 2페이지만 호출되어야 함"
    );
    let store = KbStore::open_existing(&cache_dir).unwrap();
    assert_eq!(
        store.line_count("lstrm_ai.jsonl"),
        55,
        "부분 중복 5행은 중복 적재되지 않고 고유 55행만 적재되어야 함"
    );

    // 4) 게이트: --accept 경로 충돌 거부 및 0건 채택 시 기존 verdict.jsonl / 규칙 표 보존
    let build_dir = root.join("build");
    write_shard(
        &build_dir.join("sem/s1.jsonl"),
        &[
            r#"{"ok":false,"text":"적극 또는 소극의 요건","law":"000001","art":1,"unit":"item"}"#,
            r#"{"ok":false,"text":"적극 또는 소극의 기준","law":"000001","art":2,"unit":"item"}"#,
        ],
    );
    let work_dir = root.join("work");
    fs::create_dir_all(&work_dir).unwrap();
    let verdict_file = work_dir.join("verdict.jsonl");
    let accept_file = root.join("accepted_rules.json");
    fs::write(&verdict_file, "OLD_VERDICT\n").unwrap();
    fs::write(&accept_file, "OLD_RULES\n").unwrap();

    // --accept 가 캐시 내부 파일(.prev/.lock 포함)이나 빌드 하위 파일(sem/*.jsonl)을 가리키면 거부해야 한다.
    for bad_accept in [
        cache_dir.join("lstrm_ai.jsonl"),
        cache_dir.join("lstrm_ai.jsonl.prev"),
        cache_dir.join(".klaw-kb.lock"),
        build_dir.join("sem").join("law1.jsonl"),
        verdict_file.clone(),
    ] {
        let (col_code, _, col_err) = run_kb(&[
            "gate",
            "--cache",
            cache_dir.to_str().unwrap(),
            "--build",
            build_dir.to_str().unwrap(),
            "--work",
            work_dir.to_str().unwrap(),
            "--accept",
            bad_accept.to_str().unwrap(),
        ]);
        assert_eq!(
            col_code,
            1,
            "충돌 경로 거부 실패 ({}): {col_err}",
            bad_accept.display()
        );
    }

    // 채택 0건(--min-gain 999) 오류 종료 시 기존 verdict.jsonl 과 기존 규칙 표가 모두 그대로 유지되어야 한다.
    let (zero_code, _, _) = run_kb(&[
        "gate",
        "--cache",
        cache_dir.to_str().unwrap(),
        "--build",
        build_dir.to_str().unwrap(),
        "--work",
        work_dir.to_str().unwrap(),
        "--min-gain",
        "999",
        "--accept",
        accept_file.to_str().unwrap(),
    ]);
    assert_eq!(zero_code, 1);
    assert_eq!(fs::read_to_string(&accept_file).unwrap(), "OLD_RULES\n");
    assert_eq!(
        fs::read_to_string(&verdict_file).unwrap(),
        "OLD_VERDICT\n",
        "채택 0건 실패 시 판정 기록만 새것으로 덮이면 안 됨"
    );

    // 정상 채택(--min-gain 2) 시 규칙 표와 판정 기록이 모두 원자적으로 갱신된다.
    let (ok_code, ok_out, ok_err) = run_kb(&[
        "gate",
        "--cache",
        cache_dir.to_str().unwrap(),
        "--build",
        build_dir.to_str().unwrap(),
        "--work",
        work_dir.to_str().unwrap(),
        "--min-gain",
        "2",
        "--accept",
        accept_file.to_str().unwrap(),
    ]);
    assert_eq!(ok_code, 0, "{ok_err}");
    assert!(ok_out.contains("고유 가중합"), "{ok_out}");
    let saved_rules = fs::read_to_string(&accept_file).unwrap();
    assert!(saved_rules.contains("\"적극\""), "{saved_rules}");
    assert_ne!(fs::read_to_string(&verdict_file).unwrap(), "OLD_VERDICT\n");

    // manifest.json version 위조, counts.queries_done/failed 누락, raw_lines 불일치는 모두 거부해야 한다.
    let store = KbStore::open_existing(&cache_dir).unwrap();
    let orig_manifest = fs::read_to_string(cache_dir.join("manifest.json")).unwrap();
    let bad_ver = orig_manifest.replace("\"version\": 2", "\"version\": 99");
    fs::write(cache_dir.join("manifest.json"), bad_ver).unwrap();
    assert!(store.verify_and_read_for_gate().is_err());

    let mut mv_no_done: serde_json::Value = serde_json::from_str(&orig_manifest).unwrap();
    mv_no_done["counts"]
        .as_object_mut()
        .unwrap()
        .remove("queries_done");
    fs::write(
        cache_dir.join("manifest.json"),
        serde_json::to_string_pretty(&mv_no_done).unwrap(),
    )
    .unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "counts.queries_done 누락을 거부해야 함"
    );

    let mut mv_no_failed: serde_json::Value = serde_json::from_str(&orig_manifest).unwrap();
    mv_no_failed["counts"]
        .as_object_mut()
        .unwrap()
        .remove("failed");
    fs::write(
        cache_dir.join("manifest.json"),
        serde_json::to_string_pretty(&mv_no_failed).unwrap(),
    )
    .unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "counts.failed 누락을 거부해야 함"
    );

    let mut mv_bad_raw: serde_json::Value = serde_json::from_str(&orig_manifest).unwrap();
    mv_bad_raw["raw_lines"]["queries_done"] = serde_json::json!(999);
    fs::write(
        cache_dir.join("manifest.json"),
        serde_json::to_string_pretty(&mv_bad_raw).unwrap(),
    )
    .unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "raw_lines.queries_done 값 불일치를 거부해야 함"
    );

    let mut mv_bad_fraw: serde_json::Value = serde_json::from_str(&orig_manifest).unwrap();
    mv_bad_fraw["raw_lines"]["failed"] = serde_json::json!(999);
    fs::write(
        cache_dir.join("manifest.json"),
        serde_json::to_string_pretty(&mv_bad_fraw).unwrap(),
    )
    .unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "raw_lines.failed 값 불일치를 거부해야 함"
    );

    fs::write(cache_dir.join("manifest.json"), &orig_manifest).unwrap();
    store.append_failed("lstrmAI", "실패질의", "HTTP 500").unwrap();
    assert!(
        store.verify_and_read_for_gate().is_err(),
        "manifest.json 기록 후 failed.jsonl 변조를 탐지해야 함"
    );

    // 이전 fetch 의 queries_done/failed 기록이 남아 있던 캐시에 import_snapshot_to_cache 를 덮어써도
    // 잔류 기록이 정리되어 verify_and_read_for_gate 가 정합하게 통과해야 한다.
    let snap_dir = root.join("snap");
    fs::create_dir_all(snap_dir.join("lstrmAI/list")).unwrap();
    fs::write(
        snap_dir.join("lstrmAI/list/page_00001.xml"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id=\"77\"><법령용어명>스냅샷용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>",
    )
    .unwrap();
    store.mark_done("lstrmAI", "옛질의", 99).unwrap();
    let rep = klaw_kb::import_snap::import_snapshot_to_cache(&snap_dir, &cache_dir, 1, 0).unwrap();
    assert_eq!(rep.legal_terms, 1);
    let (snap_terms, _) = store.verify_and_read_for_gate().unwrap();
    assert_eq!(snap_terms.len(), 1);
    assert_eq!(snap_terms[0].name, "스냅샷용어");

    // 음성 대조: 잔류 기록 자리에 디렉터리가 있어 삭제가 실패하면(NotFound 아님)
    // 적재는 오류로 끝나고 manifest 를 써서 잔류 기록을 정당화하면 안 된다.
    for stale in ["queries_done.jsonl", "failed.jsonl"] {
        let bad_cache = root.join(format!("bad-cache-{stale}"));
        fs::create_dir_all(bad_cache.join(stale)).unwrap();
        let err = klaw_kb::import_snap::import_snapshot_to_cache(&snap_dir, &bad_cache, 1, 0)
            .expect_err("잔류 기록 삭제 실패를 침묵 통과시키면 안 됨");
        // 삭제 실패 자체에서 멈춰야 한다. manifest 작성 단계의 읽기 실패로 우연히
        // 오류가 나는 경우와 구분해야 삭제 오류 전파 분기가 고정된다.
        assert!(
            err.contains("잔류 수집 기록을 지우지 못했습니다") && err.contains(stale),
            "{stale}: {err}"
        );
        assert!(
            !bad_cache.join("manifest.json").exists(),
            "{stale} 삭제 실패 뒤 manifest 가 쓰이면 안 됨"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn inv10_kb_bin_single_source_and_missing_binary_diagnostics_issue12() {
    if let Some(missing) = std::env::var_os("KLAW_KB_TEST_PROBE_MISSING_BIN_12") {
        let _ = run_kb_with_bin(Path::new(&missing), &["fetch", "--help"], "issue12");
        return;
    }

    let expected_name = format!("klaw-kb{}", std::env::consts::EXE_SUFFIX);
    assert_eq!(kb_bin(), Path::new(env!("CARGO_BIN_EXE_klaw-kb")));
    assert!(kb_bin().is_file(), "baked klaw-kb binary must exist");
    match try_run_kb_bin(kb_bin(), &["fetch", "--help"], "issue12") {
        Ok((rc, _, _)) => assert_eq!(rc, 0),
        Err(e) => panic!("expected ok spawn from baked kb_bin, got: {e}"),
    }

    let root = tmpdir("kb-bin-no-fallback-12");
    let fake_debug_dir = root.join("target/debug");
    let fake_release_dir = root.join("target/release");
    fs::create_dir_all(&fake_debug_dir).unwrap();
    fs::create_dir_all(&fake_release_dir).unwrap();
    fs::copy(kb_bin(), fake_debug_dir.join(&expected_name)).unwrap();
    let missing_release_bin = fake_release_dir.join(&expected_name);

    let err = match try_run_kb_bin(&missing_release_bin, &["fetch", "--help"], "issue12") {
        Ok(res) => panic!("missing target binary must not fall back to sibling profile: {res:?}"),
        Err(e) => e,
    };
    let missing_str = missing_release_bin.display().to_string();
    assert!(
        err.contains(&missing_str) && err.contains("cargo test -p klaw-kb --test issue12"),
        "unexpected diagnostic: {err}"
    );

    let self_exe = std::env::current_exe().unwrap();
    let child = Command::new(&self_exe)
        .args([
            "--exact",
            "inv10_kb_bin_single_source_and_missing_binary_diagnostics_issue12",
        ])
        .env("KLAW_KB_TEST_PROBE_MISSING_BIN_12", &missing_release_bin)
        .output()
        .unwrap();
    let child_out = String::from_utf8_lossy(&child.stdout);
    let child_err = String::from_utf8_lossy(&child.stderr);
    assert_eq!(child.status.code(), Some(1));
    assert!(!child_out.contains("panicked") && !child_err.contains("panicked"));
    assert!(
        child_err.contains(&missing_str)
            && child_err.contains("cargo test -p klaw-kb --test issue12")
    );

    let _ = fs::remove_dir_all(&root);
}
