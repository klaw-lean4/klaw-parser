#[path = "../buildsig.rs"]
mod buildsig;
#[allow(dead_code)]
#[path = "subhash_specs.rs"]
mod subhash_specs;

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=subhash_specs.rs");

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    // `ksem-earley` 독립 CLI 바이너리(`src/bin/ksem-earley.rs`)는 `ksem-front`가 링크하지 않으므로 제외한다 (#26).
    for er in buildsig::collect_rs_rel(
        base,
        "../ksem-earley/src",
        &["../ksem-earley/src/bin/ksem-earley.rs"],
    ) {
        all_rels.push(er);
    }
    for meta in subhash_specs::COMMON_META_WITH_EARLEY {
        all_rels.push((*meta).to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let code_hash = buildsig::hash_files(base, &all_refs, "KSEM_CODE");

    let norm_hash = buildsig::hash_raw_files(base, &["norm_rules.json"], "KSEM_DATA_NORM");
    let kb_hash = buildsig::hash_raw_files(base, &["data/kb_term_rules.json"], "KSEM_DATA_KB");
    let bin_hash = buildsig::hash_str(&format!("{code_hash}|{norm_hash}|{kb_hash}"), "KSEM_ALL");

    let lex_pred = buildsig::hash_files(
        base,
        subhash_specs::LEX_PRED_FILES,
        subhash_specs::LEX_PRED_PREFIX,
    );
    let tagger = buildsig::hash_files(
        base,
        subhash_specs::TAGGER_FILES,
        subhash_specs::TAGGER_PREFIX,
    );
    let earley_cfg = buildsig::hash_files(
        base,
        subhash_specs::EARLEY_CFG_FILES,
        subhash_specs::EARLEY_CFG_PREFIX,
    );
    let eval_ir = buildsig::hash_files(
        base,
        subhash_specs::EVAL_IR_FILES,
        subhash_specs::EVAL_IR_PREFIX,
    );

    println!("cargo:rustc-env=KSEM_FRONT_CODE_SEM_HASH={bin_hash}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_LEX_PRED_HASH={lex_pred}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_TAGGER_HASH={tagger}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_EARLEY_CFG_HASH={earley_cfg}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_EVAL_IR_HASH={eval_ir}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_NORM_RULES_HASH={norm_hash}");
    println!("cargo:rustc-env=KSEM_FRONT_SUB_BUILTIN_KB_TERMS_HASH={kb_hash}");
}
