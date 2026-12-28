//! fancy-regex 0.21 capture API migration regression tests.
use ksem_front::py::{re, search, sub_fn};

#[test]
fn inv10_capture_and_substitution_positive_negative_pairs() {
    // 양성 대조: 이름 캡처를 읽고 치환 결과가 보존된다.
    let rx = re(r"(?P<label>[a-z]+)-(?P<number>\d+)");
    let captures = search(&rx, "item-42").expect("expected capture");
    assert_eq!(captures.name("label").unwrap().as_str(), "item");
    assert_eq!(captures.name("number").unwrap().as_str(), "42");
    assert_eq!(
        sub_fn(&rx, "item-42", 0, |c| {
            format!("{}:[{}]", c.name("label").unwrap().as_str(), c.name("number").unwrap().as_str())
        }),
        "item:[42]"
    );

    // 음성 대조: 불일치 입력은 캡처가 없고 치환 없이 원문을 보존한다.
    assert!(search(&rx, "no numeric suffix").is_none());
    assert_eq!(sub_fn(&rx, "no numeric suffix", 0, |_| "unexpected".into()), "no numeric suffix");
}
