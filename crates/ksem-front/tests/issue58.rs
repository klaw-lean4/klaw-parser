//! 이슈 #58: 판단·추정 서술어(`…것으로 간주한다`, `…로 추정된다`, `…으로 보며`, `…으로 봄`)가
//! `DECL`/`ITEM` 이 아니라 `DEEM`/`PRESUME` 으로 읽힌다.
//! INV-10 양성·음성 대조: `(으로|로)` 접두가 없는 `간주한다`/`의제한다` 와 명사 `봄`,
//! `살펴보며` 같은 복합동사는 `DEEM`/`DECL` 오탐·침범 없이 그대로다.

use ksem_front::handle;
use ksem_front::lexer::clauses;
use serde_json::{json, Value};

fn text_clauses(t: &str) -> Vec<Value> {
    let r: Value = serde_json::from_str(
        &handle(&json!({"op": "text", "text": t, "article": false}).to_string()),
    )
    .unwrap();
    r["out"].as_array().unwrap().clone()
}

/// 절마다 (양상, 주체, 목적어, 서술어, 인자). 빈 값은 `-`.
fn values(t: &str) -> Vec<(String, String, String, String, Vec<String>)> {
    text_clauses(t)
        .iter()
        .map(|c| {
            assert_eq!(c["ok"], true, "{t}: {c}");
            let ir = &c["ir"][0];
            let refs: Vec<&str> = c["refs"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
            let s = |v: &Value| match v.as_str() {
                Some(x) if !x.is_empty() => refs
                    .iter()
                    .enumerate()
                    .fold(x.to_string(), |acc, (k, r)| acc.replace(&format!("⟦R{k}⟧"), r)),
                _ => "-".to_string(),
            };
            let args = ir["args"]
                .as_array()
                .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
                .unwrap_or_default();
            (s(&ir["mod"]), s(&ir["subj"]), s(&ir["obj"]), s(&ir["verb"]), args)
        })
        .collect()
}

fn row(mods: &str, subj: &str, obj: &str, verb: &str, args: &[&str]) -> (String, String, String, String, Vec<String>) {
    (
        mods.into(),
        subj.into(),
        obj.into(),
        verb.into(),
        args.iter().map(|x| x.to_string()).collect(),
    )
}

/// 양성: `(으로|로)` 접두가 붙은 간주·의제·추정은 `DEEM`/`PRESUME` 이다(대조군 `것으로 본다`/`추정한다` 유지).
#[test]
fn deem_and_presume_positive_forms() {
    for (t, want) in [
        (
            "신고를 한 자는 허가를 받은 것으로 간주한다.",
            vec![row("DEEM", "신고를 한 자", "-", "-", &["INS:허가를 받은 것"])],
        ),
        (
            "신고를 한 자는 허가를 받은 것으로 간주된다.",
            vec![row("DEEM", "신고를 한 자", "-", "-", &["INS:허가를 받은 것"])],
        ),
        (
            "이 사람은 법인으로 의제한다.",
            vec![row("DEEM", "이 사람", "-", "-", &["INS:법인"])],
        ),
        (
            "이 사람은 법인으로 의제된다.",
            vec![row("DEEM", "이 사람", "-", "-", &["INS:법인"])],
        ),
        (
            "이 사람은 관리인으로 간주함.",
            vec![row("DEEM", "이 사람", "-", "-", &["INS:관리인"])],
        ),
        (
            "이 사람은 관리인으로 의제함.",
            vec![row("DEEM", "이 사람", "-", "-", &["INS:관리인"])],
        ),
        (
            "형사피고인은 유죄의 판결이 확정될 때까지는 무죄로 추정된다.",
            vec![row(
                "PRESUME",
                "형사피고인",
                "-",
                "-",
                &["UNTIL:유죄의 판결이 확정될 때", "INS:무죄"],
            )],
        ),
        ("무죄로 추정함.", vec![row("PRESUME", "-", "-", "-", &["INS:무죄"])]),
        ("무죄로 추정됨.", vec![row("PRESUME", "-", "-", "-", &["INS:무죄"])]),
        // 대조군: 기존부터 정상인 꼴은 그대로다.
        (
            "허가를 받은 것으로 본다.",
            vec![row("DEEM", "-", "-", "-", &["INS:허가를 받은 것"])],
        ),
        (
            "형사피고인은 유죄의 판결이 확정될 때까지는 무죄로 추정한다.",
            vec![row(
                "PRESUME",
                "형사피고인",
                "-",
                "-",
                &["UNTIL:유죄의 판결이 확정될 때", "INS:무죄"],
            )],
        ),
    ] {
        assert_eq!(values(t), want, "{t}");
    }
}

/// 음성(INV-10): `(으로|로)` 접두가 없는 `간주한다`/`의제한다` 는 `DEEM` 이 아니라 `DECL` 이다.
/// `봄` 이 목적어·명사로 쓰인 문장도 `DEEM` 으로 오탐하지 않는다.
#[test]
fn deem_requires_eomuro_prefix_and_leaves_noun_boem_alone() {
    assert_eq!(
        values("법원은 이를 간주한다."),
        vec![row("DECL", "법원", "이", "간주", &[])]
    );
    assert_eq!(
        values("법원은 이를 의제한다."),
        vec![row("DECL", "법원", "이", "의제", &[])]
    );
    // 명사 `봄`: 서술어 끝말 허용에 `봄` 을 넣되 `…으로/로 봄` 만 통과시킨다.
    assert_eq!(values("가을 봄"), vec![row("ITEM", "-", "-", "-", &[])]);
    for c in text_clauses("봄에는 신고하여야 한다.") {
        assert_eq!(c["mod"], "OBL", "{c}");
    }
    // `봄` 이 목적어로만 쓰이고 서술어가 아닌 문장은 `DEEM` 이 아니다.
    assert_eq!(
        values("일일조업예정시간을 일일조업시간으로 보아야 한다."),
        vec![row("OBL", "-", "일일조업예정시간", "보", &["INS:일일조업시간"])]
    );
}

/// 양성: `…으로/로 보며,` 절은 `DEEM` 이 되고 뒤 절은 그대로 이어진다.
/// 음성: `살펴보며`(및 `…로 살펴보며`)는 `보다` 로 바뀌지 않고 `DECL(살펴보)` 를 유지한다.
#[test]
fn eomuro_bomyeo_clause_becomes_deem_and_keeps_salpyeobomyeo() {
    assert_eq!(
        clauses("지정된 기관은 전담기관으로 보며, 제3항을 준용한다."),
        vec!["지정된 기관은 전담기관으로 본다", "제3항을 준용한다"]
    );
    assert_eq!(
        values("지정된 기관은 전담기관으로 보며, 제3항을 준용한다."),
        vec![
            row("DEEM", "지정된 기관", "-", "-", &["INS:전담기관"]),
            row("APPLY", "-", "제3항", "-", &[]),
        ]
    );
    assert_eq!(
        clauses("시장은 현장을 살펴보며, 결과를 보고하여야 한다."),
        vec!["시장은 현장을 살펴보다", "결과를 보고하여야 한다"]
    );
    assert_eq!(
        values("시장은 현장을 살펴보며, 결과를 보고하여야 한다."),
        vec![
            row("DECL", "시장", "현장", "살펴보", &[]),
            row("OBL", "시장", "결과", "보고하", &[]),
        ]
    );
    // `…로` 로 끝나지만 `…로 보며` 가 아닌 복합동사는 침범하지 않는다.
    assert_eq!(
        values("시장은 현장을 기준으로 살펴보며, 결과를 보고하여야 한다."),
        vec![
            row("DECL", "시장", "현장", "살펴보", &["INS:기준"]),
            row("OBL", "시장", "결과", "보고하", &[]),
        ]
    );
}

/// 양성: 명사형 `…으로/로 봄` 은 `ITEM` 이 아니라 `DEEM` 이다.
#[test]
fn eomuro_boem_noun_deem() {
    assert_eq!(
        values("일일조업예정시간을 일일조업시간으로 봄"),
        vec![row("DEEM", "-", "일일조업예정시간", "-", &["INS:일일조업시간"])]
    );
    assert_eq!(
        values("그 날은 휴일로 봄."),
        vec![row("DEEM", "그 날", "-", "-", &["INS:휴일"])]
    );
}
