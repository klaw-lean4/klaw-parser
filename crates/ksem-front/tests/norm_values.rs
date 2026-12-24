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

/// 음성 앵커: 마지막 절 첫 읽기(`ir[0]`)의 주체는 `-`이고, 동점 전건(`ir[0..readings]`) 어디에도
/// 앞 절 주제(`lead = clauses[0][0][1]`)가 상속되어 있지 않아야 한다(상속 주체 부재).
/// 위반 사유가 있으면 그 메시지를, 충족하면 `None`을 돌려준다.
fn negative_anchor_violation(neg: &str, clauses: &[ClauseReadings]) -> Option<String> {
    let Some(last) = clauses.last() else {
        return Some(format!("음성 앵커에 절이 없음: {neg}"));
    };
    if last[0][1] != "-" {
        return Some(format!(
            "음성 앵커 기대값 불일치: {neg} (동점 전건 {last:?})"
        ));
    }
    let lead = &clauses[0][0][1];
    if !last.iter().all(|r| r[1] != *lead) {
        return Some(format!(
            "음성 앵커 상속 주체 부재 위반: {neg} (앞 절 주제 {lead}, 동점 전건 {last:?})"
        ));
    }
    None
}

/// INV-10 내용 기반 앵커: 행번호 고정 대신 문장 리터럴로 `-에는` 부사어 분절 상속(양성)과
/// 처분 가드·제3 행위자/대상 `-에는` 비분절 차단(음성) 대조 쌍이 표에 고정되어 있음을 검증한다.
#[test]
fn inv10_eneun_split_anchors_are_matched_by_content() {
    let cases = parse_table(TABLE).expect("norm_values.tsv");
    let find_case = |needle: &str| -> &Case {
        cases
            .iter()
            .find(|c| c.text == needle)
            .unwrap_or_else(|| panic!("표에서 문장 내용 앵커를 찾지 못함: {needle}"))
    };

    // 양성(부사어 `-에는` 분절 -> 앞 절 주제 상속, 복수·기관 주제 상속, 서류명 `납부서` 비-행위자 분절)
    for (pos, expected_subj) in [
        ("사업자는 신고하여야 하며, 행정처분을 신청한 다음에는 하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 그 다음에는 결과를 보고하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 이전 또는 다음에는 결과를 보고하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 정기 검사에는 자료를 제출하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 당사자 또는 관계인의 신청을 받은 다음에는 통보하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 납부서에는 금액을 기재하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 서류/자료에는 기재하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, (서류) 또는 자료에는 기재하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, (제1항의 경우) 그 다음에는 결과를 보고하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 서류(당사자가 제출한 서류를 말한다)에는 기재하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, (당사자) 또는 서류를 제출한 다음에는 보고하여야 한다.", "사업자"),
        ("사업자는 조사하여야 하며, 조사 결과에는 의견을 첨부하여야 한다.", "사업자"),
        ("시장/군수는 계획을 수립하여야 하며, 결과를 보고하여야 한다.", "시장/군수"),
        ("위원들은 회의에 참석하여야 하며, 직무를 성실히 수행하여야 한다.", "위원들"),
        ("관계 부처는 협의하여야 하며, 결과를 통보하여야 한다.", "관계 부처"),
        ("소관 부서는 자료를 검토하여야 하며, 결과를 통보하여야 한다.", "소관 부서"),
        ("위탁업체는 기준을 준수하여야 하며, 결과를 보고하여야 한다.", "위탁업체"),
        ("관계 본부는 협의하여야 하며, 결과를 통보하여야 한다.", "관계 본부"),
        ("소관 사업소는 자료를 검토하여야 하며, 결과를 통보하여야 한다.", "소관 사업소"),
        ("관계 사무소는 서류를 보관하여야 하며, 결과를 보고하여야 한다.", "관계 사무소"),
        ("소관 연구소는 시험을 실시하여야 하며, 결과를 통보하여야 한다.", "소관 연구소"),
        ("해당 지점은 장부를 비치하여야 하며, 결과를 보고하여야 한다.", "해당 지점"),
        ("기획실은 계획을 수립하여야 하며, 결과를 통보하여야 한다.", "기획실"),
        ("관계 팀은 협의하여야 하며, 결과를 통보하여야 한다.", "관계 팀"),
        ("전담반은 조사를 실시하여야 하며, 결과를 보고하여야 한다.", "전담반"),
        ("추진단은 기준을 수립하여야 하며, 결과를 통보하여야 한다.", "추진단"),
        ("사업자는 신고하여야 하며, 정기 검사 중에는 자료를 제출하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 정기 감사 중에는 자료를 제출하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 조사 중에는 자료를 제출하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 납부서 / 서류에는 금액을 기재하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 납부서/ 서류에는 금액을 기재하여야 한다.", "사업자"),
        ("시장 · 군수는 계획을 수립하여야 하며, 결과를 보고하여야 한다.", "시장 · 군수"),
        ("시장 / 군수는 계획을 수립하여야 하며, 결과를 보고하여야 한다.", "시장 / 군수"),
        ("신청인은 서류를 제출하여야 하며, 상대방의 동의를 받아야 한다.", "신청인"),
        ("사업자는 신고하여야 하며, 그들을 합산하여 보고하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 서면에는 서명하여야 한다.", "사업자"),
        ("사업자는 신고하여야 하며, 활동 중에는 자료를 제출하여야 한다.", "사업자"),
        ("제1항에 따른 시장 · 제2항에 따른 군수는 계획을 수립하여야 하며, 결과를 보고하여야 한다.", "제1항에 따른 시장 · 제2항에 따른 군수"),
        ("제1항에 따른 시장 / 제2항에 따른 군수는 계획을 수립하여야 하며, 결과를 보고하여야 한다.", "제1항에 따른 시장 / 제2항에 따른 군수"),
    ] {
        let c = find_case(pos);
        let last = c.clauses.last().unwrap();
        assert!(
            last.iter().all(|r| r[1] == expected_subj),
            "양성 앵커 기대값 불일치: {pos} (실제 동점 전건 {last:?})"
        );
        assert_eq!(
            read_values(pos).unwrap(),
            c.clauses,
            "양성 앵커 실측 불일치: {pos}"
        );
    }

    // 음성(처분 가드, 역순·혼합 병렬 `-에는`, 복수 접미 `들`, 기관 명칭 `부처`·`부서`·`업체`, 서류명 비-행위자 주제)
    for neg in [
        "사업자는 신고하여야 하며, 징계를 명한 다음에는 통지하여야 한다.",
        "사업자는 안전기준을 준수하여야 하며, 이를 위반하는 자에는 등록을 취소할 수 있다.",
        "신청인은 서류를 제출하여야 하며, 거짓으로 신청한 자에는 허가를 취소하여야 한다.",
        "사업자는 신고하여야 하며, 당사자에는 청문을 실시하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인에는 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 상대방에는 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 당사자·서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 또는 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 및 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자, 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 시장·서류에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 위반자·자료에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자·서류에는 기재하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 검사에는 자료를 제출하여야 한다.",
        "사업자는 신고하여야 하며, 당사자들에는 청문을 실시하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인들에는 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 신청인들에는 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 상대방들에는 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 자신들에는 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 위원들에는 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 당사자들 등에는 청문을 실시하여야 한다.",
        "위원들은 회의에 참석하여야 하며, 위원들의 직무를 정지할 수 있다.",
        "사업자는 신고하여야 하며, 관계 부처에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관계부처에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 소관 부서에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 담당부서에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 업체에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 등록된 업체에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 위탁업체에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 시공업체에는 통보하여야 한다.",
        "납부서는 5년간 보관하여야 하며, 사본을 제출하여야 한다.",
        "사업자는 신고하여야 하며, 당사자/서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 / 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자/서류에는 기재하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, (당사자) 또는 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, (당사자) 및 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, (당사자), 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, (당사자)·서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, (당사자)/서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자/(서류)에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 서류(당사자)에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 서류 또는 (당사자) 등에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, (당사자) 또는 서류에는 통보하여야 하고, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 이들에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 그들에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 저들에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 이분들에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 그분들에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 여러분에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 당신들에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 이들·서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 이들/서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, (이들) 또는 서류에는 기재하여야 한다.",
        "이들은 합산하여야 하며, 결과를 공고하여야 한다.",
        "사업자는 신고하여야 하며, 관계 본부에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 본부들에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 소관 사업소에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관계 사무소에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 소관 연구소에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 지점에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 소관 국에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 담당 과에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 기획실에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 담당실에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관계 팀에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 전담반에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 추진단에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 실·국·과에는 통보하여야 한다.",
        "조사 결과는 공고하여야 하며, 사본을 보관하여야 한다.",
        "법령 위반은 기록하여야 하며, 사본을 보관하여야 한다.",
        "나머지 반은 보관하여야 하며, 사본을 제출하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 /서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자/ 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 ·서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자· 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 · 서류에는 기재하여야 한다.",
        "사업자는 신고하여야 하며, 그들 모두에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 이들 모두에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 이들 중에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 모두에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 저들 모두에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 그들 전부에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 이들 일부에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 이들 대부분에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 그들 중에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 당사자 일부에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 시·군·구 중에는 통지하여야 한다.",
        "사업자는 신고하여야 하며, 관할 시·군·구에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 시·군·구에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 특별시·광역시·도에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 시·도에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 특별시에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 광역시에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 특별자치시에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 자치도에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 시·군에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 구·군에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 거래처에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 고객에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 시민에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 주민에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 금융감독원에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관할 시청에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 특별시청에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 이용객에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 방문객에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 농민에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 어민에는 통보하여야 한다.",
        "서류 / 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "서류 /시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "서류/ 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "서류 · 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "서류 ·시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "서류· 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "사업자 · 시장은 신고하여야 하며, 과태료를 부과할 수 있다.",
        "사업자 / 시장은 신고하여야 하며, 과태료를 부과할 수 있다.",
        "시장 · 군수는 계획을 수립하여야 하며, 시장의 승인을 받아야 한다.",
        "시장 / 군수는 계획을 수립하여야 하며, 시장의 승인을 받아야 한다.",
        "사업자는 신고하여야 하며, 읍·면·동에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 관할 읍·면·동에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 읍·면에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 통·리에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 읍에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 면에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 동에는 통보하여야 한다.",
        "사업자는 신고하여야 하며, 해당 리에는 통보하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인에게 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인에게는 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인에게도 심사 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인으로부터 의견을 들어야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인 등에게 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 상대방에게 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 상대방과 협의하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 그들에게 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 그들 등에게 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 이들에게 결과를 통지하여야 한다.",
        "위원은 직무를 수행하여야 하며, 자신에게 결과를 통지하여야 한다.",
        "위원은 직무를 수행하여야 하며, 자기에게 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 양측에게 결과를 통지하여야 한다.",
        "사업자는 신고하여야 하며, 쌍방에게 결과를 통지하여야 한다.",
        "신청인은 서류를 제출하여야 하며, 본인 · 상대방에게 결과를 통지하여야 한다.",
        "제1항에 따른 서류 · 제2항에 따른 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "제1항에 따른 서류 / 제2항에 따른 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "제1항에 따른 시장 · 제2항에 따른 군수는 계획을 수립하여야 하며, 시장의 승인을 받아야 한다.",
        "정기 검사 · 시장은 계획을 수립하여야 하며, 결과를 보고하여야 한다.",
        "시 소속 서류 · 군 소속 공무원은 직무를 수행하여야 하며, 결과를 보고하여야 한다.",
    ] {
        let c = find_case(neg);
        if let Some(violation) = negative_anchor_violation(neg, &c.clauses) {
            panic!("{violation}");
        }
        assert_eq!(
            read_values(neg).unwrap(),
            c.clauses,
            "음성 앵커 실측 불일치: {neg}"
        );
    }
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

    // 음성 앵커 합성 음성 대조: 동점 2번째(`ir[1]`)뿐 아니라 3번째 이후(`ir[2]`, arity3/arity4)에 앞 절 주제(`lead`)를
    // 심어도 전건 검사가 모두 거절한다(`last[0]` 또는 `last.get(1)`만 보던 약화 변이 사살).
    let neg_table = |last_subj: &str| {
        format!(
            "47\t사업자는 신고하여야 하며, 당사자에는 청문을 실시하여야 한다.\tOBL\t사업자\t신고\t하\n47\t사업자는 신고하여야 하며, 당사자에는 청문을 실시하여야 한다.\tOBL\t{last_subj}\t청문\t실시하\n"
        )
    };
    for leaked_subj in [
        "- | 사업자",
        "- | 당사자에는 | 사업자",
        "- | 당사자에는 | 사업자 | 청문인에는",
    ] {
        let leaked = parse_table(&neg_table(leaked_subj)).unwrap();
        assert!(
            negative_anchor_violation(&leaked[0].text, &leaked[0].clauses).is_some(),
            "동점 후보({leaked_subj})의 상속 주체 누수를 음성 앵커 전건 검사가 거절하지 않음"
        );
    }
    for clean_subj in ["- | 당사자에는", "- | 당사자에는 | 청문인에는"] {
        let dash_mixed = parse_table(&neg_table(clean_subj)).unwrap();
        assert!(
            negative_anchor_violation(&dash_mixed[0].text, &dash_mixed[0].clauses).is_none(),
            "정상 dash-혼합 동점 음성 앵커({clean_subj})를 오거절함"
        );
    }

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
