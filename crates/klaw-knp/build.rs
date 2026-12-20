#[path = "../buildsig.rs"]
mod buildsig;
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
    for m in subhash_specs::COMMON_META {
        all_rels.push((*m).to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let bin_hash = buildsig::hash_files(base, &all_refs, "KLW_KNP_ALL");
    println!("cargo:rustc-env=KLAW_KNP_CODE_SEM_HASH={bin_hash}");

    let np_hash = buildsig::hash_files(
        base,
        subhash_specs::NP_GRAMMAR_FILES,
        subhash_specs::NP_GRAMMAR_PREFIX,
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_NP_GRAMMAR_HASH={np_hash}");

    let store_hash = buildsig::hash_files(
        base,
        subhash_specs::STORE_FILES,
        subhash_specs::STORE_PREFIX,
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_STORE_HASH={store_hash}");
}
