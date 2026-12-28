// `build.rs`와 `src/main.rs` 단위 테스트가 단일 진실 공급원(SSOT)으로 공유하는 서브해시 입력 명세 (#26).

pub const COMMON_META_FRONT_ONLY: &[&str] = &[
    "Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const COMMON_META_WITH_EARLEY: &[&str] = &[
    "Cargo.toml",
    "../ksem-earley/Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const LEX_PRED_PREFIX: &str = "KSEM_L1_LEX";
pub const LEX_PRED_FILES: &[&str] = &[
    "src/lexer.rs",
    "src/brackets.rs",
    "src/karith.rs",
    "src/py.rs",
    "src/pytables.rs",
    "Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const TAGGER_PREFIX: &str = "KSEM_L2_TAG";
pub const TAGGER_FILES: &[&str] = &[
    "src/grammar.rs",
    "src/py.rs",
    "src/pytables.rs",
    "../ksem-earley/src/lib.rs",
    "Cargo.toml",
    "../ksem-earley/Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const EARLEY_CFG_PREFIX: &str = "KSEM_L2_CFG";
pub const EARLEY_CFG_FILES: &[&str] = &[
    "src/grammar.rs",
    "src/py.rs",
    "src/pytables.rs",
    "../ksem-earley/src/lib.rs",
    "../ksem-earley/src/text.rs",
    "Cargo.toml",
    "../ksem-earley/Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];

pub const EVAL_IR_PREFIX: &str = "KSEM_L3_EVAL";
pub const EVAL_IR_FILES: &[&str] = &[
    "src/analyze.rs",
    "src/topic.rs",
    "src/eval.rs",
    "src/sentence_ir.rs",
    "src/prov.rs",
    "src/knorm.rs",
    "src/kterm.rs",
    "src/gpu_client.rs",
    "src/grammar.rs",
    "src/lexer.rs",
    "src/brackets.rs",
    "src/karith.rs",
    "src/py.rs",
    "src/pytables.rs",
    "../ksem-earley/src/lib.rs",
    "Cargo.toml",
    "../ksem-earley/Cargo.toml",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../buildsig.rs",
    "build.rs",
    "subhash_specs.rs",
];
