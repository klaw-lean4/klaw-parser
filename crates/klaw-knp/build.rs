#[path = "../buildsig.rs"]
mod buildsig;

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    all_rels.push("Cargo.toml".to_string());
    if base.join("../../Cargo.lock").is_file() {
        all_rels.push("../../Cargo.lock".to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let bin_hash = buildsig::hash_files(base, &all_refs, "KLW_KNP_ALL");
    println!("cargo:rustc-env=KLAW_KNP_CODE_SEM_HASH={bin_hash}");

    let np_hash = buildsig::hash_files(base, &["src/np.rs", "Cargo.toml"], "KLW_KNP_NP");
    println!("cargo:rustc-env=KLAW_KNP_SUB_NP_GRAMMAR_HASH={np_hash}");

    let store_hash = buildsig::hash_files(
        base,
        &["src/store.rs", "src/kiwi.rs", "src/lib.rs", "Cargo.toml"],
        "KLW_KNP_STORE",
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_STORE_HASH={store_hash}");
}
