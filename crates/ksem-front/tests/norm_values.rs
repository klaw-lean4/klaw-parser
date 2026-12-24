//! `tests/norm_values.tsv` 의 문장을 읽어 양상·주체·목적어·서술어 값을 정답과 견준다 (#43, #52).
//! `tests/sentences.txt` 회귀는 읽혔는지(`ok`)만 보므로, 주체가 사라져도 걸리지 않는다.
//! 첫째 읽기(`ir[0]`)만 보면 동점 최상위 후보(`ir[1..]`)의 주체 누락·오분류가 가려지므로
//! 절마다 최상위 동점 읽기(`ir` 배열 전건)를 빠짐없이 대조한다.

use serde_json::{json, Value};

const TABLE: &str = include_str!("../../../tests/norm_values.tsv");

/// 한 읽기의 (양상, 주체, 목적어, 서술어)
type Values = [String; 4];

/// 한 절의 동점 최상위 읽기 목록 (`ir[0..readings]`)
type ClauseReadings = Vec<Values>;

struct Case {
    issue: String,
    text: String,
    clauses: Vec<ClauseReadings>,
}

fn parse_clause_readings(line_no: usize, raw_cols: [&str; 4]) -> Result<ClauseReadings, String> {
    let mut split_cols: [Vec<&str>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut arity = 1usize;
    for (idx, col) in raw_cols.iter().enumerate() {
        let parts: Vec<&str> = col.split('|').map(str::trim).collect();
        if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
            return Err(format!(
                "{line_no}번째 줄: 빈 동점 후보가 있음(값이 없으면 '-')"
            ));
        }
        if parts.len() > 1 {
            if arity == 1 {
                arity = parts.len();
            } else if parts.len() != arity {
                return Err(format!(
                    "{line_no}번째 줄: 동점 후보 개수가 열마다 다름({arity} vs {})",
                    parts.len()
                ));
            }
        }
        split_cols[idx] = parts;
    }
    let mut readings = Vec::with_capacity(arity);
    for r_idx in 0..arity {
        let pick = |c_idx: usize| -> String {
            let parts = &split_cols[c_idx];
            parts[if parts.len() == 1 { 0 } else { r_idx }].to_string()
        };
        readings.push([pick(0), pick(1), pick(2), pick(3)]);
    }
    Ok(readings)
}

fn parse_table(table: &str) -> Result<Vec<Case>, String> {
    let mut cases: Vec<Case> = Vec::new();
    for (i, line) in table.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let [issue, text, modality, subj, obj, verb] = cols[..] else {
            return Err(format!(
                "{}번째 줄: 열이 6개가 아니라 {}개",
                i + 1,
                cols.len()
            ));
        };
        if cols.iter().any(|c| c.trim().is_empty()) {
            return Err(format!("{}번째 줄: 빈 칸이 있음(값이 없으면 '-')", i + 1));
        }
        let readings = parse_clause_readings(i + 1, [modality, subj, obj, verb])?;
        match cases.last_mut() {
            Some(c) if c.text == text => c.clauses.push(readings),
            _ => cases.push(Case {
                issue: issue.into(),
                text: text.into(),
                clauses: vec![readings],
            }),
        }
    }
    if cases.is_empty() {
        return Err("표에 문장이 없음".into());
    }
    Ok(cases)
}

fn extract_clause_readings(res: &Value) -> Result<Vec<ClauseReadings>, String> {
    let clauses = res["out"]
        .as_array()
        .ok_or_else(|| format!("out 없음: {res}"))?;
    if clauses.is_empty() {
        return Err(format!("절(out)이 비어 있음: {res}"));
    }
    clauses
        .iter()
        .map(|c| {
            if c["ok"] != json!(true) {
                return Err(format!("읽지 못한 절: {c}"));
            }
            let refs = c["refs"]
                .as_array()
                .ok_or_else(|| format!("refs 없음: {c}"))?;
            let mut ref_strs = Vec::with_capacity(refs.len());
            for r in refs {
                let s = r
                    .as_str()
                    .ok_or_else(|| format!("refs 원소가 문자열이 아님: {c}"))?;
                ref_strs.push(s);
            }
            let irs = c["ir"]
                .as_array()
                .ok_or_else(|| format!("ir 배열 없음: {c}"))?;
            if irs.is_empty() {
                return Err(format!("최상위 읽기(ir)가 비어 있음: {c}"));
            }
            let declared_readings = c["readings"]
                .as_u64()
                .ok_or_else(|| format!("readings 개수 없음: {c}"))?;
            if declared_readings != irs.len() as u64 {
                return Err(format!(
                    "readings 개수({declared_readings})와 ir 길이({}) 불일치: {c}",
                    irs.len()
                ));
            }
            let mut clause_readings = Vec::with_capacity(irs.len());
            for ir in irs {
                let value = |key: &str| match &ir[key] {
                    Value::String(s) if !s.is_empty() => ref_strs
                        .iter()
                        .enumerate()
                        .fold(s.clone(), |acc, (k, r)| acc.replace(&format!("⟦R{k}⟧"), r)),
                    _ => "-".to_string(),
                };
                clause_readings.push([value("mod"), value("subj"), value("obj"), value("verb")]);
            }
            Ok(clause_readings)
        })
        .collect()
}

/// 문장을 읽어 절마다 동점 최상위 읽기(`ir` 전건)의 값을 낸다. 읽지 못한 절이나 빈 `ir`은 오류다.
fn read_values(text: &str) -> Result<Vec<ClauseReadings>, String> {
    let req = json!({"op": "text", "text": text, "article": false});
    let res: Value =
        serde_json::from_str(&ksem_front::handle(&req.to_string())).map_err(|e| e.to_string())?;
    extract_clause_readings(&res)
}

fn mismatches(cases: &[Case]) -> Vec<String> {
    cases
        .iter()
        .filter_map(|c| {
            let got = read_values(&c.text);
            (got.as_ref() != Ok(&c.clauses)).then(|| {
                format!(
                    "#{} {}\n  정답: {:?}\n  실제: {got:?}",
                    c.issue, c.text, c.clauses
                )
            })
        })
        .collect()
}

#[test]
fn norm_values_match_table() {
    let cases = parse_table(TABLE).expect("norm_values.tsv");
    let bad = mismatches(&cases);
    assert!(
        bad.is_empty(),
        "{}문장 가운데 {}문장이 다름\n{}",
        cases.len(),
        bad.len(),
        bad.join("\n")
    );
}

/// 음성 대조: 값 하나나 절 수만 달라도 잡고, 빈 표와 깨진 줄은 통과시키지 않는다.
#[test]
fn wrong_values_and_broken_tables_are_rejected() {
    let line = |v: &str| format!("0\t모든 사람은 신고를 하여야 한다.\t{v}\n");
    let right = line("OBL\t모든 사람\t신고\t하");
    assert!(mismatches(&parse_table(&right).unwrap()).is_empty());
    for wrong in [
        "PROH\t모든 사람\t신고\t하",
        "OBL\t-\t신고\t하",
        "OBL\t모든 사람\t-\t하",
        "OBL\t모든 사람\t신고\t-",
    ] {
        assert_eq!(
            mismatches(&parse_table(&line(wrong)).unwrap()).len(),
            1,
            "{wrong}"
        );
    }
    assert_eq!(
        mismatches(&parse_table(&right.repeat(2)).unwrap()).len(),
        1,
        "절 수"
    );

    assert!(parse_table("# 설명만\n").is_err());
    assert!(parse_table("0\t문장\tOBL\t주체\t목적어\n").is_err());
    assert!(parse_table("0\t문장\tOBL\t\t목적어\t하\n").is_err());
}

/// INV-10 양성·음성 대조: 동점 최상위 읽기(`ir[0..readings]`) 전건을 검사해 `ir[1..]` 변이나
/// 부분 기대(`ir[0]`만 일치), 순서 역전, 여분 후보, 빈 `ir`/`readings` 불일치를 모두 거절한다.
#[test]
fn inv10_tied_best_readings_oracle_checks_all_top_candidates_and_fails_closed() {
    let tie_line = |subj: &str| {
        format!("43\t사람이든지 법인이든지 관계없이 신고를 하여야 한다.\tOBL\t{subj}\t신고\t하\n")
    };

    // 양성 대조: 동점 최상위 읽기 2건(`-` 및 `(사람 또는 법인)`)을 모두 명시하면 일치한다.
    let exact_tie = tie_line("- | (사람 또는 법인)");
    assert!(
        mismatches(&parse_table(&exact_tie).unwrap()).is_empty(),
        "동점 최상위 읽기 2건 정합 실패"
    );

    // 음성 대조:
    // 1) `ir[0]`만 적고 `ir[1]`을 빠뜨린 경우(기존 validNB-1 사각지대)
    // 2) `ir[0]`은 맞지만 `ir[1]` 값이 틀린 경우
    // 3) `ir[0]`이 틀리고 `ir[1]`만 맞는 경우
    // 4) 동점 후보 순서가 뒤바뀌거나 존재하지 않는 3번째 동점 후보를 적은 경우
    for bad_subj in [
        "-",
        "(사람 또는 법인)",
        "- | 사람",
        "법인 | (사람 또는 법인)",
        "(사람 또는 법인) | -",
        "- | (사람 또는 법인) | 국가",
    ] {
        let cases = parse_table(&tie_line(bad_subj)).unwrap();
        assert_eq!(
            mismatches(&cases).len(),
            1,
            "동점 오라클이 불완전·오류 기대값 {bad_subj:?} 를 통과시킴"
        );
    }

    // 단일 최상위 읽기 문장에 거짓 2번째 동점 후보를 적으면 거절된다.
    let single_with_extra =
        parse_table("43\t누구든지 신고를 하여야 한다.\tOBL\t누구 | -\t신고\t하\n").unwrap();
    assert_eq!(mismatches(&single_with_extra).len(), 1);

    // 다열 동점 표기 양성·음성 대조 및 빈 동점 조각 거절.
    let aligned = parse_table("0\t문장\tOBL | PERM\t시장 | 군수\t신고\t하\n").unwrap();
    assert_eq!(
        aligned[0].clauses[0],
        vec![
            ["OBL", "시장", "신고", "하"].map(String::from),
            ["PERM", "군수", "신고", "하"].map(String::from),
        ]
    );
    assert!(parse_table("0\t문장\tOBL\t- | \t신고\t하\n").is_err());
    assert!(parse_table("0\t문장\tOBL\t | -\t신고\t하\n").is_err());
    assert!(parse_table("0\t문장\tOBL | PROH\t시장 | 군수 | 도지사\t신고\t하\n").is_err());

    // `extract_clause_readings` 단위 양성·음성 대조 (참조 치환 전건 적용 및 공허/불일치 fail-closed).
    let ok_tie_json = json!({
        "out": [{
            "ok": true,
            "refs": ["제1항"],
            "readings": 2,
            "ir": [
                {"mod": "OBL", "subj": null, "obj": "⟦R0⟧ 신고", "verb": "하"},
                {"mod": "OBL", "subj": "(사람 또는 법인)", "obj": "⟦R0⟧ 신고", "verb": "하"}
            ],
            "alt": [
                {"mod": "DECL", "subj": "하위후보", "obj": "무시", "verb": "하"}
            ]
        }]
    });
    assert_eq!(
        extract_clause_readings(&ok_tie_json).unwrap(),
        vec![vec![
            ["OBL", "-", "제1항 신고", "하"].map(String::from),
            ["OBL", "(사람 또는 법인)", "제1항 신고", "하"].map(String::from),
        ]]
    );

    for bad_json in [
        json!({"out": []}),
        json!({"out": [{"ok": true, "refs": [], "readings": 0, "ir": []}]}),
        json!({"out": [{"ok": true, "refs": [], "readings": 1, "ir": [
            {"mod": "OBL", "subj": "시장", "obj": "신고", "verb": "하"},
            {"mod": "OBL", "subj": null, "obj": "신고", "verb": "하"}
        ]}]}),
    ] {
        assert!(
            extract_clause_readings(&bad_json).is_err(),
            "공허·불일치 JSON 이 통과됨: {bad_json}"
        );
    }
}
