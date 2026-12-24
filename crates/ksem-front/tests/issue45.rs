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

/// 첫 절의 (`parens` 글 목록, 주체, 인자 목록). 괄호 기록이 침묵 유실되지 않는지 본다.
fn parens_args(text: &str) -> (Vec<String>, String, Vec<String>) {
    let mut line = String::new();
    ksem_front::V::List(analyze_text(text, false)).dumps(&mut line);
    let out: Vec<Value> = serde_json::from_str(&line).unwrap();
    let r = &out[0];
    assert_eq!(r["ok"], true, "못 읽음: {r}");
    let texts = r["parens"].as_array().map(|a| a.iter().map(|p| p["text"].as_str().unwrap().to_string()).collect()).unwrap_or_default();
    let args = r["ir"][0]["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect();
    (texts, r["ir"][0]["subj"].as_str().unwrap_or("-").to_string(), args)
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

/// 음성 대조: 앞선 목록·범위 뒤의 진짜 괄호+`부터`는 목록 번호로 오인되지 않는다(#52 재검증 BLK-1).
/// 목록 번호가 열린 괄호 수를 깎으면 `(첨부 2)부터`의 닫는 짝이 범위 시작으로 읽혀 `parens`가 유실됐다.
#[test]
fn true_paren_from_after_list_or_range_still_closes() {
    for (text, paren) in [
        ("1) 시장은 서류(별표 2의2)부터 제출하여야 한다.", "별표 2의2"),
        ("가) 시장은 서류(첨부 2)부터 제출하여야 한다.", "첨부 2"),
        ("시장은 카목1)부터 3)까지의 서류(첨부 2)부터 제출하여야 한다.", "첨부 2"),
        ("1) 시장은 서류(가)부터 제출하여야 한다.", "가"),
        // 목록을 품은 괄호 뒤에서도 같다.
        ("시장(1) 별표 1을 포함한다. 2) 별표 2)은 서류(첨부 2)부터 제출하여야 한다.", "첨부 2"),
    ] {
        let (parens, _, args) = parens_args(text);
        assert!(parens.iter().any(|p| p == paren), "입력: {text}, parens: {parens:?}");
        // `FROM` 인자에 괄호 글자가 섞여 들어가지 않는다(범위 수식어는 붙을 수 있다).
        assert!(args.iter().any(|a| a.starts_with("FROM:") && a.ends_with("서류") && !a.contains('(')), "입력: {text}, args: {args:?}");
    }
    // 범위 끝 꼴 진짜 괄호도 거기서 닫힌다.
    for (text, paren) in [
        ("시장은 서류(1부터 3)까지 제출하여야 한다.", "1부터 3"),
        ("시장은 서류(가부터 다)까지 제출하여야 한다.", "가부터 다"),
    ] {
        let (parens, subj, args) = parens_args(text);
        assert_eq!(parens, vec![paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
        assert_eq!(args, vec!["UNTIL:서류".to_string()], "입력: {text}");
    }
    // 양성 대조: 목록을 품은 괄호가 `)부터`로 닫혀도 안쪽 목록이 바깥 괄호를 밀어내지 않는다.
    let (parens, _, _) = parens_args("시장(1) 별표 1을 포함한다. 2) 별표 2)부터 제출하여야 한다.");
    assert_eq!(parens, vec!["1) 별표 1을 포함한다. 2) 별표 2".to_string()]);
}

/// 음성 대조: `별표1)부터` 꼴 범위 시작이 앞의 진짜 괄호를 밀어내지 않는다(#52 재검증 validNB-1).
/// 양성 대조: 진짜 괄호 `(별표 2)부터`·`(별표2)부터`는 그대로 닫히고, 괄호 안 범위도 바깥을 지킨다.
#[test]
fn appendix_range_start_does_not_push_true_paren() {
    for range in [
        "별표1)부터 3)까지",
        "별지1)부터 3)까지",
        "별표1)내지 3)까지",
        "카목1)내지 3)",
        "별표1)부터 별표3)까지",
        "별표1) 부터 3) 까지",
        "별표1) 내지 3) 까지",
        "첨부1)부터 첨부3)까지",
        "붙임1)부터 붙임3)까지",
        "서식1)부터 서식3)까지",
        "부록1)부터 부록3)까지",
        "별표1)부터 별표3호)까지",
        "별표1호)부터 별표3호)까지",
        "별지 제1호)부터 별지 제3호)까지",
        // BLK-1: `부터`와 반복 머리명사 사이에 말·괄호가 끼어도 범위 끝으로 읽는다.
        "별표1)부터 제2장 별표3)까지",
        "별표1)부터 같은 조 별표3)까지",
        "별표1)부터 같은 항 별표3)까지",
        "별표1)부터 같은 조 별지3)까지",
        "별표1)부터 같은 조 첨부3)까지",
        // validNB-3: 머리명사 없는 `제N)까지`·`제N호)까지` 꼴.
        "별표1)부터 제3)까지",
        "별표1)부터 제3호)까지",
        "별표1호)부터 제3호)까지",
        // muse validNB-1: 부속서 머리명사 `별첨`.
        "별첨1)부터 별첨3)까지",
    ] {
        let text = format!("시장(별표 2)은 {range}의 시설의 사용을 허가하여야 한다.");
        let (parens, subj, _) = parens_args(&text);
        assert_eq!(parens, vec!["별표 2".to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    // 음성 대조(validNB-1): 앞선 범위 뒤의 진짜 괄호 `(별표3)까지`가 뒤 고아 닫는 괄호와 병합되지 않는다.
    for (text, want_paren) in [
        (
            "시장은 별표1)부터 3)까지의 서류(별표3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "별표3",
        ),
        (
            "시장은 별표1)내지 별표2)까지의 서류(첨부3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "첨부3",
        ),
        (
            "시장은 별표1)부터 3)까지의 서류(별표3호)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "별표3호",
        ),
        (
            "시장은 이날부터 (별표3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "별표3",
        ),
    ] {
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    // BLK-1: `부터`가 앞 괄호의 닫는 짝에 붙은 범위도 뒤 반복 머리명사 범위 끝을 Range로 읽는다.
    for text in [
        "시장은 서류(별표 2)부터 제출하고 별표 3)까지 보관하여야 한다.",
        "시장은 서류(별표 2)부터 제출하고 별표3)까지 보관하여야 한다.",
    ] {
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec!["별표 2".to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    // BLK-1: 범위 사이에 다른 진짜 괄호가 끼어도 각 괄호를 그대로 지킨다.
    {
        let text = "시장(별표 2)은 별표1)부터(별표2) 별표3)까지의 시설의 사용을 허가하여야 한다.";
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec!["별표 2".to_string(), "별표2".to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    // validNB-2: 머리명사와 숫자 사이에 공백이 있는 진짜 괄호 `(별표 3)까지`도 뒤 고아와 병합되지 않는다.
    for (text, want_paren) in [
        (
            "시장은 별표1)부터 3)까지의 서류(별표 3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "별표 3",
        ),
        (
            "시장은 별표1)부터 3)까지의 서류(첨부 3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "첨부 3",
        ),
        (
            "시장은 이날부터 (별표 3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "별표 3",
        ),
    ] {
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    // muse validNB-1 과잉: 괄호 안 `부터`가 머리명사 앞에 있어도 `)`는 그 괄호의 닫는 짝이다.
    for (text, want_paren) in [
        (
            "시장(시행일부터 첨부3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "시행일부터 첨부3",
        ),
        (
            "시장(다음부터 별표3호)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "다음부터 별표3호",
        ),
        (
            "시장(다음부터 제3)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "다음부터 제3",
        ),
    ] {
        let (parens, _, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
    }
    for paren in ["(별표 2)부터", "(별표2)부터", "(별지 2)부터"] {
        let text = format!("시장은 서류{paren} 제출하여야 한다.");
        let (parens, subj, args) = parens_args(&text);
        assert_eq!(parens.len(), 1, "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
        assert_eq!(args, vec!["FROM:서류".to_string()], "입력: {text}");
    }
    // 괄호 안 범위는 시작 꼴이 달라도 바깥 괄호를 마지막 `)`에서 닫는다.
    for inside in ["카목1)부터 3)까지", "별표1)부터 3)까지", "1)부터 3)까지", "가)부터 다)까지"] {
        let text = format!("시장({inside}의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.");
        assert_eq!(norms(&text), vec![t("OBL", "시장", "시설의 사용")], "입력: {text}");
        let (parens, _, _) = parens_args(&text);
        assert_eq!(parens, vec![format!("{inside}의 시설을 포함한다")], "입력: {text}");
    }
}

/// 번호 꼴 괄호가 많아도 글 길이에 비례해 끝난다.
#[test]
fn many_list_marks_are_linear() {
    let s = format!("시장({}군수를 포함한다)은 허가를 한다", "( 1) 가를 포함한다. ".repeat(40_000));
    let t = std::time::Instant::now();
    assert!(!sentences(&s).is_empty());
    assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
}

/// 음성 대조: 진짜 괄호 `(…N호)부터`는 `Range`가 아니라 그 괄호의 닫는 짝이다(#52 재검증 validNB-1).
/// 뒤 고아 닫는 괄호가 있어도 `parens`가 병합되지 않고, 문장 경계도 유지된다.
#[test]
fn paren_ending_with_ho_before_range_stays_its_paren() {
    for (text, want_paren) in [
        (
            "시장은 서류(별지 제3호)부터 제출하고 별표 4)은 보관하여야 한다.",
            "별지 제3호",
        ),
        (
            "시장은 서류(별표 3호)부터 제출하고 별표 4)은 보관하여야 한다.",
            "별표 3호",
        ),
        (
            "시장은 서류(제3호)부터 제출하고 별표 4)은 보관하여야 한다.",
            "제3호",
        ),
        (
            "시장은 서류(가목 3호)부터 제출하고 별표 4)은 보관하여야 한다.",
            "가목 3호",
        ),
        (
            "시장은 서류(별표 3호)내지 별표 4)은 보관하여야 한다.",
            "별표 3호",
        ),
        (
            "시장은 서류(별표 4호)은 보관하여야 한다. 군수는 별표 5)은 사용한다.",
            "별표 4호",
        ),
        (
            "시장(별표 2)은 별표1호)부터 별표3호)까지의 시설과 별표 4)은 사용을 허가하여야 한다.",
            "별표 2",
        ),
    ] {
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    // 두 문장은 마침표를 건너 병합되지 않는다(INV-02).
    let two = "시장은 서류(별표 3호)부터 제출하여야 한다. 군수는 별표 4)은 보관하여야 한다.";
    assert_eq!(sentences(two).len(), 2, "입력: {two}");
    let (parens, subj, _) = parens_args(two);
    assert_eq!(parens, vec!["별표 3호".to_string()], "입력: {two}");
    assert_eq!(subj, "시장", "입력: {two}");
}

/// validNB-3: 머리명사 없는 `제N)까지`·`제N호)까지`도 괄호 안에서 범위 끝으로 읽는다.
/// 괄호 안 범위의 `)`를 목록 번호로 오인하면 바깥 괄호가 일찍 닫혀 `parens`가 잘린다.
#[test]
fn je_range_end_inside_paren_keeps_outer_pair() {
    for (text, want_paren) in [
        (
            "시장(별표1)부터 제3)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "별표1)부터 제3)까지의 시설을 포함한다",
        ),
        (
            "시장(별표1)부터 제3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "별표1)부터 제3호)까지의 시설을 포함한다",
        ),
    ] {
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
}

/// 재검증 BLK-1(7971281797): 괄호 안 범위 시작이 `…호)부터`·`…호)내지`여도 뒤에 범위 끝 `)…까지`와
/// 바깥 닫는 `)`가 이어지면 바깥 괄호는 마지막 `)`에서 온전히 닫히고 주체가 오염되지 않는다.
/// 음성 대조: 진짜 괄호 `(…N호)부터` 뒤에 단순 고아(`별표 4)은` 또는 `별표 4)까지` 단독)만 오면 여전히 첫 `)`에서 닫힌다.
#[test]
fn ho_range_start_inside_outer_paren_keeps_outer_pair_and_subject() {
    for (text, want_paren) in [
        (
            "시장(별표1호)부터 별표3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "별표1호)부터 별표3호)까지의 시설을 포함한다",
        ),
        (
            "시장(제1호)부터 제3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "제1호)부터 제3호)까지의 시설을 포함한다",
        ),
        (
            "시장(1호)부터 3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "1호)부터 3호)까지의 시설을 포함한다",
        ),
        (
            "시장(별표1호)내지 별표3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "별표1호)내지 별표3호)까지의 시설을 포함한다",
        ),
        (
            "시장(별표1호)부터 3)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "별표1호)부터 3)까지의 시설을 포함한다",
        ),
        (
            "시장(별표1)부터 별표3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.",
            "별표1)부터 별표3호)까지의 시설을 포함한다",
        ),
    ] {
        assert_eq!(norms(text), vec![t("OBL", "시장", "시설의 사용")], "입력: {text}");
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }

    // 음성 대조: 바깥 닫는 짝이 없는 진짜 괄호 `(별표 3호)부터` + 뒤 고아 `별표 4)까지` 단독 또는 2문장 입력은 병합되지 않는다.
    for (text, want_paren) in [
        (
            "시장은 서류(별표 3호)부터 제출하고 별표 4)까지 보관하여야 한다.",
            "별표 3호",
        ),
        (
            "시장은 서류(별지 제3호)부터 제출하고 별표 4)은 보관하여야 한다.",
            "별지 제3호",
        ),
    ] {
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {text}");
        assert_eq!(subj, "시장", "입력: {text}");
    }
    let two_ho = "시장은 서류(별표 3호)부터 제출하여야 한다. 군수는 별표 4)까지 보관하여야 한다.";
    assert_eq!(sentences(two_ho).len(), 2, "입력: {two_ho}");
    assert_eq!(
        norms(two_ho),
        vec![t("OBL", "시장", "-"), t("OBL", "군수", "-")]
    );
}

/// 재검증 validNB-1(7971281797): `(별표 2)부터` 뒤 문장 경계를 건넌 반복 머리명사 고아(`별표 3)까지`)가
/// 앞 문장의 진짜 괄호와 병합돼 두 문장을 하나로 붕괴시키지 않으며, `까지` 경계 뒤의 진짜 괄호도 그대로 닫힌다.
#[test]
fn range_anchor_across_sentence_boundary_keeps_two_sentences_and_until_boundary() {
    for two in [
        "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 별표 3)까지 보관하여야 한다.",
        "시장은 서류(첨부 2)부터 제출하여야 한다. 군수는 첨부 3)까지 보관하여야 한다.",
        "시장은 서류(별표 2)내지 시설을 점검하여야 한다. 군수는 별표 3)까지 보관하여야 한다.",
    ] {
        assert_eq!(sentences(two).len(), 2, "입력: {two}");
        let (parens, subj, _) = parens_args(two);
        assert!(
            parens.len() == 1 && !parens[0].contains('.'),
            "문장 경계를 건너 병합됨: {two} -> {parens:?}"
        );
        assert_eq!(subj, "시장", "입력: {two}");
        let ns = norms(two);
        assert_eq!(ns.len(), 2, "입력: {two} -> {ns:?}");
        assert_eq!(ns[0].1, "시장", "입력: {two}");
        assert_eq!(ns[1].1, "군수", "입력: {two}");
    }

    // 음성 대조(`까지` 완결 경계 고정 — M6): 앞선 범위(`별표1)부터 3)까지`)가 이미 `까지`로 끝난 뒤에는
    // 그 `부터`가 뒤쪽 절의 `별표4)까지`를 `Range`로 삼키지 않는다.
    // `tail.contains("까지")`가 유지되면 `별표4)까지`는 고아 `Pair`로 남고 앞의 `2)와`가 목록 번호로 걸러지지만,
    // `tail.contains("까지")`가 빠지면 `별표4)까지`가 `Range`로 분류돼 바깥 `시장(... 포함한다)`가 `2)`에서 조기 종료된다.
    let until_boundary_guard =
        "시장(별표1)부터 3)까지의 시설, 1) 구청장, 2)와 군수를 포함한다)은 별표4)까지의 자료를 점검하여야 한다.";
    assert_eq!(
        norms(until_boundary_guard),
        vec![t("OBL", "시장", "별표4)까지의 자료")]
    );
    let (parens_ub, subj_ub, _) = parens_args(until_boundary_guard);
    assert_eq!(
        parens_ub,
        vec!["별표1)부터 3)까지의 시설, 1) 구청장, 2)와 군수를 포함한다".to_string()]
    );
    assert_eq!(subj_ub, "시장");
    // 또한 `까지` 완결 범위 뒤에 별도 열린 괄호 `(구청장, 2)와`가 오고 `별표4)까지`로 이어지는 경우에도
    // `별표4)까지`가 `Pair`로 남아 `2)와`가 목록 번호로 처리된다(`까지` 경계 제거 시 `["구청장, 2"]`로 조기 종료됨).
    let until_boundary_guard_2 =
        "시장은 별표1)부터 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.";
    let (parens_ub2, _, _) = parens_args(until_boundary_guard_2);
    assert_eq!(
        parens_ub2,
        vec!["구청장, 2)와 군수를 포함하고 별표4".to_string()]
    );
}

/// 재검증 validNB-2(7977476206): `(별표 2)부터` 뒤 고아 `…N)까지`가 한 문장 더 이어지는 3문장 사슬에서도
/// 중간 문장의 `까지`가 앞 문장의 범위 시작 앵커를 막지 않아 세 문장이 각각 유지되고 괄호·주체가 살아 있다.
#[test]
fn range_anchor_across_three_sentence_chain_keeps_all_sentences_and_subjects() {
    for (three, want_paren) in [
        (
            "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다.",
            "별표 2",
        ),
        (
            "시장은 서류(첨부 2)부터 제출하여야 한다. 군수는 첨부 3)까지 보관하여야 한다. 도지사는 첨부 4)까지 보관하여야 한다.",
            "첨부 2",
        ),
        (
            "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4호)까지 보관하여야 한다.",
            "별표 2",
        ),
    ] {
        assert_eq!(sentences(three).len(), 3, "입력: {three}");
        let (parens, subj, _) = parens_args(three);
        assert_eq!(parens, vec![want_paren.to_string()], "입력: {three}");
        assert_eq!(subj, "시장", "입력: {three}");
        let ns = norms(three);
        assert_eq!(ns.len(), 3, "입력: {three} -> {ns:?}");
        assert_eq!(
            ns.iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
            vec!["시장", "군수", "도지사"],
            "입력: {three}"
        );
    }
    // 4문장 사슬도 같다.
    let four = "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다. 구청장은 별표 5)까지 보관하여야 한다.";
    assert_eq!(sentences(four).len(), 4, "입력: {four}");
    assert_eq!(parens_args(four).0, vec!["별표 2".to_string()], "입력: {four}");
    let ns4 = norms(four);
    assert_eq!(ns4.len(), 4, "입력: {four} -> {ns4:?}");
    assert_eq!(
        ns4.iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
        vec!["시장", "군수", "도지사", "구청장"],
        "입력: {four}"
    );
}

/// 적대 리뷰 validNB-1(7978689183): `has_range_anchor`의 문장 끝 탐지가 `「」`·`『』`·`[]`·따옴표 안의
/// 마침표·`!`를 문장 경계로 오인하면 같은 문장 안 `3)까지`가 범위를 닫은 것을 보지 못해 `별표4)까지`가
/// 반복 범위 끝으로 오인되고 앞의 `(구청장, 2)`가 조기 종료된다. 양성(인용 마침표 guard): 인용 속 마침표가
/// 있어도 문장 끝이 아직 아니므로 뒤쪽 `3)까지`가 앵커를 닫아 괄호가 온전히 남는다.
#[test]
fn quoted_period_inside_anchor_sentence_keeps_full_parens() {
    const FULL: &str = "구청장, 2)와 군수를 포함하고 별표4";
    for text in [
        "시장은 별표1)부터 「제2조. 이하 같다」에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.",
        "시장은 별표1)부터 『제2조. 이하 같다』에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.",
        "시장은 별표1)부터 [제2조. 이하 같다]에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.",
        "시장은 별표1)부터 \"제2조. 이하 같다\"에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.",
        "시장은 별표1)부터 '제2조. 이하 같다'에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.",
        "시장은 별표1)부터 「주의! 이하 같다」에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.",
    ] {
        assert_eq!(sentences(text).len(), 1, "입력: {text}");
        let (parens, subj, _) = parens_args(text);
        assert_eq!(parens.last().map(String::as_str), Some(FULL), "입력: {text} -> {parens:?}");
        assert_eq!(subj, "시장", "입력: {text}");
        let ns = norms(text);
        assert_eq!(ns.len(), 1, "입력: {text} -> {ns:?}");
        assert_eq!((ns[0].0.as_str(), ns[0].1.as_str()), ("OBL", "시장"), "입력: {text}");
    }
    // 음성 대조 1: 인용 없는 완결 범위 뒤의 `(구청장, 2)`와 `별표4)까지`도 괄호가 온전하다.
    let plain = "시장은 별표1)부터 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.";
    assert_eq!(parens_args(plain).0.last().map(String::as_str), Some(FULL), "입력: {plain}");
    // 음성 대조 2: 인용 마침표가 있는 첫 문장 뒤 고아 사슬도 문장 경계가 살아 3문장·주체가 유지된다.
    let quoted_chain = "시장은 서류(별표 2)부터 「제2조. 이하 같다」에 따라 제출하여야 한다. 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다.";
    assert_eq!(sentences(quoted_chain).len(), 3, "입력: {quoted_chain}");
    assert_eq!(parens_args(quoted_chain).0, vec!["별표 2".to_string()], "입력: {quoted_chain}");
    assert_eq!(
        norms(quoted_chain).iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
        vec!["시장", "군수", "도지사"],
        "입력: {quoted_chain}"
    );
}

/// 적대 리뷰 validNB-2(7978689183): 머리명사 없는 `제N호)까지`·`제N)까지`·`N)까지` 고아가 문장 경계를
/// 넘어 앞 문장의 진짜 괄호 `)`를 목록 번호로 밀어내 문장을 병합하지 않는다. 양성: 2·3문장 사슬이
/// 각각 유지되고 주체가 남는다. 음성 대조: `가목3)까지` 사슬과 괄호 안 `제3호)까지`는 종전대로다.
#[test]
fn bracket_closed_sentence_end_keeps_subjects() {
    // 양성: 닫는 낫표·겹낫표 바로 뒤 공백으로 다음 문장이 오면 문장 경계다.
    for text in [
        "시장은 서류(별표 2)부터 「제출하여야 한다.」 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다.",
        "시장은 서류(별표 2)부터 『제출하여야 한다.』 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다.",
    ] {
        assert_eq!(sentences(text).len(), 3, "입력: {text}");
        assert_eq!(parens_args(text).0, vec!["별표 2".to_string()], "입력: {text}");
        assert_eq!(
            norms(text).iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
            vec!["시장", "군수", "도지사"],
            "입력: {text}"
        );
    }
    // 음성 대조 1: 인용 안 마침표는 경계가 아니어서 괄호가 온전하다.
    let quoted = "시장은 별표1)부터 「제2조. 이하 같다」에 따른 3)까지의 시설과 (구청장, 2)와 군수를 포함하고 별표4)까지의 자료를 점검하여야 한다.";
    assert_eq!(sentences(quoted).len(), 1, "입력: {quoted}");
    assert_eq!(
        parens_args(quoted).0.last().map(String::as_str),
        Some("구청장, 2)와 군수를 포함하고 별표4"),
        "입력: {quoted}"
    );
    // 음성 대조 2: 닫는 낫표 뒤에 조사가 붙으면(`」로 정한다`) 경계가 아니다.
    let amend = "시장은 서류(별표 2)부터 「제출하여야 한다.」로 정한다. 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다.";
    assert_eq!(sentences(amend).len(), 3, "입력: {amend}");
    assert_eq!(
        norms(amend).iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
        vec!["시장", "군수", "도지사"],
        "입력: {amend}"
    );
}

#[test]
fn headless_je_range_end_across_sentences_keeps_subjects() {
    let two = "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 제3)까지 보관하여야 한다.";
    assert_eq!(sentences(two).len(), 2, "입력: {two}");
    assert_eq!(parens_args(two).0, vec!["별표 2".to_string()], "입력: {two}");
    assert_eq!(norms(two), vec![t("OBL", "시장", "-"), t("OBL", "군수", "-")], "입력: {two}");
    for three in [
        "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 제3호)까지 보관하여야 한다. 도지사는 제4호)까지 보관하여야 한다.",
        "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 제3)까지 보관하여야 한다. 도지사는 제4)까지 보관하여야 한다.",
        "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 3)까지 보관하여야 한다. 도지사는 4)까지 보관하여야 한다.",
        "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 3호)까지 보관하여야 한다. 도지사는 4호)까지 보관하여야 한다.",
        "시장은 서류(별표 2)부터 제출하여야 한다.\r\n군수는 제3호)까지 보관하여야 한다.\r\n도지사는 제4호)까지 보관하여야 한다.",
    ] {
        assert_eq!(sentences(three).len(), 3, "입력: {three}");
        assert_eq!(parens_args(three).0, vec!["별표 2".to_string()], "입력: {three}");
        let ns = norms(three);
        assert_eq!(
            ns,
            vec![t("OBL", "시장", "-"), t("OBL", "군수", "-"), t("OBL", "도지사", "-")],
            "입력: {three} -> {ns:?}"
        );
    }
    // 음성 대조: 머리명사 있는 `가목3)까지` 사슬과 괄호 안 `제3호)까지`는 종전과 같다.
    let gamok = "시장은 서류(별표 2)부터 제출하여야 한다. 군수는 가목3)까지 보관하여야 한다. 도지사는 가목4)까지 보관하여야 한다.";
    assert_eq!(sentences(gamok).len(), 3, "입력: {gamok}");
    assert_eq!(parens_args(gamok).0, vec!["별표 2".to_string()], "입력: {gamok}");
    let inside = "시장(별표1)부터 제3호)까지의 시설을 포함한다)은 시설의 사용을 허가하여야 한다.";
    assert_eq!(
        parens_args(inside).0,
        vec!["별표1)부터 제3호)까지의 시설을 포함한다".to_string()],
        "입력: {inside}"
    );
}

/// 적대 검증 validNB-1(7995157037): 괄호 종결 문장 경계가 `.」`·`.』`만 처리해
/// `[한다.]`·`(한다.)`·중첩 `『「한다.」』`·`「한다」.` 꼴에서 뒤 문장 규범이 침묵 유실됐다.
/// 양성: 네 꼴 모두 2문장으로 갈리고 시장·군수 규범이 남는다. 음성 대조: 닫는 괄호 뒤
/// 조사 후속(`」로`)과 인용 안 마침표는 경계가 아니다.
#[test]
fn bracket_closed_sentence_end_all_closer_forms() {
    for text in [
        "시장은 [제출하여야 한다.] 군수는 보관하여야 한다.",
        "시장은 (제출하여야 한다.) 군수는 보관하여야 한다.",
        "시장은 『「제출하여야 한다.」』 군수는 보관하여야 한다.",
        "시장은 「제출하여야 한다」. 군수는 보관하여야 한다.",
    ] {
        assert_eq!(sentences(text).len(), 2, "입력: {text}");
        assert_eq!(
            norms(text).iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
            vec!["시장", "군수"],
            "입력: {text}"
        );
    }
    // 범위 앵커 사슬에서도 같은 경계가 살아 3문장·주체가 유지된다.
    let chain = "시장은 별표1)부터 [제출하여야 한다.] 군수는 별표 3)까지 보관하여야 한다. 도지사는 별표 4)까지 보관하여야 한다.";
    assert_eq!(sentences(chain).len(), 3, "입력: {chain}");
    assert_eq!(
        norms(chain).iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
        vec!["시장", "군수", "도지사"],
        "입력: {chain}"
    );
    // 음성 대조 1: 닫는 괄호 뒤에 조사가 붙으면 경계가 아니다.
    for text in [
        "시장은 「제출하여야 한다.」로 정한다. 군수는 보관하여야 한다.",
        "시장은 [제출하여야 한다.]로 정한다. 군수는 보관하여야 한다.",
        "시장은 (제출하여야 한다.)로 정한다. 군수는 보관하여야 한다.",
    ] {
        assert_eq!(sentences(text).len(), 2, "입력: {text}");
        assert_eq!(
            norms(text).iter().map(|n| n.1.as_str()).collect::<Vec<_>>(),
            vec!["시장", "군수"],
            "입력: {text}"
        );
    }
    // 음성 대조 2: 인용 안 마침표+조사는 종전대로 한 문장이다.
    let quoted = "시장은 「제2조. 이하 같다.」로 정한다.";
    assert_eq!(sentences(quoted).len(), 1, "입력: {quoted}");
}
