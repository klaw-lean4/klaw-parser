//! 이슈 #47: 뒤 절이 앞 절의 주제를 이어받는다. 값은 `tests/norm_values.tsv` 가 보고, 여기서는 표시와 v1 출력을 본다.

use ksem_front::{handle, kterm, parse_ast_units_with_table, read_ast_units_jsonl};
use serde_json::{json, Value};

fn clauses(t: &str) -> Vec<Value> {
    let r: Value =
        serde_json::from_str(&handle(&json!({"op": "text", "text": t}).to_string())).unwrap();
    r["out"].as_array().unwrap().clone()
}

#[test]
fn inherited_subject_is_marked_with_source_clause() {
    let out = clauses("시장은 계획을 수립하고, 그 내용을 공고하며, 결과를 보고하여야 한다.");
    assert!(
        out[0]["ir"][0].get("subj_from").is_none(),
        "원문에 있던 주체에는 표시가 없다"
    );
    assert_eq!(out[2]["ir"][0]["subj"], "시장");
    assert_eq!(out[2]["ir"][0]["subj_from"], out[0]["clause"]);
    for ir in out[2]["ir"].as_array().unwrap() {
        assert_eq!(ir["subj_from"], 0);
    }
}

/// 앞 절의 ⟦R0⟧ 는 뒤 절에서 다른 참조를 가리키므로 원문으로 풀어 넣는다.
#[test]
fn reference_marks_are_resolved_before_crossing_clauses() {
    let out =
        clauses("제1항에 따른 시장은 서류를 검토하여야 하며, 제2항에 따른 결과를 통지하여야 한다.");
    assert_eq!(out[1]["refs"], json!(["제2항"]));
    assert_eq!(out[1]["ir"][0]["subj"], "제1항에 따른 시장");
}

/// 음성 대조: 다른 주어가 끼면 그 뒤로 이어지지 않고, 행위자가 아닌 주제는 넘기지 않는다.
#[test]
fn uncertain_topics_are_not_inherited() {
    for t in [
        "시장은 계획을 수립하고, 군수가 이를 검토하며, 결과를 보고하여야 한다.",
        "시장은 계획을 수립하여야 하며, 군수가 결과를 보고하여야 한다.",
        "선발고사는 필기고사로 하며, 체력검사로 할 수 있다.",
        "유효기간은 3년으로 하며, 이를 연장할 수 있다.",
        "정기검사는 매년 실시하며, 결과를 보고하여야 한다.",
        "위원은 시장이 위촉하며, 직무를 정지할 수 있다.",
        "시장도 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
    ] {
        let out = clauses(t);
        let last = &out.last().unwrap()["ir"][0];
        assert!(
            last["subj"].is_null() && last.get("subj_from").is_none(),
            "{t}: {last}"
        );
    }
}

/// 동결된 sentence_ir v1 에는 구분할 칸이 없으므로 이어받은 주체를 싣지 않는다.
#[test]
fn sentence_ir_v1_carries_only_written_subjects() {
    let ast = [
        json!({"schema_id": "klaw.spec.v1.ast", "producer": "test", "expected_rows": 1}),
        json!({
            "coord": [{"corpus": "law", "raw_id": "001706", "mst": "253527", "eff_date": "2026-01-01"}, "제1조", 1, null, null],
            "heading": null,
            "text": "군인등은 진료에 협조하여야 하며, 의료행위를 방해하여서는 아니 된다.",
            "envelope": {"lifecycle": "live", "doc_role": "primary_norm", "hierarchy_level": 2, "norm_semantic_enabled": true,
                "is_context_skeleton": false, "valid_window": {"from": "2026-01-01", "to": null}},
        }),
    ]
    .map(|v| v.to_string())
    .join("\n");
    let (_, units) = read_ast_units_jsonl(&ast).unwrap();
    let rows = serde_json::to_value(parse_ast_units_with_table(&units, &kterm::TABLE).unwrap().0)
        .unwrap()
        .to_string();
    assert_eq!(rows.matches("\"subject\":\"군인등\"").count(), 1, "{rows}");
    assert_eq!(rows.matches("\"subject\":null").count(), 1, "{rows}");
    assert!(!rows.contains("subj_from"));
}

/// INV-10: `-에는` 부사어 분절(`다음에는`·`그 다음에는`·`정기 검사에는`·`납부서에는`)은 모든 IR 에 주제를 채우고
/// 복수·기관 주제(`위원들은`·`관계 부처는`·`소관 부서는`·`위탁업체는`)도 뒤 절로 이어지지만,
/// 제3 행위자·대상(정순/역순 혼합 병렬, 복수 접미 `들`, 기관 명칭 `부처`·`부서`·`업체`, 단독 `검사에는`)은
/// 분절로 오독하지 않고 중간 절에 끼어도 앞 주제가 뒤 절로 새지 않는다.
#[test]
fn inv10_eneun_adverbial_inherits_while_agent_target_stays_empty_and_blocks_carry() {
    for (pos, expected_subj) in [
        ("사업자는 신고하여야 하며, 행정처분을 신청한 다음에는 하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 그 다음에는 결과를 보고하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 이전 또는 다음에는 결과를 보고하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 정기 검사에는 자료를 제출하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 당사자 또는 관계인의 신청을 받은 다음에는 통보하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 납부서에는 금액을 기재하여야 한다.", "사업자"),
        ("위원들은 회의에 참석하여야 하며, 직무를 성실히 수행하여야 한다.", "위원들"),
        ("관계 부처는 협의하여야 하며, 결과를 통보하여야 한다.", "관계 부처"),
        ("소관 부서는 자료를 검토하여야 하며, 결과를 통보하여야 한다.", "소관 부서"),
        ("위탁업체는 기준을 준수하여야 하며, 결과를 보고하여야 한다.", "위탁업체"),
    ] {
        let out = clauses(pos);
        for ir in out[1]["ir"].as_array().unwrap() {
            assert_eq!(ir["subj"], expected_subj, "{pos}: {ir}");
            assert_eq!(ir["subj_from"], 0, "{pos}: {ir}");
        }
    }

    for neg in [
        "사업자는 안전기준을 준수하여야 하며, 이를 위반하는 자에는 등록을 취소할 수 있다.",
        "신청인은 서류를 제출하여야 하며, 거짓으로 신청한 자에는 허가를 취소하여야 한다.",
        "사업자는 신고하여야 하며, 그 위반자에는 시정을 명할 수 있다.",
        "사업자는 신고하여야 하며, 당사자에는 청문을 실시하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인에는 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 자신에는 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 상대방에는 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 서류·당사자에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 서류 또는 당사자에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 서류 또는 당사자에는 통보하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 당사자·서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 또는 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 및 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자, 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 시장·서류에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 위반자·자료에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자·서류에는 기재하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 또는 서류에는 통보하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 검사에는 자료를 제출하여야 한다.",
        "사업자는 신고하여야 하며, 당사자들에는 청문을 실시하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인들에는 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 신청인들에는 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 상대방들에는 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 자신들에는 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 위원들에는 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 당사자들 등에는 청문을 실시하여야 한다.",
        "사업자는 신고하여야 하며, 당사자들·서류에는 기재하여야 한다.",
        "위원들은 회의에 참석하여야 하며, 위원들의 직무를 정지할 수 있다.",
        "사업자는 신고하여야 하며, 관계 기관에는 통보하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 관계 부처에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관계부처에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관계 부처에는 통보하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 소관 부서에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 담당부서에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 업체에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 등록된 업체에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 위탁업체에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 시공업체에는 통보하여야 한다.",
        "납부서는 5년간 보관하여야 하며, 사본을 제출하여야 한다.",
    ] {
        let out = clauses(neg);
        for cl in &out[1..] {
            for ir in cl["ir"].as_array().unwrap() {
                assert!(
                    ir["subj"] != "사업자"
                        && ir["subj"] != "신청인"
                        && ir["subj"] != "위원들"
                        && ir["subj"] != "납부서"
                        && ir.get("subj_from").is_none(),
                    "{neg}: {cl}"
                );
            }
        }
    }
}
