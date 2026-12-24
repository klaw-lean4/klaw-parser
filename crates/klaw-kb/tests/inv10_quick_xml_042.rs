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
fn inv10_xml_cdata_after_root_fails_closed() {
    // 양성 대조: 루트 내부 필드의 CDATA 는 기존처럼 텍스트로 보존된다.
    let valid = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명><![CDATA[토지 & 건물]]></법령용어명></법령용어></LsTrmSearch>"#;
    let page = parse_lstrm_ai(valid).expect("루트 내부 CDATA 는 허용");
    assert_eq!(page.total, 1);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name, "토지 & 건물");

    // 음성 대조 1: 루트가 닫힌 뒤의 CDATA 는 내용 여부·공백 여부와 무관하게 침묵 수용하지 않는다.
    for bad in [
        r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명>용어</법령용어명></법령용어></LsTrmSearch><![CDATA[루트 뒤 몰래 붙은 CDATA]]>"#,
        r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명>용어</법령용어명></법령용어></LsTrmSearch><![CDATA[   ]]>"#,
    ] {
        let err = parse_lstrm_ai(bad).expect_err("루트 뒤 CDATA 는 Err 여야 함");
        assert!(err.contains("CDATA"), "unexpected error: {err}");
    }

    // 음성 대조 2 (기존 동작 대조): 루트 뒤 본문 텍스트·참조도 동일하게 Err 로 닫힌다.
    let trailing_text = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명>용어</법령용어명></법령용어></LsTrmSearch>루트 뒤 텍스트"#;
    assert!(parse_lstrm_ai(trailing_text).is_err());
    let trailing_ref = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명>용어</법령용어명></법령용어></LsTrmSearch>&amp;"#;
    assert!(parse_lstrm_ai(trailing_ref).is_err());

    // 양성 대조 2: 루트 뒤 주석·공백만 있는 정상 XML Misc 는 계속 허용된다.
    let trailing_comment = r#"<LsTrmSearch><검색결과개수>1</검색결과개수><법령용어><법령용어명>용어</법령용어명></법령용어></LsTrmSearch>  <!-- ok -->"#;
    assert!(parse_lstrm_ai(trailing_comment).is_ok());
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

#[test]
fn inv10_import_snap_fails_closed_on_malformed_xml_without_clobbering_cache() {
    use klaw_kb::import_snap::import_snapshot_to_cache;
    use klaw_kb::store::KbStore;
    use std::fs;

    let root = std::env::temp_dir().join(format!("klaw_kb_inv10_snap42_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let snap_ok = root.join("snap_ok");
    let cache = root.join("cache");

    for sub in [
        "lstrmAI/list",
        "lstrm/body",
        "dlytrm/list",
        "lstrmRlt/body",
        "dlytrmRlt/body",
        "lstrmRltJo/body",
    ] {
        fs::create_dir_all(snap_ok.join(sub)).unwrap();
    }

    // 양성 대조: 정상 2개 용어 페이지 + 0건 정상 봉투 + 비한글 사전 항목 + 기록 중인 .part/.tmp 무시
    fs::write(
        snap_ok.join("lstrmAI/list/page_00001.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>2</검색결과개수><법령용어 id="1"><법령용어명>첫째용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어><법령용어 id="2"><법령용어명>둘째용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    fs::write(
        snap_ok.join("lstrm/body/latin_only.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmService><법령용어일련번호>9</법령용어일련번호><법령용어명_한글>FTA</법령용어명_한글></LsTrmService>"#,
    )
    .unwrap();
    fs::write(
        snap_ok.join("dlytrm/list/empty_ok.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><DlytrmSearch><검색결과개수>0</검색결과개수></DlytrmSearch>"#,
    )
    .unwrap();
    fs::write(
        snap_ok.join("lstrmRlt/body/empty_ok.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><LstrmRltService/>"#,
    )
    .unwrap();
    fs::write(snap_ok.join("lstrmAI/list/inflight.xml.part"), b"<broken").unwrap();
    fs::write(snap_ok.join("lstrmAI/list/inflight.xml.tmp"), b"<broken").unwrap();

    let rep = import_snapshot_to_cache(&snap_ok, &cache, 2, 0).expect("정상 스냅샷 적재 성공");
    assert_eq!(rep.legal_terms, 2);
    assert_eq!(rep.daily_terms, 0);
    assert_eq!(rep.lstrm_relations, 0);
    let store = KbStore::open(&cache).unwrap();
    let (before_terms, _) = store.verify_and_read_for_gate().unwrap();
    assert_eq!(before_terms.len(), 2);

    // 음성 대조 1 (Hanbin5 재현 케이스): 2개 용어 페이지 중 속성 1건이 중복/오류일 때
    // 종료 코드 0으로 파일 전체를 버리지 않고 즉시 Err로 실패하며, 기존 유효 캐시를 덮어쓰지 않는다.
    let snap_bad_attr = root.join("snap_bad_attr");
    fs::create_dir_all(snap_bad_attr.join("lstrmAI/list")).unwrap();
    fs::write(
        snap_bad_attr.join("lstrmAI/list/page_00001.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>2</검색결과개수><법령용어 id="1" 비고="첫째" 비고="둘째"><법령용어명>첫째용어</법령용어명></법령용어><법령용어 id="2"><법령용어명>둘째용어</법령용어명></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    let err = import_snapshot_to_cache(&snap_bad_attr, &cache, 2, 0)
        .expect_err("잘못된 속성이 있는 스냅샷 페이지를 침묵 건너뛰면 안 됨");
    assert!(
        err.contains("page_00001.xml") && err.contains("XML 속성 파싱 실패"),
        "unexpected error: {err}"
    );
    let (after_terms, _) = store
        .verify_and_read_for_gate()
        .expect("실패한 import-snap 이 기존 캐시나 manifest 를 훼손하면 안 됨");
    assert_eq!(after_terms.len(), 2);

    // 음성 대조 2: 나머지 5개 타깃 디렉터리의 손상 XML 도 모두 fail-closed 로 거부된다.
    let target_cases = [
        (
            "lstrm/body",
            "bad_dict.xml",
            r#"<LsTrmService><법령용어일련번호 비고="A &bogus; B">100</법령용어일련번호><법령용어명_한글>사전용어</법령용어명_한글></LsTrmService>"#,
        ),
        (
            "dlytrm/list",
            "bad_dly.xml",
            r#"<DlytrmSearch><일상용어 id="1" id="2"><일상용어명>일상</일상용어명></일상용어></DlytrmSearch>"#,
        ),
        (
            "lstrmRlt/body",
            "bad_lrlt.xml",
            r#"<LstrmRltService><법령용어><법령용어명>법령</법령용어명><연계용어 비고="&bogus;"><일상용어명>일상</일상용어명></연계용어></법령용어></LstrmRltService>"#,
        ),
        (
            "dlytrmRlt/body",
            "bad_drlt.xml",
            r#"<DlytrmRltService><일상용어><일상용어명>일상</일상용어명><연계용어 id=1><법령용어명>법령</법령용어명></연계용어></일상용어></DlytrmRltService>"#,
        ),
        (
            "lstrmRltJo/body",
            "bad_jo.xml",
            r#"<LstrmRltJoService><법령용어><법령용어명>법령</법령용어명><연계법령><법령명>민법</법령명><조번호>1</조번호></법령용어>"#,
        ),
    ];
    for (idx, (sub, fname, payload)) in target_cases.iter().enumerate() {
        let sdir = root.join(format!("snap_target_{idx}"));
        fs::create_dir_all(sdir.join(sub)).unwrap();
        fs::write(sdir.join(sub).join(fname), payload).unwrap();
        let e = import_snapshot_to_cache(&sdir, &cache, 2, 0)
            .expect_err("손상된 스냅샷 XML 은 모든 타깃에서 거부되어야 함");
        assert!(e.contains(fname), "{sub}/{fname} 경로 누락: {e}");
    }

    // 음성 대조 3: 다중 워커(jobs=1 vs jobs=4)에서도 복수 오류 파일 중 사전순 첫 파일 오류를 결정적으로 반환한다.
    // 파일을 역순으로 생성해 파일시스템 inode 순서가 사전순과 어긋나는 경우(collect_settled_xmls 의
    // 처리 순서는 inode 순)에도 결과가 사전순 최소 경로로 수렴함을 고정한다.
    let corrupt_page = r#"<LsTrmAISearch><법령용어 id="1" id="2"><법령용어명>깨짐</법령용어명></법령용어></LsTrmAISearch>"#;
    let snap_multi = root.join("snap_multi");
    fs::create_dir_all(snap_multi.join("lstrmAI/list")).unwrap();
    for i in (1..=8).rev() {
        fs::write(
            snap_multi.join(format!("lstrmAI/list/page_{i:05}.xml")),
            corrupt_page,
        )
        .unwrap();
    }
    let err_j1 = import_snapshot_to_cache(&snap_multi, &cache, 1, 0).unwrap_err();
    let err_j2 = import_snapshot_to_cache(&snap_multi, &cache, 2, 0).unwrap_err();
    let err_j4 = import_snapshot_to_cache(&snap_multi, &cache, 4, 0).unwrap_err();
    assert!(err_j1.contains("page_00001.xml"), "unexpected j1: {err_j1}");
    assert_eq!(
        err_j1, err_j2,
        "워커 수에 따라 오류 파일이 흔들리면 안 됨 (j2)"
    );
    assert_eq!(
        err_j1, err_j4,
        "워커 수에 따라 오류 파일이 흔들리면 안 됨 (j4)"
    );

    // 음성 대조 3b: 파일 수가 청크(64)를 넘어 복수 워커가 각자 오류를 내는 경우에도
    // 워커 병합 결과가 사전순 최소 경로(page_00001.xml)로 수렴한다.
    let snap_many = root.join("snap_many");
    fs::create_dir_all(snap_many.join("lstrmAI/list")).unwrap();
    for i in (1..=130).rev() {
        fs::write(
            snap_many.join(format!("lstrmAI/list/page_{i:05}.xml")),
            corrupt_page,
        )
        .unwrap();
    }
    let err_many_j1 = import_snapshot_to_cache(&snap_many, &cache, 1, 0).unwrap_err();
    let err_many_j4 = import_snapshot_to_cache(&snap_many, &cache, 4, 0).unwrap_err();
    assert!(
        err_many_j1.contains("page_00001.xml"),
        "unexpected many j1: {err_many_j1}"
    );
    assert_eq!(
        err_many_j1, err_many_j4,
        "복수 워커 병합에서도 사전순 첫 오류여야 함"
    );

    // 음성 대조 4: 타깃 디렉터리 자리에 일반 파일이 있으면 빈 디렉터리로 오인하지 않고 거부한다.
    let snap_not_dir = root.join("snap_not_dir");
    fs::create_dir_all(snap_not_dir.join("lstrmAI")).unwrap();
    fs::write(snap_not_dir.join("lstrmAI/list"), b"not-a-dir").unwrap();
    let err_nd = import_snapshot_to_cache(&snap_not_dir, &cache, 1, 0).unwrap_err();
    assert!(err_nd.contains("디렉터리가 아닙니다"), "unexpected: {err_nd}");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn inv10_import_snap_follows_xml_symlinks_dedups_targets_and_fails_closed_on_broken_or_loop_links() {
    use klaw_kb::import_snap::import_snapshot_to_cache;
    use klaw_kb::store::KbStore;
    use std::fs;
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!(
        "klaw_kb_inv10_symlink_snap42_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let ext = root.join("external_store");
    let nested_dir = ext.join("nested_dir");
    let snap_pos = root.join("snap_pos");
    let cache = root.join("cache");
    fs::create_dir_all(&nested_dir).unwrap();
    fs::create_dir_all(snap_pos.join("lstrmAI/list")).unwrap();

    let real_xml = snap_pos.join("lstrmAI/list/01_real.xml");
    fs::write(
        &real_xml,
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="1"><법령용어명>실파일용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();

    let ext_xml = ext.join("target_term.xml");
    fs::write(
        &ext_xml,
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="2"><법령용어명>외부심볼릭용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    symlink(&ext_xml, snap_pos.join("lstrmAI/list/02_sym_valid.xml")).unwrap();

    let ext_noext = ext.join("raw_xml_payload_blob");
    fs::write(
        &ext_noext,
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="3"><법령용어명>무확장자타깃용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    symlink(&ext_noext, snap_pos.join("lstrmAI/list/03_sym_noext.xml")).unwrap();

    // 동일 타깃 중복 링크 2건: canonical target dedup 정책에 의해 lstrm_ai_pages 는 5가 아니라 정확히 3이어야 한다.
    symlink(&real_xml, snap_pos.join("lstrmAI/list/04_dup_of_real.xml")).unwrap();
    symlink(&ext_xml, snap_pos.join("lstrmAI/list/05_dup_of_ext.xml")).unwrap();

    // 비-.xml 링크는 타깃이 유효 XML 이어도 수집하지 않아야 한다.
    let txt_target = ext.join("unlinked_extra.xml");
    fs::write(
        &txt_target,
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="99"><법령용어명>텍스트링크제외용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    symlink(&txt_target, snap_pos.join("lstrmAI/list/06_note.txt")).unwrap();

    // 디렉터리 심볼릭 링크(`.xml` 이름 포함) 및 자기 자신 디렉터리 링크는 재귀 진입하지 않아야 한다.
    fs::write(
        nested_dir.join("nested_inside.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="98"><법령용어명>하위디렉터리미진입용어</법령용어명><동음이의어존재여부>N</동음이의어존재여부></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    symlink(&nested_dir, snap_pos.join("lstrmAI/list/07_dir_link.xml")).unwrap();
    symlink(
        snap_pos.join("lstrmAI/list"),
        snap_pos.join("lstrmAI/list/sub_cycle_dir"),
    )
    .unwrap();

    let rep = import_snapshot_to_cache(&snap_pos, &cache, 2, 0)
        .expect("유효 심볼릭 링크 스냅샷 적재 성공");
    assert_eq!(
        rep.lstrm_ai_pages, 3,
        "동일 타깃 중복 링크는 canonical target dedup 으로 1회만 집계되어야 함"
    );
    assert_eq!(rep.legal_terms, 3);

    let store = KbStore::open(&cache).unwrap();
    let (seeded_terms, _) = store.verify_and_read_for_gate().unwrap();
    let names: Vec<&str> = seeded_terms.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["실파일용어", "외부심볼릭용어", "무확장자타깃용어"]
    );

    // 음성 대조 A: 깨진(dangling) `.xml` 심볼릭 링크 -> 경로 명시 fail-closed Err.
    let snap_dangling = root.join("snap_dangling");
    fs::create_dir_all(snap_dangling.join("lstrmAI/list")).unwrap();
    fs::write(
        snap_dangling.join("lstrmAI/list/good.xml"),
        r#"<?xml version="1.0" encoding="UTF-8"?><LsTrmAISearch><검색결과개수>1</검색결과개수><법령용어 id="1"><법령용어명>정상용어</법령용어명></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    symlink(
        ext.join("missing_target.xml"),
        snap_dangling.join("lstrmAI/list/dangling_broken.xml"),
    )
    .unwrap();
    let err_dangling = import_snapshot_to_cache(&snap_dangling, &cache, 2, 0)
        .expect_err("깨진 심볼릭 링크 .xml 은 침묵 스킵 없이 실패해야 함");
    assert!(
        err_dangling.contains("dangling_broken.xml"),
        "깨진 링크 경로가 오류에 포함되어야 함: {err_dangling}"
    );

    // 음성 대조 B: 순환(loop) `.xml` 심볼릭 링크(A -> B -> A) -> 무한 루프 없이 경로 명시 Err.
    let snap_loop = root.join("snap_loop");
    fs::create_dir_all(snap_loop.join("lstrmAI/list")).unwrap();
    let loop_a = snap_loop.join("lstrmAI/list/loop_a.xml");
    let loop_b = snap_loop.join("lstrmAI/list/loop_b.xml");
    symlink(&loop_b, &loop_a).unwrap();
    symlink(&loop_a, &loop_b).unwrap();
    let err_loop = import_snapshot_to_cache(&snap_loop, &cache, 2, 0)
        .expect_err("순환 심볼릭 링크 .xml 은 fail-closed Err 여야 함");
    assert!(
        err_loop.contains("loop_a.xml") || err_loop.contains("loop_b.xml"),
        "순환 링크 경로가 오류에 포함되어야 함: {err_loop}"
    );

    // 음성 대조 C: 심볼릭 링크 뒤의 손상 XML -> 링크 경로와 파싱 오류 반환.
    let snap_bad_target = root.join("snap_bad_target");
    fs::create_dir_all(snap_bad_target.join("lstrmAI/list")).unwrap();
    let corrupt_ext = ext.join("corrupt_target.xml");
    fs::write(
        &corrupt_ext,
        r#"<LsTrmAISearch><법령용어 id="1" 비고="첫째" 비고="둘째"><법령용어명>손상</법령용어명></법령용어></LsTrmAISearch>"#,
    )
    .unwrap();
    symlink(
        &corrupt_ext,
        snap_bad_target.join("lstrmAI/list/corrupt_link.xml"),
    )
    .unwrap();
    let err_bad_target = import_snapshot_to_cache(&snap_bad_target, &cache, 2, 0)
        .expect_err("심볼릭 링크 뒤 손상 XML 도 fail-closed Err 여야 함");
    assert!(
        err_bad_target.contains("corrupt_link.xml")
            && err_bad_target.contains("XML 속성 파싱 실패"),
        "unexpected bad-target symlink error: {err_bad_target}"
    );

    // 음성 대조 D: 타깃 디렉터리 자체가 깨진 심볼릭 링크 -> fail-closed Err.
    let snap_bad_dir_link = root.join("snap_bad_dir_link");
    fs::create_dir_all(snap_bad_dir_link.join("lstrmAI")).unwrap();
    symlink(
        ext.join("nonexistent_dir"),
        snap_bad_dir_link.join("lstrmAI/list"),
    )
    .unwrap();
    let err_bad_dir = import_snapshot_to_cache(&snap_bad_dir_link, &cache, 1, 0)
        .expect_err("깨진 디렉터리 심볼릭 링크도 fail-closed Err 여야 함");
    assert!(
        err_bad_dir.contains("lstrmAI/list"),
        "unexpected broken dir symlink error: {err_bad_dir}"
    );

    let (after_terms, _) = store.verify_and_read_for_gate().unwrap();
    assert_eq!(after_terms, seeded_terms);

    let _ = fs::remove_dir_all(&root);
}
