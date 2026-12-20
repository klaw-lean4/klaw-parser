#[path = "../buildsig.rs"]
mod buildsig;

use std::path::Path;

// --cache-sig 서브해시 조합 계약 (#26)
//
// 각 서브해시는 해당 층 코드의 전이 의존 파일 전체를 포함한다(의존 폐쇄).
// 예컨대 py.rs가 pytables.rs를 쓰므로 lex_pred에 pytables.rs가 들어가고,
// grammar.rs가 py.rs를 쓰므로 tagger/earley_cfg에도 py.rs·pytables.rs가 들어간다.
// 해시 생성기 자신(build.rs·../buildsig.rs)도 모든 서브해시에 포함한다.
//
// 소비자 계약: 서브해시 하나만으로 층을 건너뛰지 않는다.
// - L1(lex_pred) 재사용: lex_pred 불변
// - L2(tagger/earley_cfg) 재사용: lex_pred + tagger + earley_cfg 불변
// - L3(eval_ir) 재사용: lex_pred + tagger + earley_cfg + eval_ir
//   + norm_rules + builtin_kb_terms(데이터 해시) 전부 불변
// 데이터 파일(norm_rules.json, data/kb_term_rules.json)은 코드 서브해시에 넣지 않고
// 전용 데이터 해시로 분리하므로, L3 재사용 판정에는 데이터 해시가 반드시 함께 필요하다.
// bin_hash는 바이너리 전체(모든 소스 + 데이터) 해시로, 층 구분 없이 전체 재사용 판정에 쓴다.
// ksem-earley의 별도 바이너리(src/bin)는 이 바이너리와 무관하므로 bin_hash에서 제외한다.
// Cargo.lock은 워크스페이스 루트에 있을 때만 bin_hash에 포함된다(없는 레이아웃에서는
// 같은 소스라도 해시가 달라질 수 있으므로, 비교는 같은 레이아웃 빌드끼리만 한다).

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let base = Path::new(&manifest_dir);
    println!("cargo:rerun-if-changed=../buildsig.rs");
    println!("cargo:rerun-if-changed=build.rs");

    let mut all_rels = buildsig::collect_rs_rel(base, "src", &[]);
    for er in buildsig::collect_rs_rel(
        base,
        "../ksem-earley/src",
        &["../ksem-earley/src/bin/ksem-earley.rs"],
    ) {
        all_rels.push(er);
    }
    all_rels.push("Cargo.toml".to_string());
    all_rels.push("build.rs".to_string());
    all_rels.push("../buildsig.rs".to_string());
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

    // L1: lexer -> karith -> py -> pytables 전이 의존.
    let lex_pred = buildsig::hash_files(
        base,
        &[
            "src/lexer.rs",
            "src/karith.rs",
            "src/py.rs",
            "src/pytables.rs",
            "Cargo.toml",
            "build.rs",
            "../buildsig.rs",
        ],
        "KSEM_L1_LEX",
    );
    // L2 tagger: grammar -> py -> pytables, grammar -> ksem-earley(Grammar/Rule).
    let tagger = buildsig::hash_files(
        base,
        &[
            "src/grammar.rs",
            "src/py.rs",
            "src/pytables.rs",
            "../ksem-earley/src/lib.rs",
            "../ksem-earley/src/text.rs",
            "Cargo.toml",
            "../ksem-earley/Cargo.toml",
            "build.rs",
            "../buildsig.rs",
        ],
        "KSEM_L2_TAG",
    );
    // L2 earley_cfg: 문법 표(grammar)와 Earley 인식기. grammar가 py/pytables를
    // 쓰므로 tagger와 같은 폐쇄가 된다(파일 집합이 같아도 도메인 접두사가 다르다).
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
            "build.rs",
            "../buildsig.rs",
        ],
        "KSEM_L2_CFG",
    );
    // L3 eval_ir: analyze/eval/sentence_ir/prov/knorm/kterm의 전이 의존 전체.
    // 데이터 파일은 전용 데이터 해시로 분리한다(위 조합 계약 참조).
    let eval_ir = buildsig::hash_files(
        base,
        &[
            "src/analyze.rs",
            "src/eval.rs",
            "src/sentence_ir.rs",
            "src/prov.rs",
            "src/knorm.rs",
            "src/kterm.rs",
            "src/grammar.rs",
            "src/lexer.rs",
            "src/karith.rs",
            "src/py.rs",
            "src/pytables.rs",
            "src/gpu_client.rs",
            "../ksem-earley/src/lib.rs",
            "../ksem-earley/src/text.rs",
            "Cargo.toml",
            "../ksem-earley/Cargo.toml",
            "build.rs",
            "../buildsig.rs",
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
