//! `tests/norm_values.tsv` 의 문장을 읽어 양상·주체·목적어·서술어 값을 정답과 견준다 (#43).
//! `tests/sentences.txt` 회귀는 읽혔는지(`ok`)만 보므로, 주체가 사라져도 걸리지 않는다.

use serde_json::{json, Value};

const TABLE: &str = include_str!("../../../tests/norm_values.tsv");

/// 한 절의 (양상, 주체, 목적어, 서술어)
type Values = [String; 4];

struct Case {
    issue: String,
    text: String,
    clauses: Vec<Values>,
}

fn parse_table(table: &str) -> Result<Vec<Case>, String> {
    let mut cases: Vec<Case> = Vec::new();
    for (i, line) in table.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let [issue, text, modality, subj, obj, verb] = cols[..] else {
            return Err(format!("{}번째 줄: 열이 6개가 아니라 {}개", i + 1, cols.len()));
        };
        if cols.iter().any(|c| c.trim().is_empty()) {
            return Err(format!("{}번째 줄: 빈 칸이 있음(값이 없으면 '-')", i + 1));
        }
        let values = [modality, subj, obj, verb].map(str::to_string);
        match cases.last_mut() {
            Some(c) if c.text == text => c.clauses.push(values),
            _ => cases.push(Case { issue: issue.into(), text: text.into(), clauses: vec![values] }),
        }
    }
    if cases.is_empty() {
        return Err("표에 문장이 없음".into());
    }
    Ok(cases)
}

/// 문장을 읽어 절마다 첫째 읽기의 값을 낸다. 읽지 못한 절은 오류다.
fn read_values(text: &str) -> Result<Vec<Values>, String> {
    let req = json!({"op": "text", "text": text, "article": false});
    let res: Value = serde_json::from_str(&ksem_front::handle(&req.to_string())).map_err(|e| e.to_string())?;
    let clauses = res["out"].as_array().ok_or_else(|| format!("out 없음: {res}"))?;
    clauses
        .iter()
        .map(|c| {
            if c["ok"] != json!(true) {
                return Err(format!("읽지 못한 절: {c}"));
            }
            let refs = c["refs"].as_array().ok_or_else(|| format!("refs 없음: {c}"))?;
            let value = |key: &str| match &c["ir"][0][key] {
                Value::String(s) if !s.is_empty() => refs.iter().enumerate().fold(s.clone(), |s, (k, r)| {
                    s.replace(&format!("⟦R{k}⟧"), r.as_str().expect("refs 는 글"))
                }),
                _ => "-".to_string(),
            };
            Ok([value("mod"), value("subj"), value("obj"), value("verb")])
        })
        .collect()
}

fn mismatches(cases: &[Case]) -> Vec<String> {
    cases
        .iter()
        .filter_map(|c| {
            let got = read_values(&c.text);
            (got.as_ref() != Ok(&c.clauses))
                .then(|| format!("#{} {}\n  정답: {:?}\n  실제: {got:?}", c.issue, c.text, c.clauses))
        })
        .collect()
}

#[test]
fn norm_values_match_table() {
    let cases = parse_table(TABLE).expect("norm_values.tsv");
    let bad = mismatches(&cases);
    assert!(bad.is_empty(), "{}문장 가운데 {}문장이 다름\n{}", cases.len(), bad.len(), bad.join("\n"));
}

/// 음성 대조: 값 하나나 절 수만 달라도 잡고, 빈 표와 깨진 줄은 통과시키지 않는다.
#[test]
fn wrong_values_and_broken_tables_are_rejected() {
    let line = |v: &str| format!("0\t모든 사람은 신고를 하여야 한다.\t{v}\n");
    let right = line("OBL\t모든 사람\t신고\t하");
    assert!(mismatches(&parse_table(&right).unwrap()).is_empty());
    for wrong in ["PROH\t모든 사람\t신고\t하", "OBL\t-\t신고\t하", "OBL\t모든 사람\t-\t하", "OBL\t모든 사람\t신고\t-"] {
        assert_eq!(mismatches(&parse_table(&line(wrong)).unwrap()).len(), 1, "{wrong}");
    }
    assert_eq!(mismatches(&parse_table(&right.repeat(2)).unwrap()).len(), 1, "절 수");

    assert!(parse_table("# 설명만\n").is_err());
    assert!(parse_table("0\t문장\tOBL\t주체\t목적어\n").is_err());
    assert!(parse_table("0\t문장\tOBL\t\t목적어\t하\n").is_err());
}
