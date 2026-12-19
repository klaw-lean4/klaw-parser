//! 이슈 #11 (§4 klaw-knp 잔여 경계) 통합 양성·음성 대조 시험(INV-10).

use klaw_knp::np::{self, K};
use klaw_knp::store::Store;
use std::path::PathBuf;

fn tmpdir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("klaw_knp_issue11_{name}_{}_{nanos}", std::process::id()));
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
        vec![(K::Case, "국세청장".into()), (K::Case, "의".into()), (K::Case, "승인".into())],
        vec![(K::Adv, "국세청장의".into()), (K::Adv, "승인".into())],
        vec![(K::N, "국세청장".into()), (K::Case, "의".into()), (K::N, "승인".into())],
        vec![(K::Adv, "국세청장의".into()), (K::N, "승인".into())],
        vec![(K::Gen, "의".into()), (K::N, "국세청장승인".into())],
        vec![(K::N, "국세청장".into()), (K::Gen, "승인".into()), (K::N, "의".into())],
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
    assert!(np::units_match_body(&good_rel, "위원장이 직접 승인한 사항", 0, "Qref"));

    // 3) 위첨자(²)·분수(½) 침묵 소실 차단(음성) vs 일치 보존(양성)
    assert!(!np::units_match_body(&[(K::N, "m".into())], "m²", 0, "Qref"));
    assert!(!np::units_match_body(&[(K::N, "m³".into())], "m²", 0, "Qref"));
    assert!(np::units_match_body(&[(K::N, "m²".into())], "m²", 0, "Qref"));

    assert!(!np::units_match_body(&[(K::N, "1".into())], "1½", 0, "Qref"));
    assert!(np::units_match_body(
        &[(K::N, "1".into()), (K::N, "½".into())],
        "1½",
        0,
        "Qref"
    ));
}

#[test]
fn store_rejects_oversized_body_and_trims_rows_and_bytes_during_runtime_flush() {
    let dir = tmpdir("runtime_trim");
    let db = dir.join("knp.sqlite");
    let mut st = Store::open(&db, "test-model-issue11").unwrap();

    // 1) 거대 본문(MAX_BODY_BYTES 초과)은 put_morph 가 캐시에 쌓지 않고 get_morph 도 거부
    let huge_body = "가".repeat(np::MAX_BODY_BYTES / 3 + 16);
    assert!(huge_body.len() > np::MAX_BODY_BYTES);
    st.put_morph(&huge_body, 0, "Qref", &Some(vec![(K::N, huge_body.clone())]));
    assert_eq!(st.pending_len(), 0, "상한 초과 본문이 pending 에 적재됨");
    assert!(st.get_morph(&huge_body, 0, "Qref").is_none());

    // 2) 오염된 CASE/ADV 단위 열은 서명이 맞아도 get_morph 가 무효로 거른다
    st.put_morph(
        "국세청장의 승인",
        0,
        "Qref",
        &Some(vec![(K::Case, "국세청장의".into()), (K::Adv, "승인".into())]),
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
