#[path = "../buildsig.rs"]
mod buildsig;

use std::path::Path;

// --cache-sig 서브해시 조합 계약 (#26)
//
// 각 서브해시는 해당 층 코드의 전이 의존 파일 전체를 포함한다(의존 폐쇄).
// np.rs는 kiwi::Kiwi 토큰을 입력으로 받고 lib.rs의 Analyzer 메모/템플릿 로직이
// 결과 재사용을 좌우하므로 np_grammar에 kiwi.rs·lib.rs가 들어간다.
// store 이름공간은 kiwi.rs·np.rs 소스 정규형으로 계산되므로 store에 np.rs가 들어간다.
// 해시 생성기 자신(build.rs·../buildsig.rs)도 모든 서브해시에 포함한다.
//
// 소비자 계약: 형태소 층 재사용은 store 불변, 문법 층 재사용은 np_grammar + store
// 불변일 때만 한다. bin_hash는 바이너리 전체 해시로 전체 재사용 판정에 쓴다.
// Cargo.lock은 워크스페이스 루트에 있을 때만 bin_hash에 포함된다(없는 레이아웃에서는
// 같은 소스라도 해시가 달라질 수 있으므로, 비교는 같은 레이아웃 빌드끼리만 한다).

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");
    println!("cargo:rerun-if-changed=build.rs");

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    all_rels.push("Cargo.toml".to_string());
    all_rels.push("build.rs".to_string());
    all_rels.push("../buildsig.rs".to_string());
    if base.join("../../Cargo.lock").is_file() {
        all_rels.push("../../Cargo.lock".to_string());
    }
    let all_refs: Vec<&str> = all_rels.iter().map(String::as_str).collect();
    let bin_hash = buildsig::hash_files(base, &all_refs, "KLW_KNP_ALL");
    println!("cargo:rustc-env=KLAW_KNP_CODE_SEM_HASH={bin_hash}");

    let np_hash = buildsig::hash_files(
        base,
        &[
            "src/np.rs",
            "src/kiwi.rs",
            "src/lib.rs",
            "Cargo.toml",
            "build.rs",
            "../buildsig.rs",
        ],
        "KLW_KNP_NP",
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_NP_GRAMMAR_HASH={np_hash}");

    let store_hash = buildsig::hash_files(
        base,
        &[
            "src/store.rs",
            "src/kiwi.rs",
            "src/lib.rs",
            "src/np.rs",
            "Cargo.toml",
            "build.rs",
            "../buildsig.rs",
        ],
        "KLW_KNP_STORE",
    );
    println!("cargo:rustc-env=KLAW_KNP_SUB_STORE_HASH={store_hash}");
}
