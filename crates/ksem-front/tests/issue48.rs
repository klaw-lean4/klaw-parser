//! 이슈 #48: 괄호 내용을 기록 없이 지우지 않고 갈래와 위치를 붙여 `parens` 로 넘긴다.

use ksem_front::handle;
use serde_json::{json, Value};

fn text(t: &str) -> Vec<Value> {
    let r: Value = serde_json::from_str(&handle(&json!({"op": "text", "text": t}).to_string())).unwrap();
    r["out"].as_array().unwrap().clone()
}

fn item(t: &str) -> Value {
    let r: Value = serde_json::from_str(&handle(&json!({"op": "item", "text": t}).to_string())).unwrap();
    assert_eq!(r["ok"], true, "{t}: {r}");
    r["res"].clone()
}

/// (갈래, 내용) 목록. 위치가 글의 그 자리를 가리키는지도 본다.
fn parens(surface: &str, r: &Value) -> Vec<(String, String)> {
    let chars: Vec<char> = surface.chars().collect();
    let Some(list) = r["parens"].as_array() else { return vec![] };
    list.iter()
        .map(|p| {
            let (a, b) = (p["start"].as_u64().unwrap() as usize, p["end"].as_u64().unwrap() as usize);
            assert_eq!(chars[a].to_string(), p["open"].as_str().unwrap());
            assert_eq!(chars[a + 1..b - 1].iter().collect::<String>().trim(), p["text"].as_str().unwrap());
            let kinds: Vec<&str> = p["kinds"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
            (kinds.join("+"), p["text"].as_str().unwrap().to_string())
        })
        .collect()
}

fn one(t: &str) -> Value {
    let out = text(t);
    assert_eq!(out.len(), 1, "{t}: {out:?}");
    assert_eq!(out[0]["ok"], true, "{t}");
    out[0].clone()
}

#[test]
fn every_kind_is_recorded_with_position() {
    for (inside, kind) in [
        ("야외에 설치된 것에 한정한다", "limit"),
        ("야외에 설치된 것만 해당한다", "limit"),
        ("야외에 설치된 것은 제외한다. 이하 같다", "exclude"),
        ("야외에 설치된 것을 포함한다. 이하 이 조에서 같다", "include"),
        ("야외에 설치된 것을 말한다. 이하 같다", "define"),
        ("이하 \"야외시설\"이라 한다", "alias"),
        ("야외에 설치된 것으로 한정한다. 이하 \"야외시설\"이라 한다", "limit+alias"),
        ("施設", "other"),
    ] {
        let r = one(&format!("시장은 시설({inside})의 사용을 허가하여야 한다."));
        assert_eq!(parens(r["text"].as_str().unwrap(), &r), vec![(kind.to_string(), inside.to_string())]);
        assert_eq!((&r["ir"][0]["subj"], &r["ir"][0]["obj"]), (&json!("시장"), &json!("시설의 사용")), "{inside}");
    }
}

#[test]
fn exclusion_and_inclusion_survive_trailing_words() {
    let r = one("시장(군수를 포함하며, 구청장은 제외한다. 이하 같다)은 허가를 하여야 한다.");
    assert_eq!(r["paren_incl"], json!(["군수"]));
    assert_eq!(r["paren_excl"], json!(["구청장"]));
    assert_eq!(r["ir"][0]["subj"], "시장");
}

#[test]
fn square_notes_are_stripped_and_labels_kept() {
    let r = one("시장[특별자치시장(그 대리인은 제외한다)을 포함한다. 이하 같다]ㆍ군수ㆍ구청장은 시설의 사용을 허가하여야 한다.");
    assert_eq!(r["ir"][0]["subj"], "시장·군수·구청장");
    assert_eq!(
        parens(r["text"].as_str().unwrap(), &r),
        vec![
            ("include".into(), "특별자치시장(그 대리인은 제외한다)을 포함한다. 이하 같다".into()),
            ("exclude".into(), "그 대리인은 제외한다".into()),
        ]
    );
    // 표지로 쓴 대괄호는 글에 남기되 기록도 한다.
    let r = one("시장은 서식[별지 제2호서식]을 제출하여야 한다.");
    assert!(r["ir"][0]["obj"].as_str().unwrap().contains("별지"), "{r}");
    assert_eq!(parens(r["text"].as_str().unwrap(), &r), vec![("other".into(), "별지 제2호서식".into())]);
}

#[test]
fn quoted_law_names_do_not_split() {
    let r = one("시장은 「시설을 설치하며, 관리하는 법률」에 따라 허가를 하여야 한다.");
    assert_eq!(r["ir"][0]["subj"], "시장");
    assert_eq!(r["refs"], json!(["「시설을 설치하며, 관리하는 법률」"]));
}

#[test]
fn items_record_parens_of_every_sentence() {
    let s = "시설(야외에 설치된 것에 한정한다)을 신고할 것. 다만, 군수(그 대리인을 포함한다. 이하 같다)는 제외한다.";
    let r = item(s);
    assert_eq!(parens(s, &r).len(), 2, "{r}");
}

/// 음성 대조: 괄호가 없으면 칸을 만들지 않고, 짝 없는 괄호는 기록하지 않는다.
#[test]
fn no_brackets_no_field() {
    assert!(one("시장은 허가를 하여야 한다.").get("parens").is_none());
    for r in text("시장(특별자치시장을 포함한다. 군수는 허가를 하여야 한다.") {
        assert!(r.get("parens").is_none(), "{r}");
    }
}

/// 연결 어미와 쉼표 사이에 낀 괄호는 앞 절에 남는다.
#[test]
fn paren_between_connective_and_comma_stays_with_clause() {
    let out = text("시장은 허가를 하여야 하며(군수의 경우만 해당한다), 구청장은 신고를 하여야 한다.");
    assert_eq!(out.len(), 2);
    assert_eq!((&out[0]["mod"], &out[0]["ir"][0]["subj"]), (&json!("OBL"), &json!("시장")));
    assert_eq!(
        parens(out[0]["text"].as_str().unwrap(), &out[0]),
        vec![("limit".into(), "군수의 경우만 해당한다".into())]
    );
    assert!(out[1].get("parens").is_none());
}

/// 겹쳐 쓴 목록 번호(`라목(1)(나)3)`)는 괄호로 싼 번호만 짝이 된다.
#[test]
fn stacked_list_numbers_pair_only_their_own() {
    let r = one("시장은 별표 1 제2호라목(1)(나)3)에 따른 시설(별표 2 제1호가목1)부터 3)까지의 시설은 제외한다)을 신고하여야 한다.");
    let got = parens(r["text"].as_str().unwrap(), &r);
    let want = [("other", "1"), ("other", "나"), ("exclude", "별표 2 제1호가목1)부터 3)까지의 시설은 제외한다")];
    assert_eq!(got, want.map(|(k, t)| (k.to_string(), t.to_string())));
}
