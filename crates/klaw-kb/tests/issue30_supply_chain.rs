use serde_json::{Map, Value};
use std::path::Path;

/// INV-06 / INV-10 (#30): `klaw-kb` 단독 `-p klaw-kb` 빌드·테스트와 `--workspace` 빌드·테스트에서
/// `serde_json` 의 `preserve_order` 피처가 일원화되어 삽입 순서가 동일하게 보존됨을 검증한다.
/// (수정 전에는 `-p klaw-kb` 단독 빌드 시 `BTreeMap` 사전순 정렬 `{"a_second":2,"m_third":3,"z_first":1}` 로 갈라졌음.)
#[test]
fn serde_json_preserve_order_matches_workspace_in_standalone_build() {
    let raw = r#"{"z_first":1,"a_second":2,"m_third":3}"#;
    let parsed: Value = serde_json::from_str(raw).expect("valid json");
    let keys: Vec<&str> = parsed
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["z_first", "a_second", "m_third"]);

    let mut map = Map::new();
    map.insert("z_first".to_string(), Value::from(1));
    map.insert("a_second".to_string(), Value::from(2));
    map.insert("m_third".to_string(), Value::from(3));
    let out = serde_json::to_string(&Value::Object(map)).expect("serialize");
    assert_eq!(out, raw);
}

/// INV-08 / INV-10 (#30): 워크스페이스 루트 단일 `Cargo.lock` 유지 및 멤버 죽은 `Cargo.lock` 부재,
/// 워크플로 40자 SHA 고정 및 가변 참조 거부 대조 검증.
#[test]
fn workspace_has_no_dead_member_cargo_locks_and_pins_workflow_shas() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    assert!(root.join("Cargo.lock").is_file(), "root Cargo.lock must exist");
    assert!(
        root.join(".github").join("dependabot.yml").is_file(),
        ".github/dependabot.yml must exist"
    );

    let crates_dir = root.join("crates");
    let mut member_count = 0usize;
    for entry in std::fs::read_dir(&crates_dir).expect("read crates/") {
        let entry = entry.expect("dir entry");
        let p = entry.path();
        if p.is_dir() {
            member_count += 1;
            assert!(
                !p.join("Cargo.lock").exists(),
                "dead member Cargo.lock must not exist: {}",
                p.join("Cargo.lock").display()
            );
            let cargo_toml =
                std::fs::read_to_string(p.join("Cargo.toml")).expect("read member Cargo.toml");
            assert!(
                cargo_toml.contains("publish = false"),
                "{} missing publish = false",
                p.display()
            );
            assert!(
                cargo_toml.contains("autobins = false"),
                "{} missing autobins = false",
                p.display()
            );
            assert!(
                cargo_toml.contains("rust-version = \"1.100\""),
                "{} missing rust-version = \"1.100\"",
                p.display()
            );
        }
    }
    assert_eq!(member_count, 4, "expected 4 workspace member crates");

    fn strip_yaml_comment(raw: &str) -> &str {
        let mut quote: Option<char> = None;
        let mut esc = false;
        let mut prev_ws = true;
        for (idx, ch) in raw.char_indices() {
            if let Some(q) = quote {
                if esc {
                    esc = false;
                } else if q == '"' && ch == '\\' {
                    esc = true;
                } else if ch == q {
                    quote = None;
                }
                prev_ws = false;
                continue;
            }
            if ch == '"' || ch == '\'' {
                quote = Some(ch);
                prev_ws = false;
                continue;
            }
            if ch == '#' && prev_ws {
                return &raw[..idx];
            }
            prev_ws = ch.is_whitespace();
        }
        raw
    }

    fn has_unquoted_brace(s: &str) -> bool {
        let mut quote: Option<char> = None;
        let mut esc = false;
        for ch in s.chars() {
            if let Some(q) = quote {
                if esc {
                    esc = false;
                } else if q == '"' && ch == '\\' {
                    esc = true;
                } else if ch == q {
                    quote = None;
                }
                continue;
            }
            if ch == '"' || ch == '\'' {
                quote = Some(ch);
                continue;
            }
            if ch == '{' || ch == '}' {
                return true;
            }
        }
        false
    }

    fn check_workflow_uses_pins(yaml_text: &str) -> Result<usize, String> {
        let mut count = 0usize;
        let mut block_scalar_indent: Option<usize> = None;
        for (idx, raw) in yaml_text.lines().enumerate() {
            let leading = raw.len() - raw.trim_start_matches(' ').len();
            if let Some(base_indent) = block_scalar_indent {
                if raw.trim().is_empty() || leading > base_indent {
                    continue;
                }
                block_scalar_indent = None;
            }
            let no_comment = strip_yaml_comment(raw).trim();
            if no_comment.is_empty() {
                continue;
            }
            let mut key_indent = leading;
            let cand = if let Some(after) = no_comment.strip_prefix('-') {
                let ws = after.len() - after.trim_start().len();
                if ws > 0 {
                    key_indent = leading + 1 + ws;
                    after.trim_start()
                } else {
                    no_comment
                }
            } else {
                no_comment
            };
            if let Some((k, v)) = cand.split_once(':') {
                let vt = v.trim();
                if (vt.starts_with('|') || vt.starts_with('>'))
                    && vt[1..]
                        .chars()
                        .all(|c| c == '+' || c == '-' || c.is_ascii_digit())
                {
                    if k.trim() == "uses" {
                        return Err(format!("line {}: block-scalar uses forbidden", idx + 1));
                    }
                    block_scalar_indent = Some(key_indent);
                    continue;
                }
            }
            if has_unquoted_brace(cand) && !cand.starts_with("permissions:") {
                return Err(format!("line {}: flow mapping forbidden: {cand}", idx + 1));
            }
            let rest = cand.strip_prefix("uses:").map(str::trim);
            if let Some(raw_target) = rest {
                count += 1;
                let target = raw_target.trim_matches(|c| c == '"' || c == '\'').trim();
                let Some((_, rev)) = target.rsplit_once('@') else {
                    return Err(format!("line {}: uses without @ref: {target}", idx + 1));
                };
                let valid_sha = rev.len() == 40
                    && rev.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    && !rev.bytes().all(|b| b == b'0');
                if !valid_sha {
                    return Err(format!(
                        "line {}: unpinned action ref `{rev}` in `{target}`",
                        idx + 1
                    ));
                }
            }
        }
        if count == 0 {
            return Err("vacuous workflow with zero uses steps".to_string());
        }
        Ok(count)
    }

    // Positive control: live .github/workflows/ci.yml has 4 SHA-pinned uses steps and permissions: contents: read
    let ci_yml = std::fs::read_to_string(root.join(".github/workflows/ci.yml"))
        .expect("read .github/workflows/ci.yml");
    assert!(
        ci_yml.contains("\npermissions:\n  contents: read\n"),
        "ci.yml must declare top-level permissions: contents: read"
    );
    let pinned_count = check_workflow_uses_pins(&ci_yml).expect("live ci.yml must be SHA-pinned");
    assert_eq!(pinned_count, 4);

    // Negative controls (INV-10): mutable tag (dashed & non-dashed), flow mapping, branch name, all-zero SHA, and vacuous workflow must fail
    assert!(check_workflow_uses_pins("steps:\n  - uses: actions/checkout@v4\n").is_err());
    assert!(check_workflow_uses_pins("steps:\n  - name: Checkout\n    uses: actions/checkout@v4#nospace\n").is_err());
    assert!(check_workflow_uses_pins("steps:\n  - { uses: actions/checkout@v4 }\n").is_err());
    assert!(
        check_workflow_uses_pins("steps:\n  - uses: dtolnay/rust-toolchain@master\n").is_err()
    );
    assert!(check_workflow_uses_pins(
        "steps:\n  - uses: actions/checkout@0000000000000000000000000000000000000000\n"
    )
    .is_err());
    assert!(check_workflow_uses_pins("name: Empty\njobs: {}\n").is_err());
}
