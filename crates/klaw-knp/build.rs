#[path = "../buildsig.rs"]
mod buildsig;

use std::path::Path;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");
    println!("cargo:rerun-if-changed=build.rs");

    let common_meta = [
        "Cargo.toml",
        "../../Cargo.lock",
        "../buildsig.rs",
        "build.rs",
    ];

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    for m in common_meta {
        all_rels.push(m.to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let bin_hash = buildsig::hash_files(base, &all_refs, "KLW_KNP_ALL");
    println!("cargo:rustc-env=KLAW_KNP_CODE_SEM_HASH={bin_hash}");

    // `np.rs`는 `crate::kiwi::Kiwi`(`src/kiwi.rs`)를 직접 참조하므로 형태소 토큰화 의존성까지 닫는다 (#26).
    let np_hash = buildsig::hash_files(
        base,
        &[
            "src/np.rs",
            "src/kiwi.rs",
            "Cargo.toml",
            "../../Cargo.lock",
            "../buildsig.rs",
            "build.rs",
        ],
        "KLW_KNP_NP",
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_NP_GRAMMAR_HASH={np_hash}");

    // `store.rs`와 `lib.rs`는 `crate::np`(`units_match_body`, `readings_match_units`, `include_str!("np.rs")`)에
    // 직접 의존하므로 `src/np.rs`까지 포함한 전이 의존 폐쇄를 보장한다 (#26).
    let store_hash = buildsig::hash_files(
        base,
        &[
            "src/store.rs",
            "src/kiwi.rs",
            "src/np.rs",
            "src/lib.rs",
            "Cargo.toml",
            "../../Cargo.lock",
            "../buildsig.rs",
            "build.rs",
        ],
        "KLW_KNP_STORE",
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_STORE_HASH={store_hash}");
}
