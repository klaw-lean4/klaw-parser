//! 이슈 #11 (§4 klaw-knp 잔여 경계) 통합 양성·음성 대조 시험(INV-10).

use klaw_knp::np::{self, K};
use klaw_knp::store::Store;
use std::path::PathBuf;

fn tmpdir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "klaw_knp_issue11_{name}_{}_{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn units_match_body_validates_unit_kind_sequence_and_superscript_fractions() {
    // 1) 음성 대조: 글자열은 같아도 전부 CASE·ADV 이거나 조사·관형격 순서가 깨진 단위 열은 거부
    let body = "국세청장의 승인";
    for poisoned in [
        vec![(K::Case, "국세청장의".into()), (K::Adv, "승인".into())],
        vec![
            (K::Case, "국세청장".into()),
            (K::Case, "의".into()),
            (K::Case, "승인".into()),
        ],
        vec![(K::Adv, "국세청장의".into()), (K::Adv, "승인".into())],
        vec![
            (K::N, "국세청장".into()),
            (K::Case, "의".into()),
            (K::N, "승인".into()),
        ],
        vec![(K::Adv, "국세청장의".into()), (K::N, "승인".into())],
        vec![(K::Gen, "의".into()), (K::N, "국세청장승인".into())],
        vec![
            (K::N, "국세청장".into()),
            (K::Gen, "승인".into()),
            (K::N, "의".into()),
        ],
        vec![(K::N, "국세청장".into()), (K::Cj, "의".into())],
    ] {
        assert!(
            !np::units_match_body(&poisoned, body, 0, "Qref"),
            "오염된 단위 종류 열이 통과됨: {poisoned:?}"
        );
    }

    // 2) 양성 대조: 정상 명사구 및 관계절(Case/Adv -> Vetm -> N) 단위 열은 통과
    let good_gen = vec![
        (K::N, "국세청장".into()),
        (K::Gen, "의".into()),
        (K::N, "승인".into()),
    ];
    assert!(np::units_match_body(&good_gen, body, 0, "Qref"));

    let good_rel = vec![
        (K::N, "위원장".into()),
        (K::Case, "이".into()),
        (K::Adv, "직접".into()),
        (K::Vetm, "승인한".into()),
        (K::N, "사항".into()),
    ];
    assert!(np::units_match_body(
        &good_rel,
        "위원장이 직접 승인한 사항",
        0,
        "Qref"
    ));

    // 2-1) 양성 대조(비차단 지적 반영): 생성기가 만들 수 있는 단위 종류 열은 거부하지 않는다.
    //      - 관형형 없이도 서는 Adv(`직접 승인`)
    //      - 뒤에 Vetm 이 없는 조사 Case(`위원회에서 승인`)
    //      - Case 뒤의 접속 표지 Cj(`위원회에서 와 승인`)
    //      - 앞에 Adv·Case 가 없는 Cv(`승인하고 지명한 사항`)
    assert!(
        np::units_match_body(
            &[(K::Adv, "직접".into()), (K::N, "승인".into())],
            "직접 승인",
            0,
            "Qref"
        ),
        "Adv+N(직접 승인) 열이 거부됨"
    );
    assert!(
        np::units_match_body(
            &[
                (K::N, "위원회".into()),
                (K::Case, "에서".into()),
                (K::N, "승인".into())
            ],
            "위원회에서 승인",
            0,
            "Qref"
        ),
        "N+Case+N(위원회에서 승인) 열이 거부됨"
    );
    assert!(
        np::units_match_body(
            &[
                (K::N, "위원회".into()),
                (K::Case, "에서".into()),
                (K::Cj, "와".into()),
                (K::N, "승인".into())
            ],
            "위원회에서 와 승인",
            0,
            "Qref"
        ),
        "N+Case+Cj+N 열이 거부됨"
    );
    assert!(
        np::units_match_body(
            &[
                (K::N, "승인".into()),
                (K::Cv, "하고".into()),
                (K::Vetm, "지명한".into()),
                (K::N, "사항".into())
            ],
            "승인하고 지명한 사항",
            0,
            "Qref"
        ),
        "N+Cv+Vetm+N(승인하고 지명한 사항) 열이 거부됨"
    );

    // 3) 위첨자(²)·분수(½) 침묵 소실 차단(음성) vs 일치 보존(양성)
    assert!(!np::units_match_body(
        &[(K::N, "m".into())],
        "m²",
        0,
        "Qref"
    ));
    assert!(!np::units_match_body(
        &[(K::N, "m³".into())],
        "m²",
        0,
        "Qref"
    ));
    assert!(np::units_match_body(
        &[(K::N, "m²".into())],
        "m²",
        0,
        "Qref"
    ));

    assert!(!np::units_match_body(
        &[(K::N, "1".into())],
        "1½",
        0,
        "Qref"
    ));
    assert!(np::units_match_body(
        &[(K::N, "1".into()), (K::N, "½".into())],
        "1½",
        0,
        "Qref"
    ));
}

#[test]
fn units_match_body_blocks_silent_loss_of_underscore_combining_superscript_fraction() {
    // 차단 1 회귀 고정(INV-02·INV-05·INV-10): 캐시 단위 대조가 토큰 덮음 검사와 같은 술어를 써서
    // `_`·결합 표시·기타 위/아래첨자·분수·변이 선택자가 본문과 단위 양쪽에서 지워지지 않아야 한다.
    for (units, body) in [
        (vec![(K::N, "ab".to_string())], "a_b"),
        (vec![(K::N, "가승인".to_string())], "가\u{0301} 승인"),
        (vec![(K::N, "가".to_string())], "가\u{0652}"),
        (vec![(K::N, "가".to_string())], "가\u{FE0F}"),
        (vec![(K::N, "m".to_string())], "m\u{2074}"),
        (vec![(K::N, "H".to_string())], "H\u{2082}"),
        (vec![(K::N, "1".to_string())], "1\u{2153}"),
        (vec![(K::N, "1".to_string())], "1\u{215F}"),
    ] {
        assert!(
            !np::units_match_body(&units, body, 0, "Qref"),
            "덮음 요구 글자 소실이 대조를 통과함: {body:?} vs {units:?}"
        );
    }

    // 양성 대조: 같은 글자가 단위 표기에 보존돼 있으면 통과하고, 기호·공백·자리표시자는 계속 빠진다.
    for (units, body) in [
        (vec![(K::N, "a_b".to_string())], "a_b"),
        (vec![(K::N, "가\u{0301}".to_string())], "가\u{0301}"),
        (vec![(K::N, "가\u{0652}".to_string())], "가\u{0652}"),
        (vec![(K::N, "가\u{FE0F}".to_string())], "가\u{FE0F}"),
        (vec![(K::N, "m\u{2074}".to_string())], "m\u{2074}"),
        (vec![(K::N, "H\u{2082}".to_string())], "H\u{2082}"),
        (vec![(K::N, "1\u{2153}".to_string())], "1\u{2153}"),
        (vec![(K::N, "1\u{215F}".to_string())], "1\u{215F}"),
        (
            vec![(K::N, "승인".to_string()), (K::N, "지명".to_string())],
            "승인/지명",
        ),
        (vec![(K::N, "승인".to_string())], "① 승인"),
    ] {
        assert!(
            np::units_match_body(&units, body, 0, "Qref"),
            "정상 대조가 거부됨: {body:?} vs {units:?}"
        );
    }
}

#[test]
fn store_rejects_oversized_body_and_trims_rows_and_bytes_during_runtime_flush() {
    let dir = tmpdir("runtime_trim");
    let db = dir.join("knp.sqlite");
    let mut st = Store::open(&db, "test-model-issue11").unwrap();

    // 1) 거대 본문(MAX_BODY_BYTES 초과)은 put_morph 가 캐시에 쌓지 않고 get_morph 도 거부
    let huge_body = "가".repeat(np::MAX_BODY_BYTES / 3 + 16);
    assert!(huge_body.len() > np::MAX_BODY_BYTES);
    st.put_morph(
        &huge_body,
        0,
        "Qref",
        &Some(vec![(K::N, huge_body.clone())]),
    );
    assert_eq!(st.pending_len(), 0, "상한 초과 본문이 pending 에 적재됨");
    assert!(st.get_morph(&huge_body, 0, "Qref").is_none());

    // 2) 오염된 CASE/ADV 단위 열은 서명이 맞아도 get_morph 가 무효로 거른다
    st.put_morph(
        "국세청장의 승인",
        0,
        "Qref",
        &Some(vec![
            (K::Case, "국세청장의".into()),
            (K::Adv, "승인".into()),
        ]),
    );
    st.flush().unwrap();
    assert!(
        st.get_morph("국세청장의 승인", 0, "Qref").is_none(),
        "단위 종류 순서가 깨진 캐시 행이 적중하면 안 됨"
    );

    // 3) 실행 중 flush 마다 행 수(max_rows=5) 상한을 지켜 무한 증가하지 않음
    st.set_limits(5, 1024 * 1024).unwrap();
    for i in 0..12 {
        let b = format!("항목{i:02}");
        st.put_morph(&b, 0, "Qref", &Some(vec![(K::N, b.clone())]));
    }
    st.flush().unwrap();
    let hits_row_cap = (0..12)
        .filter(|i| {
            let b = format!("항목{i:02}");
            st.get_morph(&b, 0, "Qref").is_some()
        })
        .count();
    assert!(
        (4..=5).contains(&hits_row_cap),
        "실행 중 flush 가 행 상한(5)을 지키지 못함: hits={hits_row_cap}"
    );

    // 4) 실행 중 flush 마다 바이트 상한(max_bytes=1200, 1행 약 250B -> 10행 중 약 4행만 유지)도 함께 적용
    let db_bytes = dir.join("knp_bytes.sqlite");
    let mut st_b = Store::open(&db_bytes, "test-model-issue11-bytes").unwrap();
    st_b.set_limits(100, 1200).unwrap();
    for i in 0..10 {
        let b = format!("바이트상한시험명사{i:02}");
        st_b.put_morph(&b, 0, "Qref", &Some(vec![(K::N, b.clone())]));
    }
    st_b.flush().unwrap();
    let hits_byte_cap = (0..10)
        .filter(|i| {
            let b = format!("바이트상한시험명사{i:02}");
            st_b.get_morph(&b, 0, "Qref").is_some()
        })
        .count();
    assert!(
        (2..8).contains(&hits_byte_cap),
        "실행 중 flush 가 바이트 상한(1200)을 적용하지 못함: hits={hits_byte_cap}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn combining_marks_cover_full_unicode_mark_category_and_cv_chain_boundaries() {
    // 1) Round 2 비차단 2 회귀 고정(INV-02·INV-05·INV-10):
    //    부분 블록 나열에서 빠졌던 U+07FD(Mn), U+0898(Mn), U+0488(Me), U+302E(Mc),
    //    고평면 U+1E94A(Mn), 변이 선택자 보충 U+E01EF(Mn) 소실을 모두 거부(음성)하고 보존 시 통과(양성).
    for mark in [
        '\u{07FD}',
        '\u{0898}',
        '\u{0488}',
        '\u{302E}',
        '\u{1E94A}',
        '\u{E01EF}',
    ] {
        let body = format!("가{mark}");
        assert!(
            !np::units_match_body(&[(K::N, "가".into())], &body, 0, "Qref"),
            "결합 표시 {mark:?}(U+{:04X}) 소실이 캐시 대조를 통과함",
            mark as u32
        );
        assert!(
            np::units_match_body(&[(K::N, body.clone())], &body, 0, "Qref"),
            "결합 표시 {mark:?}(U+{:04X}) 보존 단위가 거부됨",
            mark as u32
        );
    }

    // 2) Round 2 비차단 3 회귀 고정(INV-03·INV-10):
    //    `위원장이 승인하고 심의하여 지명한 사항`은 `units_from_tokens`가 어간+EC 단위를 접어
    //    연속 `Cv -> Cv`(`[N, Case, Cv, Cv, Vetm, N]`)를 실제로 생성하고 CYK 가 중첩 부사절로 파싱한다(양성).
    let body_chain = "위원장이 승인하고 심의하여 지명한 사항";
    let toks = vec![
        ("위원장".into(), "NNG".into(), 0, 3),
        ("이".into(), "JKS".into(), 3, 1),
        ("승인".into(), "NNG".into(), 5, 2),
        ("하".into(), "XSV".into(), 7, 1),
        ("고".into(), "EC".into(), 8, 1),
        ("심의".into(), "NNG".into(), 10, 2),
        ("하".into(), "XSV".into(), 12, 1),
        ("여".into(), "EC".into(), 13, 1),
        ("지명".into(), "NNG".into(), 15, 2),
        ("하".into(), "XSV".into(), 17, 1),
        ("\u{11AB}".into(), "ETM".into(), 17, 1),
        ("사항".into(), "NNG".into(), 19, 2),
    ];
    let units = np::units_from_tokens(&toks, body_chain.chars().count(), &[], "Qref")
        .expect("연속 부사절 토큰에서 단위 열이 생성되어야 함");
    assert_eq!(
        units,
        vec![
            (K::N, "위원장".into()),
            (K::Case, "이".into()),
            (K::Cv, "승인하고".into()),
            (K::Cv, "심의하여".into()),
            (K::Vetm, "지명한".into()),
            (K::N, "사항".into()),
        ]
    );
    assert!(np::units_match_body(&units, body_chain, 0, "Qref"));

    // 음성 대조: 첫 단위 Cv, 후행 Vetm 없는 Cv, Gen/Cj/Det/Vetm 뒤의 Cv 는 모두 거부
    for (bad_units, bad_body) in [
        (
            vec![
                (K::Cv, "승인하고".into()),
                (K::Vetm, "지명한".into()),
                (K::N, "사항".into()),
            ],
            "승인하고 지명한 사항",
        ),
        (
            vec![
                (K::N, "위원장".into()),
                (K::Case, "이".into()),
                (K::Cv, "승인하고".into()),
                (K::N, "사항".into()),
            ],
            "위원장이 승인하고 사항",
        ),
        (
            vec![
                (K::N, "위원장".into()),
                (K::Gen, "의".into()),
                (K::Cv, "승인하고".into()),
                (K::Vetm, "지명한".into()),
                (K::N, "사항".into()),
            ],
            "위원장의 승인하고 지명한 사항",
        ),
        (
            vec![
                (K::Det, "그".into()),
                (K::Cv, "승인하고".into()),
                (K::Vetm, "지명한".into()),
                (K::N, "사항".into()),
            ],
            "그 승인하고 지명한 사항",
        ),
    ] {
        assert!(
            !np::units_match_body(&bad_units, bad_body, 0, "Qref"),
            "불가능한 Cv 전이가 통과됨: {bad_units:?}"
        );
    }
}

#[test]
fn store_prefilters_oversized_sql_rows_and_degrades_on_corrupt_non_text_without_materializing() {
    let dir = tmpdir("sql_prefilter");
    let db = dir.join("knp.sqlite");
    let model = "test-model-issue11-sql-prefilter";
    let (ns_m, _) = klaw_knp::store::namespaces(model);
    let mut st = Store::open(&db, model).unwrap();

    // 양성 대조: 정상 행 저장·조회 적중
    st.put_morph(
        "정상승인",
        0,
        "Qref",
        &Some(vec![(K::N, "정상승인".into())]),
    );
    st.flush().unwrap();
    assert!(st.get_morph("정상승인", 0, "Qref").is_some());

    // 음성 대조 1: SQLite 내부에서 4 MiB(> 256 KiB) 텍스트 행과 300 KiB 다바이트(UTF-8 바이트만 상한 초과,
    // 글자 수는 100,000 <= 262,144) 텍스트 행을 직접 만들어 넣어도 Rust String 물질화 없이 캐시 미스이며
    // 캐시 자체는 degraded 되지 않는다.
    let raw_conn = rusqlite::Connection::open(&db).unwrap();
    let k_ascii = serde_json::to_string(&("거대영문", 0usize, "Qref")).unwrap();
    raw_conn
        .execute(
            "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, zeroblob(0) || replace(hex(zeroblob(2097152)), '00', '78'))",
            rusqlite::params![ns_m, k_ascii],
        )
        .unwrap();
    let k_utf8 = serde_json::to_string(&("거대한글", 0usize, "Qref")).unwrap();
    let hangul_over = "가".repeat(100_000); // 100,000 chars <= 262,144, but 300,000 bytes > 262,144
    raw_conn
        .execute(
            "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)",
            rusqlite::params![ns_m, k_utf8, hangul_over],
        )
        .unwrap();

    assert!(st.get_morph("거대영문", 0, "Qref").is_none());
    assert!(st.get_morph("거대한글", 0, "Qref").is_none());
    assert!(
        !st.degraded(),
        "크기 초과 텍스트 행은 캐시 미스로만 걸러야 하며 캐시 전체를 끊으면 안 됨"
    );
    assert!(
        st.get_morph("정상승인", 0, "Qref").is_some(),
        "정상 행 적중이 유지되어야 함"
    );

    // 음성 대조 2: 텍스트가 아닌 거대 손상 BLOB(8 MiB zeroblob)은 8 MiB 를 적재하지 않고 즉시 degrade 된다.
    let k_blob = serde_json::to_string(&("손상블롭", 0usize, "Qref")).unwrap();
    raw_conn
        .execute(
            "INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, zeroblob(8388608))",
            rusqlite::params![ns_m, k_blob],
        )
        .unwrap();
    assert!(st.get_morph("손상블롭", 0, "Qref").is_none());
    assert!(
        st.degraded(),
        "비텍스트 손상 행 조회 시 조회 오류를 드러내고 캐시를 끊어야 함"
    );

    drop(raw_conn);
    drop(st);
    let _ = std::fs::remove_dir_all(&dir);
}
