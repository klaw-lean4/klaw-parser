//! 목적어가 제 서술어에 붙는가.
//!
//! 읽기는 요소 수가 적을수록 싸서 `결과를 홈페이지를 통하여 공표하여야` 의 `결과를` 이 `통하여` 에 딸려 가고
//! `공표` 의 목적어가 비었다. 양성(되찾아야 하는 목적어)과 음성(옮기면 안 되는 목적어)을 함께 본다(INV-10).

use ksem_front::grammar::{compute_tags, no_object, NoObj};
use ksem_front::handle;
use serde_json::{json, Value};

fn clauses(t: &str) -> Vec<Value> {
    let r: Value =
        serde_json::from_str(&handle(&json!({"op": "text", "text": t}).to_string())).unwrap();
    r["out"].as_array().unwrap().clone()
}

/// 마지막 절 첫 읽기의 (목적어, 딸린 말). 참조 표지는 원문으로 푼다.
fn obj_args(t: &str) -> (String, Vec<String>) {
    let out = clauses(t);
    let c = out.last().unwrap();
    assert_eq!(c["ok"], true, "{t}: {c}");
    let refs: Vec<&str> = c["refs"].as_array().unwrap().iter().map(|r| r.as_str().unwrap()).collect();
    let s = |v: &Value| {
        refs.iter()
            .enumerate()
            .fold(v.as_str().unwrap_or("-").to_string(), |a, (k, r)| a.replace(&format!("⟦R{k}⟧"), r))
    };
    let ir = &c["ir"][0];
    (s(&ir["obj"]), ir["args"].as_array().unwrap().iter().map(s).collect())
}

fn check(cases: &[(&str, &str, &[&str])]) {
    for (t, obj, args) in cases {
        let (o, a) = obj_args(t);
        assert_eq!(o, *obj, "{t}: {a:?}");
        assert_eq!(a, *args, "{t}");
    }
}

/// 서술어 하나에 목적어가 둘 붙지 않는다.
#[test]
fn one_predicate_takes_one_object() {
    check(&[
        ("장관은 등록된 자료를 정보시스템을 통하여 공개하여야 한다.", "등록된 자료", &["정보시스템을 통하여"]),
        ("시장은 그 결과를 해당 사업을 수행한 자에게 통지하여야 한다.", "그 결과", &["DAT:해당 사업을 수행한 자"]),
        ("시장은 업무를 전문인력을 갖춘 기관에 위탁할 수 있다.", "업무", &["DAT:전문인력을 갖춘 기관"]),
    ]);
}

/// 목적어를 받지 않는 말(`지체 없이`·`이내에`·`안전하게`·`필요한`)은 목적어를 가져가지 않는다.
#[test]
fn stative_words_take_no_object() {
    check(&[
        ("시장은 그 결과를 지체 없이 장관에게 통보하여야 한다.", "그 결과", &["지체 없이", "DAT:장관"]),
        ("시장은 신청서를 10일 이내에 장관에게 제출하여야 한다.", "신청서", &["10일 이내에", "DAT:장관"]),
        ("시장은 결과를 신청을 받은 날부터 10일 이내에 통지하여야 한다.", "결과", &["신청을 받은 날부터 10일 이내에"]),
        ("시장은 개인정보를 안전하게 관리하여야 한다.", "개인정보", &["안전하게"]),
        ("시장은 필요한 비용을 예산의 범위에서 지원할 수 있다.", "필요한 비용", &["예산의 범위에서"]),
        ("시장은 그 결과를 영에 따라 공표하여야 한다.", "그 결과", &["영에 따라"]),
    ]);
}

/// 음성 대조: 제자리에 있는 목적어는 그대로 둔다.
#[test]
fn objects_already_in_place_stay() {
    check(&[
        (
            "시장은 1월 1일을 기준으로 타당성을 검토하여 개선 조치를 하여야 한다.",
            "개선 조치",
            &["1월 1일을 기준으로 타당성을 검토하여"],
        ),
        ("시장은 절차를 따라 업무를 처리하여야 한다.", "업무", &["절차를 따라"]),
        ("시장은 영업을 정지하기 전에 청문을 하여야 한다.", "청문", &["영업을 정지하기 전에"]),
        ("시장은 기준을 갖추었음을 증명하는 서류를 제출하여야 한다.", "기준을 갖추었음을 증명하는 서류", &[]),
        ("시장은 자료를 제출하게 할 수 있다.", "자료", &[]),
        ("시장은 허가, 신고, 등록을 취소할 수 있다.", "허가, 신고, 등록", &[]),
    ]);
    // 다른 읽기가 없으면 비용이 붙어도 실패하지 않는다.
    assert_eq!(clauses("시장은 이를 없는 것으로 본다.")[0]["ok"], true);
}

/// 쉼표가 붙은 이음 어미와 `-ㄴ` 관형형을 이름으로 읽지 않는다. 같은 글자로 끝나는 이름은 그대로 이름이다.
#[test]
fn verb_forms_are_not_nouns() {
    let tags = |w: &str| compute_tags(w).into_iter().map(|x| x.0).collect::<Vec<_>>();
    for w in ["작성하고,", "두며,", "하되", "두되,", "갖추고,", "알면서", "받거나,"] {
        assert_eq!(tags(w), ["CONVW"], "{w}");
    }
    for w in ["갖춘", "가진", "마친", "거친", "발생시킨", "잃어버린", "뺀"] {
        assert_eq!(tags(w), ["ADNW"], "{w}");
    }
    for w in ["신고,", "보고,", "광고,", "기관", "장관", "공단", "사건", "자료,"] {
        assert_eq!(tags(w), ["N"], "{w}");
    }
}

#[test]
fn no_object_list_does_not_cover_transitives() {
    for w in ["없이", "이내에", "안전하게", "필요한", "지정된", "속하는", "10일", "시설", "비율", "개발", "건물"] {
        assert!(no_object(w) == NoObj::Yes, "{w}");
    }
    for w in ["제출하게", "통하여", "거쳐", "위하여", "수행한", "갖춘", "받아", "포함하여", "할", "보일", "가질", "머물"] {
        assert!(no_object(w) == NoObj::No, "{w}");
    }
    assert!(no_object("따라") == NoObj::UnlessAdjacent);
}

/// 묶는 순서만 다른 같은 글이 후보 자리를 차지해 맞는 읽기가 밀려나지 않는다.
#[test]
fn same_text_groupings_do_not_crowd_out_readings() {
    let t = "위원회는 제3조 각 호의 사항을 결정하기 위하여 제4조에 따른 번호가 포함된 자료를 처리할 수 있다.";
    check(&[(t, "제3조 각 호의 사항을 결정하기 위하여 제4조에 따른 번호가 포함된 자료", &[])]);
}

/// 앞 절 주체의 동점 읽기가 묶음만 다르면 같은 주체로 보고 뒤 절에 넘긴다. 이름이 다르면 넘기지 않는다.
#[test]
fn grouping_ties_still_pass_the_topic_on() {
    let out = clauses("국가와 지방자치단체 및 학교의 장은 계획을 수립하여야 하며, 그 결과를 공표하여야 한다.");
    let subjects: std::collections::BTreeSet<&str> =
        out[0]["ir"].as_array().unwrap().iter().map(|i| i["subj"].as_str().unwrap()).collect();
    assert!(subjects.len() > 1, "동점 읽기가 있어야 하는 시험: {subjects:?}");
    assert_eq!(out[1]["ir"][0]["subj_from"], 0, "{}", out[1]);
}
