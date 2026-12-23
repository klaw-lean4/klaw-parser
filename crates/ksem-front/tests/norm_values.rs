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
        ("위원들은 회의에 참석하여야 하며, 직무를 성실히 수행하여야 한다.", "위원들"),
        ("관계 부처는 협의하여야 하며, 결과를 통보하여야 한다.", "관계 부처"),
        ("소관 부서는 자료를 검토하여야 하며, 결과를 통보하여야 한다.", "소관 부서"),
        ("위탁업체는 기준을 준수하여야 하며, 결과를 보고하여야 한다.", "위탁업체"),
    ] {
        let c = find_case(pos);
        assert_eq!(
            c.clauses.last().unwrap()[1],
            expected_subj,
            "양성 앵커 기대값 불일치: {pos}"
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
    ] {
        let c = find_case(neg);
        assert_eq!(
            c.clauses.last().unwrap()[1],
            "-",
            "음성 앵커 기대값 불일치: {neg}"
        );
        assert_eq!(
            read_values(neg).unwrap(),
            c.clauses,
            "음성 앵커 실측 불일치: {neg}"
        );
    }
}
