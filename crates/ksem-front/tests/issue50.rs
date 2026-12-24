//! 이슈 #50: 동사 어미 `-을` 을 목적격 조사로 보지 않는다. 목적어뿐 아니라 조건도 확인한다.

use ksem_front::analyze_clause;
use ksem_front::grammar::compute_tags;
use ksem_front::V;

fn conds_and_args(t: &str) -> (V, V) {
    let (ok, r) = analyze_clause(t);
    assert!(ok, "{t}");
    let Some(V::List(ir)) = r.get("ir") else { panic!("{t}") };
    (ir[0].get("conds").unwrap().clone(), ir[0].get("args").unwrap().clone())
}

#[test]
fn condition_keeps_its_verb() {
    for (t, cond) in [
        ("시장은 변경을 승인하였을 때에는 그 내용을 통보하여야 한다", "변경을 승인하였을 때"),
        ("시장은 신고가 있을 때에는 결과를 통지하여야 한다", "신고가 있을 때"),
        ("시장은 이의가 없을 때에는 결과를 통지하여야 한다", "이의가 없을 때"),
    ] {
        let (conds, args) = conds_and_args(t);
        assert_eq!(conds, V::strs(&[cond]), "{t}");
        assert_eq!(args, V::List(vec![]), "{t}");
    }
}

#[test]
fn nouns_keep_objective_particle() {
    for (w, stem) in [("마을을", "마을"), ("가을을", "가을"), ("승인을", "승인"), ("목적을", "목적"), ("수입을", "수입"), ("실을", "실")] {
        assert_eq!(compute_tags(w), vec![("OBJ", stem.to_string())], "{w}");
    }
    for w in ["승인하였을", "있을", "없을", "받을", "제공받을", "입을"] {
        assert_eq!(compute_tags(w), vec![("ADNW", w.to_string())], "{w}");
    }
    assert_eq!(compute_tags("적을").len(), 2);
}
