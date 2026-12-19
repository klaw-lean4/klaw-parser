#[path = "../buildsig.rs"]
mod buildsig;

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    for er in buildsig::collect_rs_rel(base, "../ksem-earley/src", &[]) {
        all_rels.push(er);
    }
    all_rels.push("Cargo.toml".to_string());
    if base.join("../ksem-earley/Cargo.toml").is_file() {
        all_rels.push("../ksem-earley/Cargo.toml".to_string());
    }
    if base.join("../../Cargo.lock").is_file() {
        all_rels.push("../../Cargo.lock".to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let code_hash = buildsig::hash_files(base, &all_refs, "KSEM_CODE");

    let norm_hash = buildsig::hash_raw_files(base, &["norm_rules.json"], "KSEM_DATA_NORM");
    let kb_hash = buildsig::hash_raw_files(base, &["data/kb_term_rules.json"], "KSEM_DATA_KB");
    let bin_hash = buildsig::hash_str(&format!("{code_hash}|{norm_hash}|{kb_hash}"), "KSEM_ALL");

    let lex_pred = buildsig::hash_files(
        base,
        &["src/lexer.rs", "src/karith.rs", "src/py.rs", "Cargo.toml"],
        "KSEM_L1_LEX",
    );
    let tagger = buildsig::hash_files(
        base,
        &["src/grammar.rs", "src/pytables.rs", "Cargo.toml"],
        "KSEM_L2_TAG",
    );
    let earley_cfg = buildsig::hash_files(
        base,
        &[
            "src/grammar.rs",
            "../ksem-earley/src/lib.rs",
            "../ksem-earley/src/text.rs",
            "Cargo.toml",
        ],
        "KSEM_L2_CFG",
    );
    let eval_ir = buildsig::hash_files(
        base,
        &[
            "src/analyze.rs",
            "src/eval.rs",
            "src/sentence_ir.rs",
            "src/prov.rs",
            "src/knorm.rs",
            "src/kterm.rs",
            "Cargo.toml",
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
