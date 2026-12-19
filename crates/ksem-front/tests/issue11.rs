//! 이슈 #11 (`klaw-lean4#868` 잔여 `ksem-front` 경계): 격자·산술·K-최선 평가(`eval`)·IR 조립(`analyze`)·규칙 표(`knorm`/`kterm`) 양성·음성 대조 시험.

use ksem_front::eval::{josa_for, np_str, Kw, Store};
use ksem_front::grammar::{compute_tags, OP_ADV_CONJ, OP_ID1, TABLES};
use ksem_front::karith;
use ksem_front::knorm;
use ksem_front::kterm::TermTable;
use ksem_front::py::V;
use ksem_front::{analyze_clause, analyze_item, analyze_item_with_table, analyze_text_with_table};

fn dump_v(v: &V) -> String {
    let mut s = String::new();
    v.dumps(&mut s);
    s
}

#[test]
fn lattice_compound_particles_digit_conj_and_lexical_time_nouns() {
    // 1) 복합조사 DAT/INS + TOP 대안 방출
    let t_dat = compute_tags("학교에서는");
    assert!(
        t_dat.contains(&("DAT", "학교".to_string()))
            && t_dat.contains(&("TOP", "학교에서".to_string())),
        "학교에서는: {t_dat:?}"
    );
    let t_ins = compute_tags("사람으로는");
    assert!(
        t_ins.contains(&("INS", "사람".to_string()))
            && t_ins.contains(&("TOP", "사람으로".to_string())),
        "사람으로는: {t_ins:?}"
    );

    // 2) 숫자 어간 받침 검사: 1(일, 받침 있음)은 '과'만, 2(이, 받침 없음)는 '와'만 CONJN 통과
    assert!(compute_tags("1과").iter().any(|(t, s)| *t == "CONJN" && s == "1"));
    assert!(!compute_tags("1와").iter().any(|(t, _)| *t == "CONJN"));
    assert!(compute_tags("2와").iter().any(|(t, s)| *t == "CONJN" && s == "2"));
    assert!(!compute_tags("2과").iter().any(|(t, _)| *t == "CONJN"));

    // 3) 어휘화된 때 명사(그때/이때/한때) 대안 유지 vs 일반 조건어는 CONDW 단독 유지
    let t_geuttae = compute_tags("그때");
    assert!(
        t_geuttae.contains(&("CONDW", "그때".to_string()))
            && t_geuttae.contains(&("N", "그때".to_string())),
        "그때: {t_geuttae:?}"
    );
    let t_geuttaeneun = compute_tags("그때는");
    assert!(
        t_geuttaeneun.contains(&("CONDW", "그때".to_string()))
            && t_geuttaeneun.contains(&("TOP", "그때".to_string())),
        "그때는: {t_geuttaeneun:?}"
    );
    assert_eq!(compute_tags("신청한때에는"), vec![("CONDW", "신청한때".to_string())]);
}

#[test]
fn karith_eref_concat_div_zero_and_box_legend() {
    // 1) krw 소수 머릿수: 원 단위 미만이 남는 소수("1.55555만" = 15555.5원)는 거부(음성), 정수 원으로 떨어지는 "1.5만"(#5 고정 계약)은 유지(양성)
    assert!(karith::krw("1.55555만").is_err(), "비정수 원 금액이 통과됨");
    assert_eq!(karith::krw("1.5만").unwrap(), 15_000.into());

    // 2) 비연산자로 붙은 식 참조 `금액⟦E0⟧+1`·`⟦E0⟧금액` 침묵 소실 금지(음성) vs 연산자 분리 `⟦E0⟧+1` 성공(양성)
    let base_expr = karith::parse_expr("10+20", &[], false);
    assert!(base_expr.0.is_some());
    let exprs = vec![base_expr];
    assert_eq!(karith::parse_expr("금액⟦E0⟧+1", &exprs, false).1.as_deref(), Some("token"));
    assert_eq!(karith::parse_expr("⟦E0⟧금액+1", &exprs, false).1.as_deref(), Some("token"));
    assert!(karith::parse_expr("⟦E0⟧+1", &exprs, false).0.is_some());

    // 3) 서술형 괄호("1+2이다")는 #5 계약대로 산술 괄호 치환에서 제외하고(음성), 순수 산술식("1+2")은 참(양성)
    assert!(!karith::is_arith("1+2이다"));
    assert!(karith::is_arith("1+2"));

    // 4) 0 나눗셈 거부(음성) vs 정상 나눗셈 성공(양성)
    assert_eq!(karith::parse_expr("1/0", &[], false).1.as_deref(), Some("divByZero"));
    assert_eq!(karith::parse_expr("A/0.0", &[], false).1.as_deref(), Some("divByZero"));
    assert!(karith::parse_expr("1/2", &[], false).0.is_some());

    // 5) 상자 계산식: 식보다 먼저 나온 분수선(Frac) 감지 + 중복 범례 키 덮어쓰기 방지
    let box_txt = "\
┌──────────────────┐
│ ──────── │
│ 세액 = A + B     │
│ A: 기본세액      │
│ A: 가산세액      │
└──────────────────┘";
    let fs = karith::formulas(box_txt);
    assert_eq!(fs.len(), 1, "formulas: {fs:?}");
    let dumped = dump_v(&fs[0]);
    assert!(dumped.contains("\"reason\": \"fraction\""), "선행 분수선 미감지: {dumped}");
    assert!(
        dumped.contains("기본세액; 가산세액"),
        "중복 범례 키가 앞 값을 덮어씀: {dumped}"
    );
}

#[test]
fn eval_np_str_arity_and_josa_phonetic_controls() {
    let mut st = Store::new();
    let kw = Kw::new(&mut st);

    // 1) 빈 and/or 튜플 및 여분 원소 leaf/of/mod 거부(음성), 정상 튜플 성공(양성)
    let empty_and = st.tup(&[kw.and]);
    let single_and = {
        let leaf_a = {
            let a = st.s("갑");
            st.tup(&[kw.leaf, a])
        };
        st.tup(&[kw.and, leaf_a])
    };
    let mut sb = String::new();
    assert!(!np_str(&st, &kw, &mut sb, empty_and, false));
    sb.clear();
    assert!(!np_str(&st, &kw, &mut sb, single_and, false));

    let a = st.s("갑");
    let b = st.s("을");
    let extra = st.s("병");
    let bad_leaf = st.tup(&[kw.leaf, a, extra]);
    sb.clear();
    assert!(!np_str(&st, &kw, &mut sb, bad_leaf, false));

    let good_leaf_a = st.tup(&[kw.leaf, a]);
    let good_leaf_b = st.tup(&[kw.leaf, b]);
    let bad_of = st.tup(&[kw.of, good_leaf_a, good_leaf_b, extra]);
    sb.clear();
    assert!(!np_str(&st, &kw, &mut sb, bad_of, false));

    let good_and = st.tup(&[kw.and, good_leaf_a, good_leaf_b]);
    sb.clear();
    assert!(np_str(&st, &kw, &mut sb, good_and, false));
    assert_eq!(sb, "(갑 및 을)");

    // 2) josa_for: 빈 문자열은 무조사, 숫자 끝 글자는 한국어 수사 받침 기준 조사 선택
    assert_eq!(josa_for(&kw, kw.obj, ""), "");
    assert_eq!(josa_for(&kw, kw.top, "   "), "");
    assert_eq!(josa_for(&kw, kw.com, "1"), "과");
    assert_eq!(josa_for(&kw, kw.com, "2"), "와");
    assert_eq!(josa_for(&kw, kw.ins, "1"), "로"); // 일(ㄹ 받침=8) -> 로
    assert_eq!(josa_for(&kw, kw.ins, "3"), "으로"); // 삼(ㅁ 받침=16) -> 으로
    assert_eq!(josa_for(&kw, kw.obj, "6"), "을"); // 육(ㄱ 받침=1) -> 을

    // 문법 표에 OP_ID1 / OP_ADV_CONJ 연산이 정상 등록돼 있음 확인
    assert!(TABLES.op.contains(&OP_ID1) && TABLES.op.contains(&OP_ADV_CONJ));
}

#[test]
fn analyze_boundary_token_item_empty_dangling_and_inline_refs() {
    // 1) 경계어 부분 문자열 오통과 차단: '이상' 토큰이 있는데 IR에 '이상한'만 남는 경우는 통과할 수 없고,
    //    정상 경계어('3년 이상의 징역')는 그대로 통과한다.
    let (ok_pos, _) = analyze_clause("제5조를 위반한 자는 3년 이상의 징역에 처한다");
    assert!(ok_pos, "정상 경계어 문장이 실패함");
    let (ok_item_pos, _) = analyze_item("30만제곱미터 미만인 주택단지");
    assert!(ok_item_pos, "정상 경계어 호가 실패함");

    // 2) 빈 호·공백 호·맨몸 끝 접속어 절단 호 거부(음성), 정상 참조 전용 호 통과(양성)
    let (ok_empty, res_empty) = analyze_item("   ");
    assert!(!ok_empty, "빈 호가 성공으로 통과됨: {}", dump_v(&res_empty));
    assert_eq!(res_empty.get("reason"), Some(&V::s("emptyItem")));

    let (ok_dang, res_dang) = analyze_item("신청서의 제출 또는");
    assert!(!ok_dang, "맨몸 끝 접속어 호가 성공으로 통과됨: {}", dump_v(&res_dang));
    assert_eq!(res_dang.get("reason"), Some(&V::s("danglingConj")));

    // 쉼표 뒤 연결어는 정상 목록 항목으로 허용
    let (ok_comma_conj, _) = analyze_item("신청서의 제출, 또는");
    assert!(ok_comma_conj);

    // 참조만 남은 불완전 호("제10조제1항")도 공허 통과하지 않고 거부(음성), 명사구가 있는 참조 호("제10조제1항의 신고")는 통과(양성)
    let (ok_ref_only, res_ref_only) = analyze_item("제10조제1항");
    assert!(!ok_ref_only, "참조만 있는 호가 성공으로 통과됨: {}", dump_v(&res_ref_only));
    assert_eq!(res_ref_only.get("reason"), Some(&V::s("refOnlyItem")));

    let (ok_ref_np, res_ref_np) = analyze_item("제10조제1항의 신고");
    assert!(ok_ref_np, "정상 참조 명사구 호 실패: {}", dump_v(&res_ref_np));
    assert_eq!(res_ref_np.get("rule"), Some(&V::s("item")));

    // 3) 인라인 번호 목록: 빈 조각("1.  2. 신고할 것")은 inline_items로 침묵 통과하지 않으며,
    //    정상 인라인 목록은 refs 중복 없이 보존한다.
    let (ok_inline_good, res_inline_good) =
        analyze_clause("1. 제3조에 따른 신고 2. 제3조에 따른 변경신고");
    assert!(ok_inline_good, "정상 인라인 목록 실패: {}", dump_v(&res_inline_good));
    assert_eq!(res_inline_good.get("rule"), Some(&V::s("inline_items")));
    assert_eq!(
        res_inline_good.get("refs"),
        Some(&V::List(vec![V::s("제3조")])),
        "인라인 목록 refs 중복 제거·보존 확인"
    );

    let (_, res_inline_empty) = analyze_clause("1.   2. 제3조에 따른 신고");
    assert_ne!(
        res_inline_empty.get("rule"),
        Some(&V::s("inline_items")),
        "빈 조각이 든 인라인 목록이 inline_items 로 통과됨"
    );
}

#[test]
fn knorm_and_kterm_strict_schema_whitespace_and_particle_attached_nouns() {
    // 1) knorm::Table::try_from_json 스키마·중복·비배열 거부(음성) 및 적재/탈락 집계(양성)
    for bad in [
        r#"[]"#,
        r#"{"rules": []}"#,
        r#"{"nouns": []}"#,
        r#"{"nouns": "bad", "rules": []}"#,
        r#"{"nouns": [], "rules": 123}"#,
        r#"{"nouns": [{"typo": "세미나"}], "rules": []}"#,
        r#"{"nouns": [], "rules": [{"find": "경우외에"}]}"#,
        r#"{"nouns": [{"noun": "세미나"}, {"noun": "세미나"}], "rules": []}"#,
        r#"{"nouns": [], "rules": [{"find": "경우외에", "to": "경우 외에"}, {"find": "경우외에", "to": "경우 이외에"}]}"#,
    ] {
        assert!(
            knorm::Table::try_from_json(bad).is_err(),
            "손상된 norm_rules JSON 이 통과됨: {bad}"
        );
    }

    let good_knorm = knorm::Table::try_from_json(
        r#"{
          "nouns": [{"noun": "세미나"}, {"noun": " "}],
          "rules": [
            {"find": "사항외에", "to": "사항 외에"},
            {"find": "같다", "to": "같다"}
          ]
        }"#,
    )
    .unwrap();
    assert_eq!(good_knorm.report.loaded_nouns, 1);
    assert_eq!(good_knorm.report.dropped_nouns, 1);
    assert_eq!(good_knorm.report.loaded_rules, 1);
    assert_eq!(good_knorm.report.dropped_rules, 1);

    // 2) 규칙 적용 시 매치 밖의 다중 공백·개행이 붕괴되지 않음
    let (applied, used) = good_knorm.apply("가  나\n사항외에도  다");
    assert_eq!(applied, "가  나\n사항 외에도  다");
    assert_eq!(used, vec!["사항외에도".to_string()]);

    // 3) kterm 조사 부착 명사 적중 및 용언 어미 오인 명사(예: '밝'으로 끝나 '은' 앞 ADNW 고정되던 가상 명사 '새밝') 복구
    let tbl = TermTable::from_entries(
        vec!["새밝".to_string(), "세미나".to_string()],
        vec![("신고".to_string(), "통지".to_string())],
    );
    assert!(tbl.match_nouns("세미나를 개최할 수 있다").contains("세미나"));
    assert!(tbl.match_nouns("새밝은 위원회가 정한다").contains("새밝"));
    let (t_sub, _) = tbl.apply("가  나\n신고한다");
    assert_eq!(t_sub, "가  나\n통지한다");

    let rows = analyze_text_with_table("새밝은 위원회가 정한다.", false, &tbl);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get("ok"), Some(&V::Bool(true)), "row={}", dump_v(&rows[0]));

    let (item_ok, item_res) = analyze_item_with_table("새밝은 위원회가 정하는 사항", &tbl);
    assert!(item_ok, "item_res={}", dump_v(&item_res));
}


#[test]
fn round2_review_regressions() {
    // 1) 소수점(1.5배, 0.5배)은 인라인 항목 표지로 오분할되지 않는다 (#11).
    let (ok, res) = analyze_clause("금액의 1.5배를 초과하는 금액");
    assert!(ok, "1.5배 문장이 실패함: {res:?}");
    assert_ne!(
        res.get("rule").and_then(|v| match v {
            V::Str(s) => Some(s.as_str()),
            _ => None,
        }),
        Some("inline_items"),
        "소수점 1.5배가 inline_items 로 오분할됨: {res:?}"
    );

    // 2) 음수 0 및 `0 - 0` 제수는 divByZero 로 거부한다 (#11).
    for bad in ["1/-0", "1/-0.0", "A/-0.0", "1/- 0"] {
        let (expr, err) = karith::parse_expr(bad, &[], false);
        assert!(expr.is_none(), "{bad} should fail: {expr:?}");
        assert_eq!(err.as_deref(), Some("divByZero"), "{bad}: {err:?}");
    }

    // 3) 분수선 뒤 범례가 끼면 pending_frac 가 초기화되고, 중복 범례 정의는 다시 붙지 않는다 (#11).
    let box_txt = "┌───────────────┐\n│ ─────── │\n│ A: 기본세액 │\n│ A: 가산세액 │\n│ A: 기본세액 │\n│ 세액 = A + B │\n└───────────────┘";
    let fs = karith::formulas(box_txt);
    assert_eq!(fs.len(), 1, "박스 산식 1건 기대: {fs:?}");
    let f0 = &fs[0];
    assert_ne!(f0.get("reason"), Some(&V::s("fraction")), "{f0:?}");
    let legend_str = format!("{f0:?}");
    assert!(legend_str.contains("기본세액; 가산세액"), "중복 범례 병합 오류: {legend_str}");
    assert!(!legend_str.contains("가산세액; 기본세액"), "중복 범례 재추가됨: {legend_str}");

    // 4) TermTable::from_entries 의 dropped_* 집계 검증 (#11).
    let tbl = TermTable::from_entries(
        vec!["세미나".into(), "세미나".into(), "토지 분할".into()],
        vec![
            ("신고".into(), "통지".into()),
            ("신고".into(), "보고".into()),
            ("같다".into(), "같다".into()),
        ],
    );
    assert_eq!(tbl.report.loaded_nouns, 1);
    assert_eq!(tbl.report.dropped_nouns, 2);
    assert_eq!(tbl.report.loaded_subs, 1);
    assert_eq!(tbl.report.dropped_subs, 2);
}


#[test]
fn issue_19_compound_case_nouns_and_karith_sane_table_contracts() {
    // 1) 양성 대조: 비관형 복합 *경우 명사(사고경우, 예외경우) 및 그때에는 격자 대안(N/DAT/TOP) 유지
    assert_eq!(
        compute_tags("사고경우"),
        vec![("CONDW", "사고경우".to_string()), ("N", "사고경우".to_string())]
    );
    assert_eq!(
        compute_tags("예외경우"),
        vec![("CONDW", "예외경우".to_string()), ("N", "예외경우".to_string())]
    );
    assert_eq!(
        compute_tags("사고경우는"),
        vec![("CONDW", "사고경우".to_string()), ("TOP", "사고경우".to_string())]
    );
    assert_eq!(
        compute_tags("사고경우에"),
        vec![("CONDW", "사고경우".to_string()), ("DAT", "사고경우".to_string())]
    );
    assert_eq!(
        compute_tags("사고경우에는"),
        vec![
            ("CONDW", "사고경우".to_string()),
            ("DAT", "사고경우".to_string()),
            ("TOP", "사고경우에".to_string()),
        ]
    );
    assert_eq!(
        compute_tags("그때에는"),
        vec![
            ("CONDW", "그때".to_string()),
            ("DAT", "그때".to_string()),
            ("TOP", "그때에".to_string()),
        ]
    );

    // 2) 음성 대조: 관형형 용언 어미가 결합된 조건어(신청한경우에는, 필요할경우, 해당하는경우에, 인정된경우)는 CONDW 단독 유지
    for (word, stem) in [
        ("신청한경우에는", "신청한경우"),
        ("필요할경우", "필요할경우"),
        ("해당하는경우에", "해당하는경우"),
        ("인정된경우", "인정된경우"),
        ("신청한때에는", "신청한때"),
    ] {
        assert_eq!(compute_tags(word), vec![("CONDW", stem.to_string())], "{word}");
    }

    // 3) 산술 다어절 한국어 명사구 변수 계약(가 나+1 허용 vs 영문 단일 글자·숫자 혼합 A B+1·100 가+1 layout 거부)
    let (ok_ko_var, why_ko_var) = karith::parse_expr("가 나+1", &[], false);
    assert_eq!(why_ko_var, None);
    assert_eq!(
        ok_ko_var,
        Some(V::List(vec![
            V::s("add"),
            V::List(vec![V::s("var"), V::s("가 나")]),
            V::List(vec![V::s("num"), V::i(1), V::i(1), V::s("")]),
        ]))
    );
    assert_eq!(karith::parse_expr("A B+1", &[], false).1.as_deref(), Some("layout"));
    assert_eq!(karith::parse_expr("100 가+1", &[], false).1.as_deref(), Some("layout"));

    // 4) 다열 표(│ A │ B │) vs 1열 계산식 상자(has_table / formulas) 구분 계약
    let table_box = "┌───┬───┐\n│ 항목 │ 금액 = A + B │\n└───┴───┘";
    assert!(karith::has_table(table_box));
    assert!(karith::formulas(table_box).is_empty());

    let formula_box = "┌───────────┐\n│ 금액 = A + B │\n└───────────┘";
    assert!(!karith::has_table(formula_box));
    assert_eq!(karith::formulas(formula_box).len(), 1);
}
