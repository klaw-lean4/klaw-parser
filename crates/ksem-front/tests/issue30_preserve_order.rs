use serde_json::{Map, Value};

/// INV-06 / INV-10 (#30): `ksem-front` 단독 `-p ksem-front` 빌드·테스트와 `--workspace` 빌드·테스트에서
/// `serde_json` 의 `preserve_order` 피처가 일원화되어 삽입 순서가 바이트 단위로 동일하게 유지됨을 검증한다.
#[test]
fn ksem_front_standalone_preserves_serde_json_insertion_order() {
    let raw = r#"{"z_clause":1,"a_clause":2,"m_clause":3}"#;
    let parsed: Value = serde_json::from_str(raw).expect("valid json");
    let keys: Vec<&str> = parsed
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["z_clause", "a_clause", "m_clause"]);

    let mut map = Map::new();
    map.insert("z_clause".to_string(), Value::from(1));
    map.insert("a_clause".to_string(), Value::from(2));
    map.insert("m_clause".to_string(), Value::from(3));
    assert_eq!(
        serde_json::to_string(&Value::Object(map)).expect("serialize"),
        raw
    );
}
