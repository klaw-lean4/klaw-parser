// `build.rs`와 `src/main.rs` 단위 테스트가 단일 진실 공급원(SSOT)으로 공유하는 서브해시 입력 명세 (#26).

pub const COMMON_META: &[&str] = &[
    "Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const NP_GRAMMAR_PREFIX: &str = "KLW_KNP_NP";
pub const NP_GRAMMAR_FILES: &[&str] = &[
    "src/np.rs",
    "src/kiwi.rs",
    "Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const STORE_PREFIX: &str = "KLW_KNP_STORE";
pub const STORE_FILES: &[&str] = &[
    "src/store.rs",
    "src/kiwi.rs",
    "src/np.rs",
    "src/lib.rs",
    "Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];
