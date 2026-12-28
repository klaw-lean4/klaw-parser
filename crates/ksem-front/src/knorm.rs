//! `ksem/knorm.py` + `ksem/norm_rules.json` 의 Rust 포팅 (#273).
//! 문장층이 읽지 못한 문장에만 적용하는 표기 바로잡기 규칙 표.
use crate::py::{self, re};
use fancy_regex::Regex;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

const NORM_RULES_JSON: &str = include_str!("../norm_rules.json");

/// `knorm` 규칙 표 적재 결과 및 탈락 항목 집계 (#11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LoadReport {
    pub loaded_nouns: usize,
    pub dropped_nouns: usize,
    pub loaded_rules: usize,
    pub dropped_rules: usize,
}

pub struct Table {
    pub nouns: HashSet<String>,
    to: BTreeMap<String, String>,
    rx: Option<Regex>,
    pub report: LoadReport,
}

fn is_han(c: char) -> bool {
    ('가'..='힣').contains(&c)
}

impl Table {
    pub fn try_from_json(raw: &str) -> Result<Self, String> {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let v: serde_json::Value = serde_json::from_str(raw)
            .map_err(|e| format!("ksem/norm_rules.json 파싱 실패: {e}"))?;
        let Some(obj) = v.as_object() else {
            return Err("ksem/norm_rules.json 최상위는 JSON 객체여야 합니다".into());
        };
        let mut report = LoadReport::default();
        let mut nouns = HashSet::new();
        match obj.get("nouns") {
            Some(serde_json::Value::Array(arr)) => {
                for item in arr {
                    let Some(item_obj) = item.as_object() else {
                        return Err("norm_rules.json nouns 항목은 JSON 객체여야 합니다".into());
                    };
                    let Some(n) = item_obj.get("noun").and_then(|x| x.as_str()) else {
                        return Err(
                            "norm_rules.json nouns 항목에 문자열 noun 필드가 없습니다".into()
                        );
                    };
                    if !n.trim().is_empty()
                        && !py::strip(n).is_empty()
                        && !n
                            .chars()
                            .any(|c| c.is_whitespace() || py::is_space(c) || c == ',')
                    {
                        if !nouns.insert(n.to_string()) {
                            return Err(format!("norm_rules.json 중복 noun: {n:?}"));
                        }
                        report.loaded_nouns += 1;
                    } else {
                        report.dropped_nouns += 1;
                    }
                }
            }
            Some(_) => return Err("norm_rules.json nouns 필드는 배열이어야 합니다".into()),
            None => return Err("norm_rules.json nouns 필드가 없습니다".into()),
        }
        let mut to: BTreeMap<String, String> = BTreeMap::new();
        match obj.get("rules") {
            Some(serde_json::Value::Array(arr)) => {
                for item in arr {
                    let Some(item_obj) = item.as_object() else {
                        return Err("norm_rules.json rules 항목은 JSON 객체여야 합니다".into());
                    };
                    let (Some(f), Some(t)) = (
                        item_obj.get("find").and_then(|x| x.as_str()),
                        item_obj.get("to").and_then(|x| x.as_str()),
                    ) else {
                        return Err(
                            "norm_rules.json rules 항목에 문자열 find/to 필드가 없습니다".into(),
                        );
                    };
                    // 빈 find 는 전 위치 빈 매치를 만들고, find == to 는 쓴 규칙으로 기록되며
                    // 공백 정규화까지 유발한다. 앞뒤 공백 포함 find·to 도 항등 치환·경계
                    // 검사 누락으로 같은 오작동을 하므로 `kterm`과 같은 조건으로 거른다
                    // (#885, #893).
                    if f.is_empty()
                        || t.is_empty()
                        || f != f.trim()
                        || t != t.trim()
                        || f != py::strip(f)
                        || t != py::strip(t)
                        || f == t
                    {
                        report.dropped_rules += 1;
                        continue;
                    }
                    if let Some(prev) = to.get(f) {
                        return Err(format!(
                            "norm_rules.json 중복 find: {f:?} (기존 {prev:?}, 신규 {t:?})"
                        ));
                    }
                    to.insert(f.to_string(), t.to_string());
                    report.loaded_rules += 1;
                }
            }
            Some(_) => return Err("norm_rules.json rules 필드는 배열이어야 합니다".into()),
            None => return Err("norm_rules.json rules 필드가 없습니다".into()),
        }
        // `…외에` 띄어쓰기 규칙은 어간마다 코퍼스에서 본 꼬리(`는`/`도`)만 열거돼 있어
        // 같은 어간의 다른 꼬리 조합이 샌다 (#835, #885). 표에 있는 어간에 한해
        // `외에`/`이외에` × 생산적 조사 꼬리와 관형격 `외의`/`이외의` 를 모두 닫아 넣는다.
        // 어간을 일반화하지 않으므로 `해외에` 같은 다른 낱말은 건드리지 않는다.
        const OE_ADV_BASES: &[&str] = &["외에", "이외에"];
        const OE_PARTICLES: &[&str] = &[
            "",
            "는",
            "도",
            "만",
            "까지",
            "라도",
            "조차",
            "마저",
            "의",
            "만은",
            "만도",
            "까지는",
            "까지도",
            "까지만",
            "조차도",
            "마저도",
            "라도는",
        ];
        let mut tails: Vec<String> = OE_ADV_BASES
            .iter()
            .flat_map(|b| OE_PARTICLES.iter().map(move |p| format!("{b}{p}")))
            .collect();
        tails.push("외의".to_string());
        tails.push("이외의".to_string());
        // 해시맵 순회 순서에 따라 먼저 들어간 값이 이기지 않도록 정렬된 집합으로 모으고,
        // `어리`·`어린이`처럼 `S`와 `S이` 어간이 함께 있을 때 더 구체적인 긴 어간이 먼저
        // 자기 `외에` 형태를 채우도록 길이 내림차순·사전순으로 닫는다.
        let mut stem_set: BTreeSet<String> = BTreeSet::new();
        for (f, t) in to.iter() {
            for tail in &tails {
                if let Some(stem) = f.strip_suffix(tail.as_str()) {
                    if !stem.is_empty() && t == &format!("{stem} {tail}") {
                        stem_set.insert(stem.to_string());
                    }
                }
            }
        }
        let mut stems: Vec<String> = stem_set.into_iter().collect();
        stems.sort_by(|a, b| {
            b.chars()
                .count()
                .cmp(&a.chars().count())
                .then_with(|| a.cmp(b))
        });
        for stem in stems {
            for tail in &tails {
                to.entry(format!("{stem}{tail}"))
                    .or_insert_with(|| format!("{stem} {tail}"));
            }
        }
        let mut keys: Vec<String> = to.keys().cloned().collect();
        keys.sort_by(|a, b| {
            b.chars()
                .count()
                .cmp(&a.chars().count())
                .then_with(|| a.cmp(b))
        });
        let rx = if keys.is_empty() {
            None
        } else {
            let pats: Vec<String> = keys
                .iter()
                .map(|f| {
                    let prefix = if f.chars().count() == 1 {
                        "(?<=[가-힣])"
                    } else {
                        ""
                    };
                    let suffix = if f.chars().last().is_some_and(is_han) {
                        "(?![가-힣])"
                    } else {
                        ""
                    };
                    format!("{prefix}{}{suffix}", fancy_regex::escape(f))
                })
                .collect();
            Some(re(&pats.join("|")))
        };
        Ok(Self {
            nouns,
            to,
            rx,
            report,
        })
    }

    pub(crate) fn rules_map(&self) -> &BTreeMap<String, String> {
        &self.to
    }

    fn from_json(raw: &str) -> Self {
        Self::try_from_json(raw).unwrap_or_else(|e| panic!("{e}"))
    }

    /// `(바꾼 글, 쓴 규칙의 find 목록)`. 걸리는 것이 없으면 `(s, [])`.
    pub fn apply(&self, s: &str) -> (String, Vec<String>) {
        let Some(rx) = &self.rx else {
            return (s.to_string(), Vec::new());
        };
        let mut out = String::with_capacity(s.len());
        let mut last = 0usize;
        let mut used: BTreeSet<String> = BTreeSet::new();
        for m in rx.find_iter(s) {
            let m = m.expect("knorm 정규식 실행");
            out.push_str(&s[last..m.start()]);
            let matched = m.as_str();
            used.insert(matched.to_string());
            out.push_str(&self.to[matched]);
            last = m.end();
        }
        if used.is_empty() {
            return (s.to_string(), Vec::new());
        }
        out.push_str(&s[last..]);
        (out, used.into_iter().collect())
    }

    /// 문장에 포함된 `nouns` 후보 어절(조사 부착 형태 포함)을 돌려준다 (#11).
    pub fn match_nouns(&self, s: &str) -> HashSet<String> {
        crate::kterm::match_noun_set(&self.nouns, s)
    }
}

pub static TABLE: LazyLock<Table> = LazyLock::new(|| Table::from_json(NORM_RULES_JSON));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oe_tail_variants_close_over_known_stems() {
        // #835: 표에 없는 꼬리 조합도 같은 어간이면 띄어 쓴다.
        for (input, want) in [
            ("경우외에도", "경우 외에도"),
            ("규정외에도", "규정 외에도"),
            ("사항외에도", "사항 외에도"),
            ("목적외에는", "목적 외에는"),
            ("비용외에도", "비용 외에도"),
            ("지역외에는", "지역 외에는"),
            ("사항이외에도", "사항 이외에도"),
            ("경우이외에는", "경우 이외에는"),
        ] {
            let (out, used) = TABLE.apply(input);
            assert_eq!(out, want, "{input}");
            assert_eq!(used, vec![input.to_string()], "{input}");
        }
    }

    #[test]
    fn oe_closure_does_not_touch_unknown_stems() {
        // 어간 일반화가 아니므로 다른 낱말의 `외에`는 그대로 둔다.
        for input in ["해외에", "실외에", "국내외에"] {
            let (out, used) = TABLE.apply(input);
            assert_eq!(out, input, "{input}");
            assert!(used.is_empty(), "{input}");
        }
    }

    #[test]
    fn oe_closure_closes_productive_particle_tails() {
        for (input, want) in [
            ("경우외에만", "경우 외에만"),
            ("경우외에까지", "경우 외에까지"),
            ("경우외에라도", "경우 외에라도"),
            ("경우외의", "경우 외의"),
            ("사항외에조차", "사항 외에조차"),
            ("사항이외에만", "사항 이외에만"),
            ("사항외에마저도", "사항 외에마저도"),
            ("규정이외의", "규정 이외의"),
        ] {
            let (out, used) = TABLE.apply(input);
            assert_eq!(out, want, "{input}");
            assert_eq!(used, vec![input.to_string()], "{input}");
        }
    }

    #[test]
    fn loader_filters_empty_and_identity_rules_and_closure_is_deterministic() {
        let raw = "\u{feff}{\"nouns\":[{\"noun\":\" \"},{\"noun\":\"토지 분할\"}],\"rules\":[\
            {\"find\":\"사항외에\",\"to\":\"사항 외에\"},\
            {\"find\":\"사항이외에\",\"to\":\"사항 이외에\"},\
            {\"find\":\"어리외에\",\"to\":\"어리 외에\"},\
            {\"find\":\"어린이외에\",\"to\":\"어린이 외에\"},\
            {\"find\":\"\",\"to\":\"빈\"},\
            {\"find\":\"같다\",\"to\":\"같다\"},\
            {\"find\":\" 신고\",\"to\":\"신고\"},\
            {\"find\":\"신고 \",\"to\":\"신고\"},\
            {\"find\":\"신고\",\"to\":\" 통지\"},\
            {\"find\":\" 신고\",\"to\":\"통지\"}\
        ]}";
        let t = Table::from_json(raw);
        assert!(t.nouns.is_empty(), "공백·다어절 명사가 필터링되어야 함");
        for _ in 0..10 {
            assert_eq!(t.apply("사항이외에는").0, "사항 이외에는");
            assert_eq!(t.apply("사항외에는").0, "사항 외에는");
            assert_eq!(t.apply("사항이외에조차").0, "사항 이외에조차");
            assert_eq!(t.apply("어린이외에는").0, "어린이 외에는");
        }
        // 빈 find 와 find == to 는 로드에서 빠져 매치·사용 기록·공백 정규화를 일으키지 않는다.
        assert_eq!(t.apply("같다"), ("같다".to_string(), vec![]));
        assert_eq!(t.apply("화 학"), ("화 학".to_string(), vec![]));
        // 앞뒤 공백 포함 규칙도 매치·사용 기록·공백 정규화를 일으키지 않는다 (#893).
        for input in [" 신고 ", "신고 ", " 신고한다"] {
            assert_eq!(
                t.apply(input),
                (input.to_string(), vec![]),
                "앞뒤 공백 규칙이 살아 있음: {input}"
            );
        }
    }
}
