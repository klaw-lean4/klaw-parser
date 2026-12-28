//! 이슈 #44: 줄어든 말에서 복원된 길이 0 토큰을 실제 `libkiwi` 로 확인하는 회귀 시험(INV-10).
//! 글자가 정말 빠진 손상(음성)은 kiwi 가 스스로 내지 않으므로 `kiwi.rs`·`np.rs` 단위 시험이 맡는다.

use klaw_knp::{kiwi, np};
use std::io::Write;
use std::path::Path;

/// `KLAW_KIWI_LIB`·`KLAW_KIWI_MODEL` 이 없으면 건너뛴 사실을 알리고, `KLAW_REQUIRE_KIWI=1` 이면 실패한다.
fn load() -> Option<kiwi::Kiwi> {
    let lib = std::env::var("KLAW_KIWI_LIB").unwrap_or_default();
    let model = std::env::var("KLAW_KIWI_MODEL").unwrap_or_default();
    if Path::new(&lib).is_file() && Path::new(&model).is_dir() {
        return Some(kiwi::Kiwi::load(Path::new(&lib), Path::new(&model)).unwrap());
    }
    assert_ne!(
        std::env::var("KLAW_REQUIRE_KIWI").as_deref(),
        Ok("1"),
        "KLAW_REQUIRE_KIWI=1 이지만 KLAW_KIWI_LIB 또는 KLAW_KIWI_MODEL 이 없습니다"
    );
    // `eprintln!` 은 통과한 시험에서 숨겨지므로 stderr 에 직접 쓴다.
    let _ = writeln!(
        std::io::stderr(),
        "SKIPPED (kiwi 없음: 1개 — issue44_zero_len)"
    );
    None
}

#[test]
fn contracted_forms_yield_zero_len_tokens_and_still_parse() {
    let Some(kw) = load() else { return };

    // (본문, 길이 0 으로 복원되는 토큰, 핵심 명사) — 핵심 명사는 v0.1.1 결과와 같다.
    for (body, zero, head) in [
        ("(신고를 하려는 자)", ("하", "VX"), "자"),
        ("의사라는 자", ("이", "VCP"), "자"),
        ("𠀀라는 자", ("이", "VCP"), "자"),
        ("신고지 않은 자", ("하", "XSV"), "자"),
        ("깨끗지 않은 물", ("하", "XSA"), "물"),
    ] {
        let toks = kw.tokenize(&format!("{body}에 관한 규정")).unwrap();
        assert!(
            toks.iter()
                .any(|t| t.len == 0 && (t.form.as_str(), t.tag.as_str()) == zero),
            "길이 0 토큰이 없어 이 시험이 아무것도 보지 않습니다: {body} {:?}",
            toks.iter()
                .map(|t| (&t.form, &t.tag, t.start, t.len))
                .collect::<Vec<_>>()
        );
        let res = np::analyze_body(&kw, body, 0, "Qref").unwrap();
        assert!(res.ok, "{body}: {:?}", res.why);
        assert_eq!(res.heads, vec![vec![head.to_string()]], "{body}");
    }
}
