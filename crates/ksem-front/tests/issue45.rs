//! 이슈 #45: 짝이 맞는 괄호 안의 마침표·연결 어미에서 문장과 절을 자르지 않는다.
//! 읽혔는지만이 아니라 양상·주체·목적어 값을 확인한다.

use ksem_front::analyze_text;
use ksem_front::lexer::{clauses, clauses_long, sentences};
use serde_json::Value;

/// 절마다 (양상, 주체, 목적어). 못 읽은 절이 있으면 실패한다.
fn norms(text: &str) -> Vec<(String, String, String)> {
    let mut line = String::new();
    ksem_front::V::List(analyze_text(text, false)).dumps(&mut line);
    let out: Vec<Value> = serde_json::from_str(&line).unwrap();
    out.iter()
        .map(|r| {
            assert_eq!(r["ok"], true, "못 읽음: {r}");
            let ir = &r["ir"][0];
            let s = |v: &Value| v.as_str().unwrap_or("-").to_string();
            (s(&r["mod"]), s(&ir["subj"]), s(&ir["obj"]))
        })
        .collect()
}

fn t(m: &str, s: &str, o: &str) -> (String, String, String) {
    (m.into(), s.into(), o.into())
}

#[test]
fn bracketed_period_and_comma_keep_subject() {
    for paren in [
        "(특별자치시장을 포함한다. 이하 같다)",
        "(구청장을 포함하며, 군수를 제외한다)",
        "（특별자치시장을 포함한다. 이하 같다）",
        "(특별자치시장(그 권한을 위임받은 자를 포함한다. 이하 이 조에서 같다)을 포함한다. 이하 같다)",
    ] {
        let text = format!("시장{paren}은 시설의 사용을 허가하여야 한다.");
        assert_eq!(norms(&text), vec![t("OBL", "시장", "시설의 사용")], "입력: {text}");
    }
}

#[test]
fn sentences_outside_brackets_still_split() {
    assert_eq!(
        norms("시장(구청장을 포함한다. 이하 같다)은 허가를 하여야 한다. 다만, 군수(구청장을 포함한다. 이하 같다)는 신고를 하여야 한다."),
        vec![t("OBL", "시장", "허가"), t("OBL", "군수", "신고")]
    );
    // 괄호 바로 앞뒤의 연결 어미에서는 그대로 나눈다.
    assert_eq!(
        clauses("시장은 허가를 하여야 하며(군수를 제외한다), 구청장은 신고를 하여야 한다"),
        vec!["시장은 허가를 하여야 한다(군수를 제외한다)", "구청장은 신고를 하여야 한다"]
    );
}

#[test]
fn square_brackets_do_not_split() {
    let s = "시장[특별자치시장을 포함한다. 이하 같다]·군수·구청장은 시설의 사용을 허가하여야 한다";
    assert_eq!(sentences(s), vec![s]);
    let s = "시장[구청장을 포함하며, 군수(그 대리인을 포함한다. 이하 같다)를 제외한다]은 허가를 하여야 한다";
    assert_eq!(sentences(s), vec![s]);
    assert_eq!(clauses(s), vec![s]);
}

#[test]
fn unmatched_brackets_split_as_before() {
    assert_eq!(
        norms("시장(특별자치시장을 포함한다. 군수는 시설의 사용을 허가하여야 한다."),
        vec![t("DECL", "-", "시장(특별자치시장"), t("OBL", "군수", "시설의 사용")]
    );
    assert_eq!(sentences("시장]은 허가를 한다. 군수)는 신고를 한다.").len(), 2);
    // 짝 없는 괄호가 하나 있어도 다른 짝 맞는 괄호는 지킨다.
    let s = "가) 시장(구청장을 포함한다. 이하 같다)은 허가를 한다";
    assert_eq!(sentences(s), vec![s]);
}

#[test]
fn list_number_paren_is_not_a_closing_pair() {
    let marks = "1) 군수는 신고를 하여야 한다. 2) 구청장은 자료를 제출할 수 있다.";
    assert_eq!(sentences(marks).len(), 2);
    // 짝 없는 여는 괄호가 목록 번호의 `)` 와 짝지어져 문장을 삼키지 않는다.
    assert_eq!(sentences(&format!("시장(구청장을 포함한다. {marks}")).len(), 3);
    // 번호 목록을 품은 괄호는 마지막 `)` 에서 닫힌다.
    let s = "시장(다음의 자를 말한다. 1) 구청장을 포함한다. 2) 군수를 포함한다)은 허가를 한다";
    assert_eq!(sentences(s), vec![s]);
}

#[test]
fn long_clause_split_skips_brackets() {
    let pad = "가 ".repeat(50);
    let inside = format!("시장({pad}구청장을 포함하며 군수를 제외한다)은 허가를 하여야 한다");
    assert_eq!(clauses_long(&inside), vec![inside.clone()]);
    let outside = format!("시장은 {pad}허가를 하며 군수는 신고를 하여야 한다");
    assert_eq!(clauses_long(&outside).len(), 2);
}

/// 괄호 안 목록이 어떤 꼴이어도 바깥 괄호는 마지막 `)` 에서 닫힌다(#52 리뷰).
#[test]
fn list_inside_paren_keeps_outer_pair() {
    for inside in [
        "1) 구청장을 포함한다. 2) 군수를 포함한다",
        "가) 구청장을 포함한다. 나) 군수를 포함한다",
        "다음 각 호의 자 1) 구청장을 포함한다. 2) 군수를 포함한다",
        "다음과 같다. 100) 구청장을 포함한다. 101) 군수를 포함한다",
        "다음의 자를 말한다: 1) 구청장, 2) 군수를 포함한다. 이하 같다",
        "다음의 자를 말한다: 가) 구청장; 나) 군수(그 대리인을 포함한다. 이하 같다)를 포함한다. 이하 같다",
        "1) 별표 1을 포함한다. 2) 별표 2",
        "다음의 자를 말한다: 1) 구청장, 2) 별표 2를 포함한다. 3) 별표 3",
        "1) 구청장(별표 1)을 포함한다. 2) 별표 2",
    ] {
        let text = format!("시장({inside})은 시설의 사용을 허가하여야 한다.");
        assert_eq!(norms(&text), vec![t("OBL", "시장", "시설의 사용")], "입력: {text}");
    }
    assert_eq!(
        norms("시장은 서류(1) 별지 1, 2) 별지 2)를 제출하여야 한다."),
        vec![t("OBL", "시장", "서류")]
    );
}

/// 음성 대조: 번호로 끝나는 진짜 괄호는 거기서 닫히고, 그 뒤 문장은 그대로 나뉜다.
#[test]
fn paren_ending_with_number_still_closes() {
    for s in [
        "시장(별표 1)은 허가를 한다. 군수는 신고를 한다.",
        "시장(1)은 허가를 한다. 군수(별지 2)는 신고를 한다.",
        "시장(군수(별표 1)를 포함한다. 이하 같다)은 허가를 한다. 군수(가)는 신고를 한다.",
        "시장(구청장을 포함한다. 거) 군수는 신고를 한다.",
    ] {
        assert_eq!(sentences(s).len(), 2, "입력: {s}");
    }
}

/// 음성 대조: 숫자 종결 진짜 괄호 뒤에 인라인 번호 범위가 와도 괄호는 거기서 닫힌다(#52 재검증 BLK-1).
/// 범위 끝 `3)까지`를 고아 닫는 괄호로 세면 앞의 진짜 짝이 목록 번호로 오인돼 주체가 유실됐다.
#[test]
fn number_paren_before_inline_range_still_closes() {
    // 목적어 값은 괄호 없는 같은 문장(`시장은 카목1)부터 …`)의 기존 값과 같다.
    assert_eq!(
        norms("시장(별표 2)은 카목1)부터 3)까지의 시설의 사용을 허가하여야 한다."),
        vec![t("OBL", "시장", "3)까지의 시설의 사용")]
    );
    assert_eq!(
        norms("시장(별표 2)은 시설(별지 3)의 사용을 허가하여야 한다. 군수는 카목1)부터 3)까지 신고를 하여야 한다."),
        vec![t("OBL", "시장", "시설의 사용"), t("OBL", "군수", "신고")]
    );
    assert_eq!(
        norms("시장은 서류(별지 2)를 카목1)부터 3)까지 제출하여야 한다."),
        vec![t("OBL", "시장", "서류")]
    );
    // 목 글자 범위와 맨숫자 범위도 같다.
    assert_eq!(
        norms("시장(별표 2)은 가)부터 다)까지의 시설의 사용을 허가하여야 한다."),
        vec![t("OBL", "시장", "다)까지의 시설의 사용")]
    );
    assert_eq!(
        norms("시장(별표 2)은 1)부터 3)까지의 시설의 사용을 허가하여야 한다."),
        vec![t("OBL", "시장", "3)까지의 시설의 사용")]
    );
    // 양성 대조: 괄호 안 인라인 범위는 바깥 괄호를 밀어내지 않는다.
    assert_eq!(
        norms("시장(카목1)부터 3)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다."),
        vec![t("OBL", "시장", "시설의 사용")]
    );
    // 양성 대조: `)부터`·`)까지`에 붙은 진짜 괄호는 그대로 닫힌다.
    assert_eq!(sentences("시장은 서류(별표 2)부터 제출하여야 한다. 군수는 신고를 한다.").len(), 2);
    assert_eq!(sentences("시장은 서류(별표 2)까지 제출하여야 한다. 군수는 신고를 한다.").len(), 2);
}

/// 번호 꼴 괄호가 많아도 글 길이에 비례해 끝난다.
#[test]
fn many_list_marks_are_linear() {
    let s = format!("시장({}군수를 포함한다)은 허가를 한다", "( 1) 가를 포함한다. ".repeat(40_000));
    let t = std::time::Instant::now();
    assert!(!sentences(&s).is_empty());
    assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
}
