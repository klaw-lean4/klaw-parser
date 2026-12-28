//! 폴백 규칙표(`norm_rules.json`, `kb_term_rules.json`) 차집합(`ΔR`) 기반
//! 결정론적 Aho-Corasick 후보 문장 필터(`DeltaRuleFilter`) 및 경량 유닛 프로비넌스 요약 (#20, #26).
//!
//! `ksem-front`에서 `knorm::TABLE` 과 `kterm::TABLE` 은 1차 파싱 실패(`!ok`) 시에만 호출된다.
//! 따라서 1차 파싱 직접 성공(`ok && !used_norm && !used_kb_term`) 유닛은 폴백 규칙표 변경에
//! 100% 불변이며, 실패(`!ok`) 또는 폴백 구제(`used_norm || used_kb_term`) 유닛 중에서도
//! 변경된 규칙(`ΔR`)의 리터럴 어간 또는 선행 치환(`knorm -> knorm_noun`, `knorm -> kb`,
//! `kb_sub -> kb_noun`, `knorm -> kb_sub -> kb_noun`) 역방향 전상(preimage) 어간을
//! 원문·정규화·절 종결 변환(`clause_end_fix`) 표면 중 하나라도 포함하는 문장만
//! 재평가 후보(`may_affect == true`, 누락 0건 `0-FN`)가 된다.

use crate::karith;
use crate::knorm;
use crate::kterm;
use crate::lexer;
use crate::prov::Provenance12;
use crate::py;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// 유닛 단위 경량 파싱 프로비넌스 요약 (#20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitProvenanceSummary {
    pub matched_pred_rule_idx: u16,
    pub has_arith: bool,
    pub lattice_hash: u32,
    pub used_cfg_terminals_mask: u32,
    pub is_ok: bool,
    pub used_norm: bool,
    pub used_kb_term: bool,
}

impl UnitProvenanceSummary {
    pub fn from_text_and_prov12(text: &str, p: Provenance12) -> Self {
        Self {
            matched_pred_rule_idx: p.pred_rule_id(),
            has_arith: karith::is_arith(text),
            lattice_hash: p.lattice_term_mask.wrapping_mul(0x9e37_79b1) ^ p.tail_id,
            used_cfg_terminals_mask: p.lattice_term_mask,
            is_ok: p.is_ok(),
            used_norm: p.used_norm(),
            used_kb_term: p.used_kb_term(),
        }
    }

    /// 1차 파싱에 직접 성공하여 폴백 규칙표(`norm_rules`, `kb_term_rules`) 변경에 불변인지 여부.
    pub fn is_primary_invariant(&self) -> bool {
        self.is_ok && !self.used_norm && !self.used_kb_term
    }
}

/// 정규화된 폴백 규칙표(`norm_rules.json` + `kb_term_rules.json`) 스냅샷 (#20, #26).
/// 런타임 로더(`knorm::Table::try_from_json`, `kterm::TermTable::from_json`)와 동일한
/// 스키마·버전·중복 검증 및 `외에` 꼬리 닫힘(`OE_TAILS`)을 그대로 반영한다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleTableSnapshot {
    norm_nouns: BTreeSet<String>,
    norm_rules: BTreeMap<String, String>,
    kb_nouns: BTreeSet<String>,
    kb_subs: BTreeMap<String, String>,
}

const NOUN_TRIM_PUNCT: &[char] = &[
    '.', ';', ':', '"', '\'', '“', '”', '‘', '’', '(', ')', '[', ']',
];

impl RuleTableSnapshot {
    pub fn empty() -> Self {
        Self::default()
    }

    /// `norm_rules.json` 및 `kb_term_rules.json` 원문(선택)에서 유효 규칙 스냅샷을 추출한다.
    /// 런타임 로더와 동일한 검증을 수행하므로 지원되지 않는 `version`, 비배열 필드,
    /// 중복 `noun`/`find`, 잘못된 항목 형식을 조용히 무시하지 않고 `Err`로 거부한다 (#26).
    pub fn from_json_pair(norm_json: Option<&str>, kb_json: Option<&str>) -> Result<Self, String> {
        let mut snap = Self::default();
        if let Some(raw) = norm_json {
            let tbl = knorm::Table::try_from_json(raw)?;
            for (k, v) in tbl.rules_map() {
                snap.norm_rules.insert(k.clone(), v.clone());
            }
            snap.norm_nouns.extend(tbl.nouns);
        }
        if let Some(raw) = kb_json {
            let tbl = kterm::TermTable::from_json(raw)?;
            for (k, v) in tbl.subs_map() {
                snap.kb_subs.insert(k.clone(), v.clone());
            }
            snap.kb_nouns.extend(tbl.nouns);
        }
        Ok(snap)
    }
}

/// 두 비어 있지 않은 UTF-8 문자열 구간이 한 텍스트 안에서 1글자 이상 겹칠 수 있는지 검사한다:
/// (1) `a`가 `b`를 포함, (2) `b`가 `a`를 포함, (3) `a`의 비어 있지 않은 접미사 == `b`의 접두사,
/// (4) `b`의 비어 있지 않은 접미사 == `a`의 접두사.
fn strings_can_overlap(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.contains(b) || b.contains(a) {
        return true;
    }
    has_nonempty_suffix_prefix_overlap(a, b) || has_nonempty_suffix_prefix_overlap(b, a)
}

fn has_nonempty_suffix_prefix_overlap(left: &str, right: &str) -> bool {
    for (idx, _) in left.char_indices().skip(1) {
        let suf = &left[idx..];
        if right.starts_with(suf) {
            return true;
        }
    }
    false
}

/// `kterm::TermTable` 치환 `(u_find -> u_to)`의 치환 결과 `u_to`가 `match_noun_set`에서
/// 명사 `noun` 적중에 기여할 수 있는지 판정한다 (`0-FN`, #26).
///
/// - `u_find`가 단어 문자(`is_word_char`)로 시작하고 `noun` 전체가 단어 문자로만 이루어진 경우:
///   `kterm` 정규식의 좌측 비단어 경계(`(?<![word_char])`)와 `match_noun_set`의 좌측 토큰 경계에 의해
///   `u_to`는 `noun` 내부 중간(`idx > 0`)에서 시작할 수 없으므로, `u_to`가 `noun`을 포함하거나
///   `u_to`의 마지막 구분 토큰이 `noun`의 비어 있지 않은 접두사일 때만 `noun` 매칭에 기여할 수 있다.
/// - 그 외(`u_find`가 비단어 문자로 시작하거나 `noun`에 `·`/`-` 등 비단어 문자가 포함된 경우):
///   `strings_can_overlap(u_to, noun)` 전체 구간 교차를 허용해 누락 0건(`0-FN`)을 보장한다.
fn kb_sub_can_feed_kb_noun(u_find: &str, u_to: &str, noun: &str) -> bool {
    if u_to.is_empty() || noun.is_empty() {
        return false;
    }
    let find_has_left_word_guard = u_find.chars().next().is_some_and(kterm::is_word_char);
    let noun_all_word_chars = noun.chars().all(kterm::is_word_char);
    if !find_has_left_word_guard || !noun_all_word_chars {
        return strings_can_overlap(u_to, noun);
    }
    if u_to.contains(noun) {
        return true;
    }
    let replaced = u_to.replace(',', " ");
    for raw_tok in py::split_ws(&replaced) {
        let tok = raw_tok.trim_matches(NOUN_TRIM_PUNCT);
        if tok.is_empty() {
            continue;
        }
        if tok.contains(noun) || noun.starts_with(tok) {
            return true;
        }
        for &suf in kterm::KB_PARTICLE_SUFFIXES {
            if let Some(stem) = tok.strip_suffix(suf) {
                if !stem.is_empty() && (stem == noun || noun.starts_with(stem)) {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Clone, Debug)]
struct AcNode {
    trans: BTreeMap<u8, usize>,
    fail: usize,
    matched: bool,
}

impl AcNode {
    fn new() -> Self {
        Self {
            trans: BTreeMap::new(),
            fail: 0,
            matched: false,
        }
    }
}

/// 두 규칙표 스냅샷 사이의 대칭 차집합(`ΔR`) 및 선행 치환 역방향 전상 리터럴 어간들로 구축한
/// 결정론적 Aho-Corasick 필터 (#20, #26).
#[derive(Clone, Debug)]
pub struct DeltaRuleFilter {
    stems: Vec<String>,
    nodes: Vec<AcNode>,
}

impl DeltaRuleFilter {
    /// 변경된 규칙 어간 목록으로부터 직접 Aho-Corasick 자동자를 구축한다.
    pub fn from_stems<I, S>(iter: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut uniq = BTreeSet::new();
        for s in iter {
            let st = s.as_ref();
            if !st.is_empty() {
                uniq.insert(st.to_string());
            }
        }
        let stems: Vec<String> = uniq.into_iter().collect();
        let mut nodes = vec![AcNode::new()];
        for pat in &stems {
            let mut cur = 0usize;
            for &b in pat.as_bytes() {
                let next = if let Some(&nx) = nodes[cur].trans.get(&b) {
                    nx
                } else {
                    let id = nodes.len();
                    nodes.push(AcNode::new());
                    nodes[cur].trans.insert(b, id);
                    id
                };
                cur = next;
            }
            nodes[cur].matched = true;
        }
        let mut q = VecDeque::new();
        let root_edges: Vec<(u8, usize)> = nodes[0].trans.iter().map(|(&b, &nx)| (b, nx)).collect();
        for (_, nx) in root_edges {
            nodes[nx].fail = 0;
            q.push_back(nx);
        }
        while let Some(u) = q.pop_front() {
            let edges: Vec<(u8, usize)> = nodes[u].trans.iter().map(|(&b, &nx)| (b, nx)).collect();
            let u_fail = nodes[u].fail;
            for (b, v) in edges {
                let mut f = u_fail;
                while f != 0 && !nodes[f].trans.contains_key(&b) {
                    f = nodes[f].fail;
                }
                let nf = nodes[f].trans.get(&b).copied().unwrap_or(0);
                nodes[v].fail = nf;
                if nodes[nf].matched {
                    nodes[v].matched = true;
                }
                q.push_back(v);
            }
        }
        Self { stems, nodes }
    }

    /// 두 스냅샷 간 추가·수정·삭제된 모든 규칙 어간과, 치환 적용 후 표면(`t1`, `t2`)에서
    /// 변경 규칙을 발동시킬 수 있는 선행 치환(`kb_subs`, `norm_rules`) 역방향 전상 어간까지
    /// 닫아 `0-FN` 필터를 구축한다 (#26).
    pub fn between(old: &RuleTableSnapshot, new: &RuleTableSnapshot) -> Self {
        // Stage 2 (`t2 = kb.apply(t1)`): 변경된 kb 명사 집합
        let mut delta_s2 = BTreeSet::new();
        for n in old.kb_nouns.symmetric_difference(&new.kb_nouns) {
            delta_s2.insert(n.clone());
        }

        // Stage 1 (`t1 = norm.apply(cl)`): 변경된 norm 명사 + 변경된 kb 치환 find + delta_s2 의 kb 치환 전상
        let mut need_s1 = delta_s2.clone();
        for n in old.norm_nouns.symmetric_difference(&new.norm_nouns) {
            need_s1.insert(n.clone());
        }
        for (f, old_to) in &old.kb_subs {
            if new.kb_subs.get(f) != Some(old_to) {
                need_s1.insert(f.clone());
            }
        }
        for (f, new_to) in &new.kb_subs {
            if old.kb_subs.get(f) != Some(new_to) {
                need_s1.insert(f.clone());
            }
        }
        if !delta_s2.is_empty() {
            for (u_find, u_to) in old.kb_subs.iter().chain(new.kb_subs.iter()) {
                if delta_s2
                    .iter()
                    .any(|noun| kb_sub_can_feed_kb_noun(u_find, u_to, noun))
                {
                    need_s1.insert(u_find.clone());
                }
            }
        }

        // Stage 0 (`cl`): 변경된 norm 치환 find + need_s1 의 norm 치환 전상
        let mut need_s0 = need_s1.clone();
        for (f, old_to) in &old.norm_rules {
            if new.norm_rules.get(f) != Some(old_to) {
                need_s0.insert(f.clone());
            }
        }
        for (f, new_to) in &new.norm_rules {
            if old.norm_rules.get(f) != Some(new_to) {
                need_s0.insert(f.clone());
            }
        }
        if !need_s1.is_empty() {
            let s1_targets: Vec<String> = need_s1.iter().cloned().collect();
            for (v_find, v_to) in old.norm_rules.iter().chain(new.norm_rules.iter()) {
                if s1_targets.iter().any(|pat| strings_can_overlap(v_to, pat)) {
                    need_s0.insert(v_find.clone());
                }
            }
        }

        Self::from_stems(need_s0)
    }

    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    pub fn delta_stems(&self) -> &[String] {
        &self.stems
    }

    /// 원문·`clean(..., false)` 정규화 텍스트·복문/장문 복구 파생 표면(`clauses`, 그리고
    /// `can_enter_long_retry` 장문 복구 진입 조건—원문 > 90어절 또는 `lex_refs` 인용·산술 공백 확장 후
    /// `pred_coord` 어절 수 > 90—을 충족할 때의 `clauses_long`/`split_comma_chunks`, `depth <= 2`) 중
    /// 어디에든 `ΔR`(전상 포함) 어간이 등장하면 `true`를 반환한다 (`0-FN`, #26).
    pub fn may_affect(&self, text: &str) -> bool {
        if self.stems.is_empty() || text.is_empty() {
            return false;
        }
        if self.scan_bytes(text.as_bytes()) {
            return true;
        }
        let cleaned = lexer::clean(text, false);
        if cleaned != text && self.scan_bytes(cleaned.as_bytes()) {
            return true;
        }
        if self.scan_derived_clause_surfaces(&cleaned) {
            return true;
        }
        // `clean(text, true)` 는 선두 `제N조(...)` 제목 제거만 추가하므로 단순 부분문자열은 `cleaned` 의
        // 접미사로 이미 덮인다. 다만 선두 조문 제목이 실제로 제거된 장문/복문에서는 어절 수(`wc`) 이동으로
        // `clauses_long` / `split_comma_chunks` 분할 경계가 달라질 수 있어 그 경우에만 파생 표면을 추가 주사한다.
        if cleaned.starts_with('제') {
            let cleaned_art = lexer::clean(text, true);
            if cleaned_art != cleaned && self.scan_derived_clause_surfaces(&cleaned_art) {
                return true;
            }
        }
        false
    }

    fn scan_derived_clause_surfaces(&self, cleaned: &str) -> bool {
        for sent in lexer::sentences(cleaned) {
            let body = lexer::strip_proviso(&sent).unwrap_or(sent.as_str());
            if !body.contains(',')
                && !body.contains(';')
                && body.split_whitespace().nth(9).is_none()
            {
                continue;
            }
            for cl in lexer::clauses(body) {
                if self.scan_bytes(cl.as_bytes()) {
                    return true;
                }
                // 장문 복구(`clauses_long`/`split_comma_chunks`)는 런타임 진입 조건과 동일한
                // `can_enter_long_retry`(`lex_refs` 인용 공백 확장 포함)일 때 주사한다.
                if crate::analyze::can_enter_long_retry(&cl)
                    && crate::analyze::any_long_retry_surface(&cl, 0, &mut |surf| {
                        self.scan_bytes(surf.as_bytes())
                    })
                {
                    return true;
                }
            }
        }
        false
    }

    fn scan_bytes(&self, bytes: &[u8]) -> bool {
        let mut state = 0usize;
        for &b in bytes {
            while state != 0 && !self.nodes[state].trans.contains_key(&b) {
                state = self.nodes[state].fail;
            }
            state = self.nodes[state].trans.get(&b).copied().unwrap_or(0);
            if self.nodes[state].matched {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::analyze_text_with_table;
    use crate::kterm::TermTable;
    use crate::prov::analyze_text_with_prov_table;

    #[test]
    fn inv10_delta_rule_filter_long_surface_gated_by_90_words() {
        // 런타임 `retry_long_clause`는 `can_enter_long_retry`(원문 > 90어절이거나 `lex_refs` 공백 확장 후
        // `pred_coord` 어절 수 > 90)를 만족할 때만 진입한다. 인용 확장이 없는 90어절 이하 일반 절에서는
        // `clauses_long`/`split_comma_chunks` 파생 표면을 주사하지 않아야 한다(정밀도/비용).
        let old = r#"{"nouns":[],"rules":[]}"#;
        let new = r#"{"nouns":[],"rules":[{"find":"신고한다","to":"보고한다"}]}"#;
        let f = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(Some(old), None).unwrap(),
            &RuleTableSnapshot::from_json_pair(Some(new), None).unwrap(),
        );
        // 60어절 무쉼표 문장: clauses_long 변환 표면에는 `신고한다`가 생기지만 90어절 이하라 런타임 미진입.
        let short_long = format!(
            "사업자는 {}감사를 신고하며 {}시장은 확인한다.",
            "매우 ".repeat(45),
            "또한 ".repeat(10)
        );
        assert!(short_long.split_whitespace().count() <= 90);
        let short_parts = lexer::clauses_long(&lexer::clean(&short_long, false));
        assert!(
            short_parts.iter().any(|p| p.contains("신고한다")),
            "양성 대조: clauses_long 표면에는 `신고한다`가 생겨야 함: {short_parts:?}"
        );
        assert!(
            !f.may_affect(&short_long),
            "90어절 이하 절은 장문 파생 표면을 주사하지 않아야 한다"
        );

        // 같은 문장이 90어절을 넘으면 런타임이 진입하므로 주사해야 한다(양성 대조).
        let long_long = format!(
            "사업자는 {}감사를 신고하며 {}시장은 확인한다.",
            "매우 ".repeat(75),
            "또한 ".repeat(15)
        );
        assert!(long_long.split_whitespace().count() > 90);
        assert!(
            f.may_affect(&long_long),
            "90어절 초과 절은 clauses_long 표면을 주사해야 한다"
        );

        // 인용 부착 경계 대조(원문 <= 90어절, `lex_refs` `" ⟦Rk⟧"` 공백 확장 후 `tooLong` > 90어절):
        // 원문 어절 수는 85(<= 90)이지만 `요건제1조` 등이 `요건 ⟦Rk⟧` 2어절로 늘어나 런타임이 `tooLong` 장문 복구에 진입하므로 0-FN 주사 대상이어야 한다.
        let glued_cites = (1..=15)
            .map(|i| format!("요건제{i}조"))
            .collect::<Vec<_>>()
            .join(" ");
        let cite_boundary = format!(
            "사업자는 {glued_cites} {}감사를 신고하며 {}시장은 확인한다.",
            "매우 ".repeat(50),
            "또한 ".repeat(14)
        );
        let raw_wc = cite_boundary.split_whitespace().count();
        assert!(
            raw_wc <= 90,
            "원문 어절 수는 90 이하(실측 {raw_wc})여야 경계 테스트가 성립함"
        );
        assert!(
            crate::analyze::can_enter_long_retry(cite_boundary.trim_end_matches('.')),
            "인용 부착으로 lex_refs 후 어절 수가 90을 넘으면 can_enter_long_retry==true 여야 함"
        );
        assert!(
            f.may_affect(&cite_boundary),
            "원문 <=90어절이어도 lex_refs 후 tooLong(>90)에 진입하는 절은 0-FN 주사해야 함"
        );
    }

    #[test]
    fn inv10_long_retry_surface_splits_at_depth_two() {
        // 런타임 `retry_long_clause_inner(depth=2)`도 분할해 그 조각을
        // `retry_with_table`에 넘기므로, 파생 표면 주사는 depth 2 노드까지
        // 분할해야 한다. depth 3 노드는 런타임에 없으므로 분할하지 않는다.
        let piece = format!("대상표면 {}", "가나다 ".repeat(50));
        let piece = piece.trim_end().to_string();
        let cl = format!("1. {piece} 2. {}", "라마바 ".repeat(50));
        assert!(cl.split_whitespace().count() > 90);
        assert!(
            crate::analyze::any_long_retry_surface(&cl, 2, &mut |surf| surf == piece),
            "depth 2 노드의 분할 조각 표면을 주사해야 한다(양성)"
        );
        assert!(
            !crate::analyze::any_long_retry_surface(&cl, 3, &mut |surf| surf == piece),
            "depth 3 노드는 분할하지 않아야 한다(음성)"
        );
        let short = format!("1. {piece} 2. 짧다");
        assert!(
            !crate::analyze::any_long_retry_surface(&short, 0, &mut |surf| surf == piece),
            "90어절 이하 노드는 분할하지 않아야 한다(음성)"
        );
    }

    #[test]
    fn inv10_delta_rule_filter_zero_fn_and_primary_invariance() {
        let base_kb = r#"{"version":1,"nouns":[{"noun":"안전관리자"}],"substitutions":[{"find":"차임액","to":"차임"}]}"#;
        let next_kb = r#"{"version":1,"nouns":[{"noun":"안전관리자"},{"noun":"총괄책임관"}],"substitutions":[{"find":"차임액","to":"차임"},{"find":"임차자","to":"임차인"}]}"#;

        let snap_old = RuleTableSnapshot::from_json_pair(None, Some(base_kb)).unwrap();
        let snap_new = RuleTableSnapshot::from_json_pair(None, Some(next_kb)).unwrap();
        let filter = DeltaRuleFilter::between(&snap_old, &snap_new);

        assert_eq!(
            filter.delta_stems(),
            &["임차자".to_string(), "총괄책임관".to_string()]
        );

        // 양성(Positive, INV-10): 신규·수정 규칙 어간(`임차자`, `총괄책임관`, 조사 결합 `임차자는`) 포함 문장은 반드시 true
        assert!(filter.may_affect("임차자는 차임을 지급하여야 한다."));
        assert!(filter.may_affect("사업주는 총괄책임관을 지정하여야 한다."));
        assert!(filter.may_affect("① 임차자가 요청한 경우 시장은 지원할 수 있다."));

        // 음성(Negative, INV-10): ΔR 어간이 전혀 없는 문장(기존 미변경 규칙 `차임액` 포함 문장 포함)은 false
        assert!(!filter.may_affect("사업자는 안전기준을 준수하여야 한다."));
        assert!(!filter.may_affect("차임액은 대통령령으로 정한다."));
        assert!(
            !DeltaRuleFilter::between(&snap_new, &snap_new).may_affect("임차자는 신고하여야 한다.")
        );

        // 음성 2(폴백 불변성): 1차 파싱 직접 성공 문장은 kb_term_rules 표가 바뀌어도 출력이 100% 동일하고 primary_invariant == true
        let tbl_old = TermTable::from_json(base_kb).unwrap();
        let tbl_new = TermTable::from_json(next_kb).unwrap();
        let primary_sent = "사업자는 안전기준을 준수하여야 한다.";
        let out_old = analyze_text_with_table(primary_sent, false, &tbl_old);
        let out_new = analyze_text_with_table(primary_sent, false, &tbl_new);
        assert_eq!(
            out_old, out_new,
            "1차 성공 문장은 폴백 규칙표 변경에 100% 불변이어야 함"
        );

        let prov_pairs = analyze_text_with_prov_table(primary_sent, false, &tbl_new);
        assert_eq!(prov_pairs.len(), 1);
        let summary = UnitProvenanceSummary::from_text_and_prov12(primary_sent, prov_pairs[0].1);
        assert!(summary.is_primary_invariant());
        assert!(summary.used_cfg_terminals_mask != 0);
    }

    #[test]
    fn inv10_delta_rule_filter_cascade_preimages_and_loader_parity_issue26() {
        // 1) 양성(INV-10): 변경 없는 kb 치환 `임차자 -> 임차인` + 신규 kb 명사 `임차인` 추가 (캐스케이드 0-FN)
        let kb_v1 = r#"{"version":1,"nouns":[],"substitutions":[{"find":"임차자","to":"임차인"},{"find":"갑을","to":"병정"},{"find":"차임액","to":"차임"}]}"#;
        let kb_v2 = r#"{"version":1,"nouns":[{"noun":"임차인"},{"noun":"병정"}],"substitutions":[{"find":"임차자","to":"임차인"},{"find":"갑을","to":"병정"},{"find":"차임액","to":"차임"}]}"#;
        let s1 = RuleTableSnapshot::from_json_pair(None, Some(kb_v1)).unwrap();
        let s2 = RuleTableSnapshot::from_json_pair(None, Some(kb_v2)).unwrap();
        let f_add = DeltaRuleFilter::between(&s1, &s2);
        let f_del = DeltaRuleFilter::between(&s2, &s1);

        let tbl_v1 = TermTable::from_json(kb_v1).unwrap();
        let tbl_v2 = TermTable::from_json(kb_v2).unwrap();
        let (sub_text, _) = tbl_v2.apply("임차자는 신고하여야 한다");
        assert!(
            tbl_v2.match_nouns(&sub_text).contains("임차인")
                && !tbl_v1.match_nouns(&sub_text).contains("임차인"),
            "치환 후 명사 적중 집합이 실제로 달라지는 재현 케이스여야 함"
        );
        assert!(
            f_add.may_affect("임차자는 신고하여야 한다"),
            "변경 없는 치환 임차자->임차인 뒤 신규 명사 임차인이 적중하는 문장은 may_affect==true 여야 함"
        );
        assert!(
            f_del.may_affect("임차자는 신고하여야 한다"),
            "삭제 방향(v2->v1) 대칭 캐스케이드도 may_affect==true 여야 함"
        );
        assert!(
            f_add.may_affect("갑을은 대통령령으로 정하는 바에 따른다"),
            "변경 없는 치환 갑을->병정 뒤 신규 명사 병정이 적중하는 문장도 may_affect==true 여야 함"
        );
        // 음성(INV-10): 무관한 미변경 치환 `차임액 -> 차임`은 `임차인`·`병정`을 만들 수 없으므로 false 유지
        assert!(
            !f_add.may_affect("차임액은 대통령령으로 정한다."),
            "무관한 미변경 치환 어간까지 과잉 포함되면 안 됨"
        );

        // 2) 양성(INV-10): 표 간 3단 체이닝
        // (2a) 원문에 `특례신청인`/`특례수급권자`가 전혀 없는 `특례신청자` -> norm 치환 `특례신청인` -> kb 치환 `특례수급권자` -> 신규 kb 명사 `특례수급권자`
        // (2b) `OE_TAILS` 닫힘(`특례신청인외에는 -> 특례신청인 외에는` => `특례신청인외에도 -> 특례신청인 외에도`)으로만 kb 치환 경계가 열리는 3단 경로
        let norm_base = r#"{"nouns":[],"rules":[{"find":"특례신청자","to":"특례신청인"},{"find":"특례신청인외에는","to":"특례신청인 외에는"}]}"#;
        let kb_chain_v1 = r#"{"version":1,"nouns":[],"substitutions":[{"find":"특례신청인","to":"특례수급권자"}]}"#;
        let kb_chain_v2 = r#"{"version":1,"nouns":[{"noun":"특례수급권자"}],"substitutions":[{"find":"특례신청인","to":"특례수급권자"}]}"#;
        let sc1 = RuleTableSnapshot::from_json_pair(Some(norm_base), Some(kb_chain_v1)).unwrap();
        let sc2 = RuleTableSnapshot::from_json_pair(Some(norm_base), Some(kb_chain_v2)).unwrap();
        let f_chain = DeltaRuleFilter::between(&sc1, &sc2);
        assert!(
            f_chain.delta_stems().contains(&"특례신청자".to_string()),
            "3단 역방향 전상으로 norm find 어간 `특례신청자`가 delta_stems 에 포함되어야 함: {:?}",
            f_chain.delta_stems()
        );
        assert!(
            f_chain.may_affect("특례신청자가 신고하여야 한다."),
            "원문에 신규 명사·kb find 가 전혀 없는 norm -> kb_sub -> 신규 kb 명사 3단 체이닝도 0-FN 이어야 함"
        );
        assert!(
            f_chain.may_affect("특례신청인외에도 신고하여야 한다."),
            "norm(OE_TAILS 닫힘) -> kb 치환 -> 신규 kb 명사 3단 캐스케이드도 0-FN 이어야 함"
        );

        // 3) 양성(INV-10): 복문 절 분리(`clause_end_fix`: `신고하며,` -> `신고한다`) 후 규칙 적중
        let norm_clause_v1 = r#"{"nouns":[],"rules":[]}"#;
        let norm_clause_v2 = r#"{"nouns":[],"rules":[{"find":"신고한다","to":"보고한다"}]}"#;
        let scl1 = RuleTableSnapshot::from_json_pair(Some(norm_clause_v1), None).unwrap();
        let scl2 = RuleTableSnapshot::from_json_pair(Some(norm_clause_v2), None).unwrap();
        let f_clause = DeltaRuleFilter::between(&scl1, &scl2);
        assert!(
            f_clause.may_affect("사업자는 지체 없이 신고하며, 장관은 이를 공고한다."),
            "clauses()의 clause_end_fix 변환 후 매칭되는 어간도 0-FN 이어야 함"
        );

        // 3b) 양성·음성(INV-10, Round 2 차단 1): 쉼표가 전혀 없는 장문(`clauses_long` `clause_end_fix`)과
        //     세미콜론 균형 분할(`split_comma_chunks` `, ` 재결합) 복구 표면에서도 0-FN 보장
        let filler_48 = (0..24)
            .map(|i| format!("제{}항의 요건", i + 1))
            .collect::<Vec<_>>()
            .join(" ");
        let tail_48 = (0..24)
            .map(|i| format!("제{}호의 서류", i + 1))
            .collect::<Vec<_>>()
            .join(" ");
        let long_nocomma = format!(
            "사업자는 {filler_48} 관할청에 지체 없이 신고하며 장관은 {tail_48} 이를 검토하여 공고한다."
        );
        assert!(
            !long_nocomma.contains(',') && !long_nocomma.contains("신고한다"),
            "원문에는 쉼표와 종결형 `신고한다`가 없어야 함"
        );
        let long_parts = lexer::clauses_long(long_nocomma.trim_end_matches('.'));
        assert!(
            long_parts.len() >= 2 && long_parts.iter().any(|p| p.contains("신고한다")),
            "clauses_long 이 무쉼표 장문의 `신고하며` 를 `신고한다` 조각으로 실제로 변환해야 함: {long_parts:?}"
        );
        assert!(
            f_clause.may_affect(&long_nocomma),
            "무쉼표 장문의 clauses_long(clause_end_fix) 파생 표면 어간도 may_affect==true 여야 함 (0-FN)"
        );
        let long_art_header = format!("제12조(특례) {long_nocomma}");
        assert!(
            f_clause.may_affect(&long_art_header),
            "조문 제목이 붙은 무쉼표 장문도 may_affect==true 여야 함"
        );
        let norm_unrelated =
            RuleTableSnapshot::from_json_pair(Some(r#"{"nouns":[],"rules":[{"find":"폐지한다","to":"취소한다"}]}"#), None)
                .unwrap();
        let f_unrelated = DeltaRuleFilter::between(&scl1, &norm_unrelated);
        assert!(
            !f_unrelated.may_affect(&long_nocomma),
            "무쉼표 장문에 어떤 파생 표면으로도 나타나지 않는 무관 규칙은 false 여야 함"
        );

        // `split_comma_chunks(..., 55)` 세미콜론 -> `, ` 재결합 표면 대조
        let semi_seg_a = format!("사업자는 {filler_48} 갑");
        let semi_seg_b = "을의 기준";
        let semi_seg_c = format!("장관은 {tail_48} 이를 승인한다");
        let long_semicolon = format!("{semi_seg_a};   {semi_seg_b}; {semi_seg_c}.");
        assert!(!long_semicolon.contains("갑, 을"));
        let norm_rejoin = RuleTableSnapshot::from_json_pair(
            Some(r#"{"nouns":[],"rules":[{"find":"갑, 을","to":"갑과 을"}]}"#),
            None,
        )
        .unwrap();
        let f_rejoin = DeltaRuleFilter::between(&scl1, &norm_rejoin);
        assert!(
            f_rejoin.may_affect(&long_semicolon),
            "split_comma_chunks 의 `;` -> `, ` 재결합 표면에서 적중하는 규칙도 0-FN 이어야 함"
        );
        assert!(!f_unrelated.may_affect(&long_semicolon));

        // 4) 음성/오류 대조(INV-10): 스냅샷 파서는 런타임 로더와 동일하게 스키마·버전·중복 오류를 거부해야 함
        for bad_kb in [
            r#"{"version":2,"nouns":[],"substitutions":[]}"#,
            r#"{"version":"1","nouns":[],"substitutions":[]}"#,
            r#"{"version":1,"nouns":"not-an-array"}"#,
            r#"{"version":1,"nouns":[{"noun":"중복명사"},{"noun":"중복명사"}]}"#,
            r#"{"version":1,"substitutions":[{"find":"동일어","to":"갑"},{"find":"동일어","to":"을"}]}"#,
            r#"{"version":1}"#,
        ] {
            assert!(
                RuleTableSnapshot::from_json_pair(None, Some(bad_kb)).is_err(),
                "깨진 kb_term_rules.json 은 조용히 무시되지 않고 Err 여야 함: {bad_kb}"
            );
        }
        for bad_norm in [
            r#"{"nouns":[],"rules":"bad"}"#,
            r#"{"nouns":[{"noun":"중복"},{"noun":"중복"}],"rules":[]}"#,
            r#"{"nouns":[],"rules":[{"find":"중복","to":"갑"},{"find":"중복","to":"을"}]}"#,
        ] {
            assert!(
                RuleTableSnapshot::from_json_pair(Some(bad_norm), None).is_err(),
                "깨진 norm_rules.json 은 조용히 무시되지 않고 Err 여야 함: {bad_norm}"
            );
        }
    }
}
