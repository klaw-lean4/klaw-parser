//! 폴백 규칙표(`norm_rules.json`, `kb_term_rules.json`) 차집합(`ΔR`) 기반
//! 결정론적 Aho-Corasick 후보 문장 필터(`DeltaRuleFilter`) 및 경량 유닛 프로비넌스 요약 (#20).
//!
//! `ksem-front`에서 `knorm::TABLE` 과 `kterm::TABLE` 은 1차 파싱 실패(`!ok`) 시에만 호출된다.
//! 따라서 1차 파싱 직접 성공(`ok && !used_norm && !used_kb_term`) 유닛은 폴백 규칙표 변경에
//! 100% 불변이며, 실패(`!ok`) 또는 폴백 구제(`used_norm || used_kb_term`) 유닛 중에서도
//! 변경된 규칙(`ΔR`)의 리터럴 어간(`find`, `noun`, `외에` 어간)을 하나라도 포함하는 문장만
//! 재평가 후보(`may_affect == true`, 누락 0건 `0-FN`)가 된다. 단, 명사 매칭과 kb 치환은
//! 치환 **이후** 텍스트에서 일어나므로(#26), 변경 없는 치환이 만들어 낸 문자열에 새 규칙이
//! 걸리는 체이닝까지 어간에 포함해야 한다. `between`은 단계 순서
//! (norm 치환 → norm 명사 → kb 치환 → kb 명사)를 거슬러 생산자 치환의 `find`를 역방향
//! 도달 가능성으로 닫아 넣는다. 같은 표 안 치환끼리는 한 번의 정규식 패스라 캐스케이드하지
//! 않으므로 그 방향은 넣지 않는다(과잉 후보 방지).

use crate::karith;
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

/// 정규화된 폴백 규칙표(`norm_rules.json` + `kb_term_rules.json`) 스냅샷.
/// 키: `(계층태그, 리터럴어간, 규칙종류)` -> 값: 치환 대상(`to`, 명사는 `""`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleTableSnapshot {
    entries: BTreeMap<(String, String, &'static str), String>,
}

const OE_TAILS: &[&str] = &[
    "외에",
    "이외에",
    "외에는",
    "이외에는",
    "외에도",
    "이외에도",
    "외에만",
    "이외에만",
    "외에까지",
    "이외에까지",
    "외에라도",
    "이외에라도",
    "외에조차",
    "이외에조차",
    "외에마저",
    "이외에마저",
    "외에의",
    "이외에의",
    "외에만은",
    "이외에만은",
    "외에만도",
    "이외에만도",
    "외에까지는",
    "이외에까지는",
    "외에까지도",
    "이외에까지도",
    "외에까지만",
    "이외에까지만",
    "외에조차도",
    "이외에조차도",
    "외에마저도",
    "이외에마저도",
    "외에라도는",
    "이외에라도는",
    "외의",
    "이외의",
];

impl RuleTableSnapshot {
    pub fn empty() -> Self {
        Self::default()
    }

    /// `norm_rules.json` 및 `kb_term_rules.json` 원문(선택)에서 유효 규칙 스냅샷을 추출한다.
    ///
    /// 검증은 실제 로더(`knorm::Table::try_from_json`, `kterm::TermTable::from_json`)와
    /// 같은 조건으로 맞춘다(#26). 형식 오류·버전 불일치·중복을 조용히 무시하면 차집합이
    /// 부분집합이 되어 0-FN이 깨지므로, 로더가 오류를 내는 입력은 여기서도 오류다.
    /// 로더가 탈락시키는 무효 항목만 스냅샷에서도 제외한다.
    pub fn from_json_pair(norm_json: Option<&str>, kb_json: Option<&str>) -> Result<Self, String> {
        fn valid_noun(n: &str) -> bool {
            !n.trim().is_empty()
                && !py::strip(n).is_empty()
                && !n.chars().any(|c| c.is_whitespace() || py::is_space(c) || c == ',')
        }
        fn valid_sub(f: &str, t: &str) -> bool {
            !f.is_empty()
                && !t.is_empty()
                && f == f.trim()
                && t == t.trim()
                && f == py::strip(f)
                && t == py::strip(t)
                && f != t
        }
        let mut entries = BTreeMap::new();
        if let Some(raw) = norm_json {
            let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
            let v: serde_json::Value =
                serde_json::from_str(raw).map_err(|e| format!("norm_rules.json 파싱 실패: {e}"))?;
            let obj = v
                .as_object()
                .ok_or_else(|| "norm_rules.json 최상위는 객체여야 합니다".to_string())?;
            let nouns = obj
                .get("nouns")
                .ok_or_else(|| "norm_rules.json nouns 필드가 없습니다".to_string())?
                .as_array()
                .ok_or_else(|| "norm_rules.json nouns 필드는 배열이어야 합니다".to_string())?;
            for item in nouns {
                let n = item
                    .as_object()
                    .and_then(|o| o.get("noun"))
                    .and_then(|x| x.as_str())
                    .ok_or_else(|| {
                        "norm_rules.json nouns 항목에 문자열 noun 필드가 없습니다".to_string()
                    })?;
                if valid_noun(n) {
                    if entries
                        .insert(("norm_noun".into(), n.to_string(), "N"), String::new())
                        .is_some()
                    {
                        return Err(format!("norm_rules.json 중복 noun: {n:?}"));
                    }
                }
            }
            let rules = obj
                .get("rules")
                .ok_or_else(|| "norm_rules.json rules 필드가 없습니다".to_string())?
                .as_array()
                .ok_or_else(|| "norm_rules.json rules 필드는 배열이어야 합니다".to_string())?;
            for item in rules {
                let o = item.as_object();
                let (Some(f), Some(t)) = (
                    o.and_then(|o| o.get("find")).and_then(|x| x.as_str()),
                    o.and_then(|o| o.get("to")).and_then(|x| x.as_str()),
                ) else {
                    return Err(
                        "norm_rules.json rules 항목에 문자열 find/to 필드가 없습니다".into(),
                    );
                };
                if valid_sub(f, t) {
                    if entries
                        .insert(("norm_rule".into(), f.to_string(), "S"), t.to_string())
                        .is_some()
                    {
                        return Err(format!("norm_rules.json 중복 find: {f:?}"));
                    }
                    for tail in OE_TAILS {
                        if let Some(stem) = f.strip_suffix(tail) {
                            if !stem.is_empty() && t == format!("{stem} {tail}") {
                                entries.insert(
                                    ("norm_oe_stem".into(), stem.to_string(), "OE"),
                                    tail.to_string(),
                                );
                            }
                        }
                    }
                }
            }
        }
        if let Some(raw) = kb_json {
            let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
            let v: serde_json::Value = serde_json::from_str(raw)
                .map_err(|e| format!("kb_term_rules.json 파싱 실패: {e}"))?;
            let obj = v
                .as_object()
                .ok_or_else(|| "kb_term_rules.json 최상위는 객체여야 합니다".to_string())?;
            if let Some(ver) = obj.get("version") {
                match ver.as_u64() {
                    Some(1) => {}
                    Some(other) => {
                        return Err(format!(
                            "지원하지 않는 kb_term_rules.json version: {other}"
                        ));
                    }
                    None => {
                        return Err(
                            "kb_term_rules.json version 필드는 양의 정수(1)여야 합니다".into(),
                        );
                    }
                }
            }
            if obj.get("nouns").is_none() && obj.get("substitutions").is_none() {
                return Err(
                    "kb_term_rules.json 에 nouns 또는 substitutions 필드가 필요합니다".into(),
                );
            }
            if let Some(nouns) = obj.get("nouns") {
                let nouns = nouns.as_array().ok_or_else(|| {
                    "kb_term_rules.json nouns 필드는 배열이어야 합니다".to_string()
                })?;
                for item in nouns {
                    let n = item
                        .as_object()
                        .and_then(|o| o.get("noun"))
                        .and_then(|x| x.as_str())
                        .ok_or_else(|| {
                            "kb_term_rules.json nouns 항목에 문자열 noun 필드가 없습니다"
                                .to_string()
                        })?;
                    if valid_noun(n) {
                        if entries
                            .insert(("kb_noun".into(), n.to_string(), "N"), String::new())
                            .is_some()
                        {
                            return Err(format!("kb_term_rules.json 중복 noun: {n:?}"));
                        }
                    }
                }
            }
            if let Some(subs) = obj.get("substitutions") {
                let subs = subs.as_array().ok_or_else(|| {
                    "kb_term_rules.json substitutions 필드는 배열이어야 합니다".to_string()
                })?;
                for item in subs {
                    let o = item.as_object();
                    let (Some(f), Some(t)) = (
                        o.and_then(|o| o.get("find")).and_then(|x| x.as_str()),
                        o.and_then(|o| o.get("to")).and_then(|x| x.as_str()),
                    ) else {
                        return Err(
                            "kb_term_rules.json substitutions 항목에 문자열 find/to 필드가 없습니다"
                                .into(),
                        );
                    };
                    if valid_sub(f, t) {
                        if entries
                            .insert(("kb_sub".into(), f.to_string(), "S"), t.to_string())
                            .is_some()
                        {
                            return Err(format!("kb_term_rules.json 중복 find: {f:?}"));
                        }
                    }
                }
            }
        }
        Ok(Self { entries })
    }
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

/// 두 규칙표 스냅샷 사이의 대칭 차집합(`ΔR`) 리터럴 어간들로 구축한 결정론적 Aho-Corasick 필터 (#20).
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

    /// 두 스냅샷 간 추가·수정·삭제된 모든 규칙의 리터럴 어간(`find`, `noun`, `외에` 어간)으로 필터를 구축한다.
    ///
    /// 체이닝 폐쇄(#26): 명사 매칭·kb 치환은 치환 이후 텍스트에서 일어나므로, 변경 없는
    /// 치환 `A -> B`가 만든 `B`에 새 명사/규칙이 걸리면 원문에는 `B`가 없고 `A`만 있다.
    /// 그래서 Δ 어간마다 단계 순서(norm 치환 0 → norm 명사 1 → kb 치환 2 → kb 명사 3)를
    /// 거슬러, 그 어간과 겹치는 `to`를 만드는 앞 단계 생산자 치환의 `find`를 재귀적으로
    /// 어간에 닫아 넣는다. 겹침은 포함 관계뿐 아니라 경계 걸침(생산된 글자가 매칭의
    /// 일부가 되는 경우)까지 본다. 같은 표 치환끼리는 한 패스라 캐스케이드하지 않으므로
    /// 같은 단계 생산자는 넣지 않는다. `외에` 띄어쓰기 규칙은 어간×꼬리 전체 조합으로
    /// 닫혀 적용되므로(`knorm`) 생산자도 전 꼬리로 생성한다.
    pub fn between(old: &RuleTableSnapshot, new: &RuleTableSnapshot) -> Self {
        fn consumer_stage(tag: &str) -> u8 {
            match tag {
                "norm_rule" | "norm_oe_stem" => 0,
                "norm_noun" => 1,
                "kb_sub" => 2,
                _ => 3, // kb_noun
            }
        }
        fn overlaps(produced: &str, stem: &str) -> bool {
            if produced.contains(stem) || stem.contains(produced) {
                return true;
            }
            produced
                .char_indices()
                .skip(1)
                .any(|(i, _)| stem.starts_with(&produced[i..]))
                || stem
                    .char_indices()
                    .skip(1)
                    .any(|(i, _)| produced.starts_with(&stem[i..]))
        }
        let mut producers: BTreeSet<(u8, String, String)> = BTreeSet::new();
        for snap in [old, new] {
            for ((tag, stem, _), to) in &snap.entries {
                match tag.as_str() {
                    "norm_rule" => {
                        producers.insert((0, stem.clone(), to.clone()));
                    }
                    "kb_sub" => {
                        producers.insert((2, stem.clone(), to.clone()));
                    }
                    "norm_oe_stem" => {
                        for tail in OE_TAILS {
                            producers.insert((
                                0,
                                format!("{stem}{tail}"),
                                format!("{stem} {tail}"),
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut stems = BTreeSet::new();
        let mut queue: VecDeque<(String, u8)> = VecDeque::new();
        let mut visited: BTreeSet<(String, u8)> = BTreeSet::new();
        for (k, old_v) in &old.entries {
            if new.entries.get(k) != Some(old_v) {
                stems.insert(k.1.clone());
                queue.push_back((k.1.clone(), consumer_stage(&k.0)));
            }
        }
        for (k, new_v) in &new.entries {
            if old.entries.get(k) != Some(new_v) {
                stems.insert(k.1.clone());
                queue.push_back((k.1.clone(), consumer_stage(&k.0)));
            }
        }
        while let Some((stem, stage)) = queue.pop_front() {
            if !visited.insert((stem.clone(), stage)) {
                continue;
            }
            for (p_stage, find, to) in &producers {
                if *p_stage < stage && overlaps(to, &stem) {
                    stems.insert(find.clone());
                    queue.push_back((find.clone(), *p_stage));
                }
            }
        }
        Self::from_stems(stems)
    }

    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    pub fn delta_stems(&self) -> &[String] {
        &self.stems
    }

    /// 원문(또는 `clean` 정규화 텍스트)에 `ΔR` 어간이 단 하나라도 부분 문자열로 등장하면 `true`를 반환한다 (`0-FN`).
    pub fn may_affect(&self, text: &str) -> bool {
        if self.stems.is_empty() || text.is_empty() {
            return false;
        }
        // 원문과 clean 텍스트 양쪽을 단일 자동자로 주사해 공백/기호 정리 후 매칭되는 규칙까지 누락 0건(0-FN) 보장
        if self.scan_bytes(text.as_bytes()) {
            return true;
        }
        let cleaned = crate::lexer::clean(text, false);
        cleaned != text && self.scan_bytes(cleaned.as_bytes())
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
    fn inv10_delta_rule_filter_chaining_zero_fn() {
        // #26 양성: 변경 없는 kb 치환이 만든 문자열에 새 kb 명사가 걸리는 경우.
        let kb_old = r#"{"version":1,"nouns":[],"substitutions":[{"find":"임차자","to":"임차인"}]}"#;
        let kb_new = r#"{"version":1,"nouns":[{"noun":"임차인"}],"substitutions":[{"find":"임차자","to":"임차인"}]}"#;
        let f = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(None, Some(kb_old)).unwrap(),
            &RuleTableSnapshot::from_json_pair(None, Some(kb_new)).unwrap(),
        );
        assert!(f.may_affect("임차자는 신고하여야 한다"), "kb 치환→새 명사 체이닝 FN");
        let f_del = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(None, Some(kb_new)).unwrap(),
            &RuleTableSnapshot::from_json_pair(None, Some(kb_old)).unwrap(),
        );
        assert!(!f_del.may_affect("갑을은 신고하여야 한다"));
        assert!(f_del.may_affect("임차자는 신고하여야 한다"), "명사 삭제 체이닝 FN");
        assert!(!f.may_affect("사업자는 안전기준을 준수하여야 한다"));

        // 양성: norm 치환이 kb find를 만드는 표 간 체이닝.
        let norm = r#"{"nouns":[],"rules":[{"find":"갑을","to":"병정"}]}"#;
        let kb2_old = r#"{"version":1,"nouns":[],"substitutions":[]}"#;
        let kb2_new = r#"{"version":1,"nouns":[],"substitutions":[{"find":"병정","to":"정병"}]}"#;
        let f2 = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(Some(norm), Some(kb2_old)).unwrap(),
            &RuleTableSnapshot::from_json_pair(Some(norm), Some(kb2_new)).unwrap(),
        );
        assert!(f2.may_affect("갑을은 신고하여야 한다"), "norm 치환→새 kb find 체이닝 FN");
        assert!(!f2.may_affect("사업자는 안전기준을 준수하여야 한다"));

        // 양성: norm 치환이 새 norm 명사를 만드는 경우.
        let norm_old = r#"{"nouns":[],"rules":[{"find":"임차자","to":"임차인"}]}"#;
        let norm_new = r#"{"nouns":[{"noun":"임차인"}],"rules":[{"find":"임차자","to":"임차인"}]}"#;
        let f3 = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(Some(norm_old), None).unwrap(),
            &RuleTableSnapshot::from_json_pair(Some(norm_new), None).unwrap(),
        );
        assert!(f3.may_affect("임차자는 신고하여야 한다"), "norm 치환→새 norm 명사 FN");

        // 양성: 다단 체이닝 norm X->A, kb A->B, 새 kb 명사 B. 원문에는 X만 있다.
        let norm4 = r#"{"nouns":[],"rules":[{"find":"임차자","to":"임차인"}]}"#;
        let kb4_old = r#"{"version":1,"nouns":[],"substitutions":[{"find":"임차인","to":"세입자"}]}"#;
        let kb4_new = r#"{"version":1,"nouns":[{"noun":"세입자"}],"substitutions":[{"find":"임차인","to":"세입자"}]}"#;
        let f4 = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(Some(norm4), Some(kb4_old)).unwrap(),
            &RuleTableSnapshot::from_json_pair(Some(norm4), Some(kb4_new)).unwrap(),
        );
        assert!(f4.may_affect("임차자는 신고하여야 한다"), "다단 체이닝 FN");
        assert!(!f4.may_affect("사업자는 안전기준을 준수하여야 한다"));

        // 양성: 경계 걸침. 치환 결과(임차)가 새 명사(임차인)의 일부만 만든다.
        let kb5_old = r#"{"version":1,"nouns":[],"substitutions":[{"find":"임차자","to":"임차"}]}"#;
        let kb5_new = r#"{"version":1,"nouns":[{"noun":"임차인"}],"substitutions":[{"find":"임차자","to":"임차"}]}"#;
        let f5 = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(None, Some(kb5_old)).unwrap(),
            &RuleTableSnapshot::from_json_pair(None, Some(kb5_new)).unwrap(),
        );
        assert!(f5.may_affect("임차자인은 신고하여야 한다"), "경계 걸침 체이닝 FN");

        // 양성: 외에 띄어쓰기(norm)가 공백 포함 새 kb find를 만드는 경우와 꼬리 닫힘.
        let norm6 = r#"{"nouns":[],"rules":[{"find":"경우외에","to":"경우 외에"}]}"#;
        let kb6_old = r#"{"version":1,"nouns":[],"substitutions":[]}"#;
        let kb6_new = r#"{"version":1,"nouns":[],"substitutions":[{"find":"경우 외에","to":"경우를 제외하고"},{"find":"경우 외에도","to":"경우를 제외하고도"}]}"#;
        let f6 = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(Some(norm6), Some(kb6_old)).unwrap(),
            &RuleTableSnapshot::from_json_pair(Some(norm6), Some(kb6_new)).unwrap(),
        );
        assert!(f6.may_affect("경우외에는 신고하여야 한다"), "외에 띄어쓰기 체이닝 FN");
        assert!(f6.may_affect("경우외에도 신고하여야 한다"), "외에 꼬리 닫힘 체이닝 FN");

        // 음성(정밀도): 같은 kb 표 안 치환끼리는 한 패스라 캐스케이드하지 않는다.
        let kb7_old = r#"{"version":1,"nouns":[],"substitutions":[{"find":"갑을","to":"병정"}]}"#;
        let kb7_new = r#"{"version":1,"nouns":[],"substitutions":[{"find":"갑을","to":"병정"},{"find":"병정","to":"정병"}]}"#;
        let f7 = DeltaRuleFilter::between(
            &RuleTableSnapshot::from_json_pair(None, Some(kb7_old)).unwrap(),
            &RuleTableSnapshot::from_json_pair(None, Some(kb7_new)).unwrap(),
        );
        assert!(f7.may_affect("병정은 신고하여야 한다"));
        assert!(!f7.may_affect("갑을은 신고하여야 한다"), "같은 표 치환 캐스케이드 과잉 후보");
    }

    #[test]
    fn inv10_snapshot_validation_matches_loaders() {
        assert!(RuleTableSnapshot::from_json_pair(
            None,
            Some(r#"{"version":2,"nouns":[],"substitutions":[]}"#)
        )
        .is_err());
        assert!(RuleTableSnapshot::from_json_pair(
            None,
            Some(r#"{"version":1,"substitutions":[{"find":"갑을","to":"병정"},{"find":"갑을","to":"정병"}]}"#)
        )
        .is_err());
        assert!(RuleTableSnapshot::from_json_pair(Some(r#"{"nouns":[]}"#), None).is_err());
        assert!(RuleTableSnapshot::from_json_pair(None, Some(r#"{"version":1}"#)).is_err());
        let snap = RuleTableSnapshot::from_json_pair(
            Some(r#"{"nouns":[{"noun":"임차인"}],"rules":[{"find":"갑을","to":"병정"}]}"#),
            Some(r#"{"version":1,"nouns":[{"noun":"공백 포함"}],"substitutions":[]}"#),
        )
        .unwrap();
        let f = DeltaRuleFilter::between(&RuleTableSnapshot::empty(), &snap);
        assert!(f.may_affect("임차인은 신고하여야 한다"));
        assert!(!f.may_affect("공백 포함은 신고하여야 한다"));
    }
}
