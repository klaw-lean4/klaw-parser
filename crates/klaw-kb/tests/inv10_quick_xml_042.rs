//! quick-xml 0.42 event/name API migration and XML boundary regression tests.
use klaw_kb::client::{parse_article_relations, parse_lstrm_ai, parse_term_relations};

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

#[test]
fn inv10_nested_xml_entities_preserve_adjacent_text_without_spurious_spaces() {
    // 양성 대조 1 (parse_term_relations 중첩 경로):
    // 부모(<법령용어>)/자식(<연계용어>) 양쪽의 무공백 엔티티·문자참조·CDATA 경계에 공백이 삽입되지 않고,
    // 엔티티 주변 실제 공백은 그대로 보존된다.
    let valid_term_rel = r#"<LstrmRltService>
        <검색결과개수>1</검색결과개수>
        <법령용어>
            <법령용어명>토지&amp;건물</법령용어명>
            <연계용어>
                <연계용어ID>101</연계용어ID>
                <일상용어명>A&lt;B<![CDATA[&]]>C&#38;D</일상용어명>
                <용어관계코드>140301</용어관계코드>
                <용어관계명>동의어 &amp; 유사어</용어관계명>
            </연계용어>
        </법령용어>
    </LstrmRltService>"#;
    let term_page =
        parse_term_relations(valid_term_rel, "lstrmRlt", "기본값").expect("valid nested term rel");
    assert_eq!(term_page.total, 1);
    assert_eq!(term_page.items.len(), 1);
    assert_eq!(term_page.items[0].legal_term, "토지&건물");
    assert_eq!(term_page.items[0].daily_term, "A<B&C&D");
    assert_eq!(term_page.items[0].rel_name, "동의어 & 유사어");

    // 양성 대조 2 (parse_article_relations 중첩 경로):
    // 부모 <법령용어명>과 자식 <법령명>/<조문내용> 모두 엔티티 경계 공백 왜곡 없이 복원된다.
    let valid_art_rel = r#"<LstrmRltJoService>
        <검색결과개수>1</검색결과개수>
        <법령용어>
            <법령용어명>연구&amp;개발</법령용어명>
            <연계조문>
                <법령ID>001234</법령ID>
                <법령명>과학기술&#x26;정보통신법</법령명>
                <조문번호>2</조문번호>
                <조문내용>&quot;연구&amp;개발&quot;이란 A&lt;B를 말한다.</조문내용>
            </연계조문>
        </법령용어>
    </LstrmRltJoService>"#;
    let art_page = parse_article_relations(valid_art_rel, "lstrmRltJo", "기본값")
        .expect("valid nested article rel");
    assert_eq!(art_page.total, 1);
    assert_eq!(art_page.items.len(), 1);
    assert_eq!(art_page.items[0].term, "연구&개발");
    assert_eq!(art_page.items[0].law_name, "과학기술&정보통신법");
    assert_eq!(art_page.items[0].content, "\"연구&개발\"이란 A<B를 말한다.");

    // 음성 대조 (중첩 경로): 부모 또는 자식에 알 수 없는 엔티티가 있으면 부분 채택하지 않고 Err 반환.
    let invalid_term_rel = r#"<LstrmRltService>
        <검색결과개수>1</검색결과개수>
        <법령용어>
            <법령용어명>토지&amp;건물</법령용어명>
            <연계용어>
                <일상용어명>A&bogusEntity;B</일상용어명>
            </연계용어>
        </법령용어>
    </LstrmRltService>"#;
    assert!(parse_term_relations(invalid_term_rel, "lstrmRlt", "기본값").is_err());

    let invalid_art_rel = r#"<LstrmRltJoService>
        <검색결과개수>1</검색결과개수>
        <법령용어>
            <법령용어명>연구&bogusEntity;개발</법령용어명>
            <연계조문>
                <법령명>과학기술법</법령명>
                <조문번호>2</조문번호>
            </연계조문>
        </법령용어>
    </LstrmRltJoService>"#;
    assert!(parse_article_relations(invalid_art_rel, "lstrmRltJo", "기본값").is_err());
}

#[test]
fn inv10_nested_xml_mixed_content_preserves_field_text() {
    // 양성 대조: 필드 안에 자식 요소가 섞인 혼합 콘텐츠에서도 바깥 필드 텍스트가
    // 유실되지 않고 문서 순서대로 이어진다 (부모/자식/깊은 중첩/같은 이름 중첩).
    let parent_mixed = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>가<내부>나</내부>다</법령용어명><연계용어><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    let page = parse_term_relations(parent_mixed, "lstrmRlt", "기본값").expect("parent mixed");
    assert_eq!(page.items[0].legal_term, "가나다");
    assert_eq!(page.items[0].daily_term, "일상");

    let child_mixed = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>법령</법령용어명><연계용어><일상용어명>가&amp;<내부>나</내부>다</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    let page = parse_term_relations(child_mixed, "lstrmRlt", "기본값").expect("child mixed");
    assert_eq!(page.items[0].daily_term, "가&나다");

    let deep_mixed = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>가<내부>나<심층>다</심층>라</내부>마</법령용어명><연계용어><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    let page = parse_term_relations(deep_mixed, "lstrmRlt", "기본값").expect("deep mixed");
    assert_eq!(page.items[0].legal_term, "가나다라마");

    let same_name = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>가<법령용어명>나</법령용어명>다</법령용어명><연계용어><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    let page = parse_term_relations(same_name, "lstrmRlt", "기본값").expect("same-name mixed");
    assert_eq!(page.items[0].legal_term, "가나다");

    let article_mixed = r#"<LstrmRltJoService><검색결과개수>1</검색결과개수><법령용어><법령용어명>용어</법령용어명><연계조문><법령명>법</법령명><조문번호>2</조문번호><조문내용>가<내부>나</내부>다</조문내용></연계조문></법령용어></LstrmRltJoService>"#;
    let page =
        parse_article_relations(article_mixed, "lstrmRltJo", "기본값").expect("article mixed");
    assert_eq!(page.items[0].content, "가나다");

    // 음성 대조: 자식 요소 안의 알 수 없는 엔티티는 부분 채택하지 않고 Err 반환.
    let invalid = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>가<내부>&bogusEntity;</내부>다</법령용어명><연계용어><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    assert!(parse_term_relations(invalid, "lstrmRlt", "기본값").is_err());
}

#[test]
fn inv10_xml_attribute_entity_errors_fail_closed() {
    // 양성 대조: 중첩 파서 속성의 predefined entity도 정규화되어 보존된다.
    let valid_nested_attr = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>토지</법령용어명><연계용어 연계용어ID="101" 비고="참고 &amp; 확인"><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    let page = parse_term_relations(valid_nested_attr, "lstrmRlt", "기본값")
        .expect("valid nested attribute entity");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].note, "참고 & 확인");

    // 음성 대조(주 파서): 속성값의 알 수 없는 엔티티·잘못된 문자 참조·생 `&`를 빈 값으로
    // 삼키지 않고 Err로 실패한다(요소 텍스트와 같은 fail-closed 계약).
    let main_named =
        r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고="참고 &bogus; 확인"><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    assert!(parse_lstrm_ai(main_named).is_err());
    let main_charref =
        r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고="가&#xZZ;나"><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    assert!(parse_lstrm_ai(main_charref).is_err());
    let main_bare_amp =
        r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고="A & B"><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    assert!(parse_lstrm_ai(main_bare_amp).is_err());
    let main_empty_field =
        r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명 value="A &bogus; B"/></법령용어></LsTrmSearch>"#;
    assert!(parse_lstrm_ai(main_empty_field).is_err());

    // 음성 대조(중첩 파서): 부모·자식·자기 닫힘 필드·조문 중첩의 속성 오류도 모두 Err.
    let nested_parent = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어 비고="부모 &bogus; 값"><법령용어명>토지</법령용어명><연계용어><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    assert!(parse_term_relations(nested_parent, "lstrmRlt", "기본값").is_err());
    let nested_child = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>토지</법령용어명><연계용어 연계용어ID="101" 비고="참고 &bogus; 확인"><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    assert!(parse_term_relations(nested_child, "lstrmRlt", "기본값").is_err());
    let nested_empty_field = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>토지</법령용어명><연계용어><일상용어명 value="A &bogus; B"/></연계용어></법령용어></LstrmRltService>"#;
    assert!(parse_term_relations(nested_empty_field, "lstrmRlt", "기본값").is_err());
    let nested_article = r#"<LstrmRltJoService><검색결과개수>1</검색결과개수><법령용어><법령용어명>연구</법령용어명><연계조문 비고="참고 &bogus; 확인"><법령명>과학기술법</법령명><조문번호>2</조문번호><조문내용>내용</조문내용></연계조문></법령용어></LstrmRltJoService>"#;
    assert!(parse_article_relations(nested_article, "lstrmRltJo", "기본값").is_err());
}

#[test]
fn inv10_xml_attribute_parse_errors_fail_closed() {
    // 양성 대조: 정상 단일 속성과 서로 다른 복수 속성은 그대로 보존된다.
    let single = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고="유일"><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    let page = parse_lstrm_ai(single).expect("valid single attribute");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].note, "유일");
    let distinct = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 동음이의어존재여부="N" 비고="참고"><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    let page = parse_lstrm_ai(distinct).expect("valid distinct attributes");
    assert_eq!(page.items[0].note, "참고");

    // 음성 대조(주 파서): 중복 속성은 첫 값만 남기고 침묵 유실하지 않고 Err로 실패한다.
    let dup = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고="첫째" 비고="둘째"><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    let err = parse_lstrm_ai(dup).expect_err("duplicate attribute must fail closed");
    assert!(
        err.contains("XML 속성 파싱 실패"),
        "unexpected error: {err}"
    );

    // 음성 대조(다른 속성 오류 종류): 따옴표 없는 값과 = 없는 속성도 삼키지 않는다.
    let unquoted = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고=값><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    let err = parse_lstrm_ai(unquoted).expect_err("unquoted attribute value must fail closed");
    assert!(
        err.contains("XML 속성 파싱 실패"),
        "unexpected error: {err}"
    );
    let no_eq = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어 법령용어ID="42" 비고><법령용어명>토지</법령용어명></법령용어></LsTrmSearch>"#;
    let err = parse_lstrm_ai(no_eq).expect_err("attribute without = must fail closed");
    assert!(
        err.contains("XML 속성 파싱 실패"),
        "unexpected error: {err}"
    );

    // 음성 대조(중첩 파서): 자식 요소의 중복 속성도 Err로 전파된다.
    let nested_dup = r#"<LstrmRltService><검색결과개수>1</검색결과개수><법령용어><법령용어명>토지</법령용어명><연계용어 연계용어ID="101" 비고="첫째" 비고="둘째"><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#;
    let err = parse_term_relations(nested_dup, "lstrmRlt", "기본값")
        .expect_err("nested duplicate attribute must fail closed");
    assert!(
        err.contains("XML 속성 파싱 실패"),
        "unexpected error: {err}"
    );
}
