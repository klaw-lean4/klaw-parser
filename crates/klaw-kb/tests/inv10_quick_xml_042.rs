//! quick-xml 0.42 event/name API migration and XML boundary regression tests.
use klaw_kb::client::parse_lstrm_ai;

#[test]
fn inv10_xml_entities_positive_negative_pairs() {
    // 양성 대조: 텍스트 및 속성의 predefined entity가 정규화되어 결과에 보존된다.
    let valid = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 동음이의어존재여부="N" 비고="참고 &amp; 확인"><법령용어명>토지 &amp; 건물 &#x3C;대지&#x3E;</법령용어명></법령용어></LsTrmSearch>"#;
    let page = parse_lstrm_ai(valid).expect("valid escaped XML");
    assert_eq!(page.total, 1);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name, "토지 & 건물 <대지>");
    assert_eq!(page.items[0].note, "참고 & 확인");

    // 음성 대조: 잘못된 entity는 부분 성공으로 삼지 않는다.
    let invalid = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명>토지 &not-an-xml-entity;</법령용어명></법령용어></LsTrmSearch>"#;
    assert!(parse_lstrm_ai(invalid).is_err());
}
