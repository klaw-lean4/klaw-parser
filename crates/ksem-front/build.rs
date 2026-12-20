#[path = "../buildsig.rs"]
mod buildsig;

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");
    println!("cargo:rerun-if-changed=build.rs");

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    // `ksem-earley` 독립 CLI 바이너리(`src/bin/ksem-earley.rs`)는 `ksem-front`가 링크하지 않으므로 제외한다 (#26).
    for er in buildsig::collect_rs_rel(
        base,
        "../ksem-earley/src",
        &["../ksem-earley/src/bin/ksem-earley.rs"],
    ) {
        all_rels.push(er);
    }
    for meta in [
        "Cargo.toml",
        "../ksem-earley/Cargo.toml",
        "../../Cargo.lock",
        "../buildsig.rs",
        "build.rs",
    ] {
        all_rels.push(meta.to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let code_hash = buildsig::hash_files(base, &all_refs, "KSEM_CODE");

    let norm_hash = buildsig::hash_raw_files(base, &["norm_rules.json"], "KSEM_DATA_NORM");
    let kb_hash = buildsig::hash_raw_files(base, &["data/kb_term_rules.json"], "KSEM_DATA_KB");
    let bin_hash = buildsig::hash_str(&format!("{code_hash}|{norm_hash}|{kb_hash}"), "KSEM_ALL");

    // L1(`lex_pred`): `lexer.rs` -> `karith.rs` -> `py.rs` -> `pytables.rs` 전이 의존 폐쇄 (#26).
    let lex_pred = buildsig::hash_files(
        base,
        &[
            "src/lexer.rs",
            "src/karith.rs",
            "src/py.rs",
            "src/pytables.rs",
            "Cargo.toml",
            "../../Cargo.lock",
            "../buildsig.rs",
            "build.rs",
        ],
        "KSEM_L1_LEX",
    );
    // L2a(`tagger`): `grammar.rs` -> `py.rs` -> `pytables.rs` 및 `ksem_earley` 문법 테이블 전이 폐쇄 (#26).
    let tagger = buildsig::hash_files(
        base,
        &[
            "src/grammar.rs",
            "src/py.rs",
            "src/pytables.rs",
            "../ksem-earley/src/lib.rs",
            "Cargo.toml",
            "../ksem-earley/Cargo.toml",
            "../../Cargo.lock",
            "../buildsig.rs",
            "build.rs",
        ],
        "KSEM_L2_TAG",
    );
    // L2b(`earley_cfg`): `grammar.rs` + `py.rs`/`pytables.rs` + `ksem-earley` 인식기/SPPF 전이 폐쇄 (#26).
    let earley_cfg = buildsig::hash_files(
        base,
        &[
            "src/grammar.rs",
            "src/py.rs",
            "src/pytables.rs",
            "../ksem-earley/src/lib.rs",
            "../ksem-earley/src/text.rs",
            "Cargo.toml",
            "../ksem-earley/Cargo.toml",
            "../../Cargo.lock",
            "../buildsig.rs",
            "build.rs",
        ],
        "KSEM_L2_CFG",
    );
    // L3(`eval_ir`): `analyze`/`eval`/`sentence_ir`/`prov`/`knorm`/`kterm`/`gpu_client` 및
    // 하위 L1·L2 모듈(`grammar`, `lexer`, `karith`, `py`, `pytables`, `ksem-earley`) 전이 폐쇄 (#26).
    let eval_ir = buildsig::hash_files(
        base,
        &[
            "src/analyze.rs",
            "src/eval.rs",
            "src/sentence_ir.rs",
            "src/prov.rs",
            "src/knorm.rs",
            "src/kterm.rs",
            "src/gpu_client.rs",
            "src/grammar.rs",
            "src/lexer.rs",
            "src/karith.rs",
            "src/py.rs",
            "src/pytables.rs",
            "../ksem-earley/src/lib.rs",
            "Cargo.toml",
            "../ksem-earley/Cargo.toml",
            "../../Cargo.lock",
            "../buildsig.rs",
            "build.rs",
        ],
        "KSEM_L3_EVAL",
    );

    println!("cargo:rustc-env=KSEM_FRONT_CODE_SEM_HASH={bin_hash}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_LEX_PRED_HASH={lex_pred}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_TAGGER_HASH={tagger}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_EARLEY_CFG_HASH={earley_cfg}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_EVAL_IR_HASH={eval_ir}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_NORM_RULES_HASH={norm_hash}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_BUILTIN_KB_TERMS_HASH={kb_hash}");
}
