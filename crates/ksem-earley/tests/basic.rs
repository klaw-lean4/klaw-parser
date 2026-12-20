use ksem_earley::*;
use std::io::Write;
use std::process::{Command, Stdio};

// 기호: 0 = S(비단말), 1 = a(단말), 2 = b(단말, S 에서 도달 불가). S → a S | a
fn g() -> Grammar {
    let rules = vec![
        Rule { lhs: 0, rhs: vec![1, 0], req: 1 << 1 },
        Rule { lhs: 0, rhs: vec![1], req: 1 << 1 },
    ];
    Grammar::new(3, 0b001, 0, rules, Some(0), None, Limits::default()).unwrap()
}

#[test]
fn parses_and_shares() {
    let g = g();
    let c = recognize(&g, &vec![vec![1]; 3], 0).unwrap();
    assert!(c.parsed(0));
    let d = extract_dag(&c, 0);
    // 해석이 하나뿐이므로 기호 노드마다 규칙 하나.
    assert!(d.sym_nodes.iter().all(|s| s.len() == 1));
}

#[test]
fn not_parsed_reports_prefix() {
    let g = g();
    // 두 번째 어절이 S 로 이어질 수 없는 단말 품사(2번 = b) 및 빈 후보 어절에서 첫 어절까지만 덮인다.
    for second in [vec![2], vec![]] {
        let c = recognize(&g, &[vec![1], second], 0).unwrap();
        assert!(!c.parsed(0));
        assert_eq!(c.best_prefix(), 1);
    }
}

#[test]
fn limits_are_errors_not_truncation_or_panic() {
    let g = g();
    assert_eq!(recognize(&g, &vec![vec![1]; 64], 0).err(), Some(Error::LatticeLen(64)));
    let many = vec![Rule { lhs: 0, rhs: vec![1], req: 0 }; 257];
    assert_eq!(Grammar::new(2, 1, 0, many, None, None, Limits::default()).err(), Some(Error::Rules));
    assert_eq!(Grammar::new(65, 1, 0, vec![], None, None, Limits::default()).err(), Some(Error::NumSyms));

    // 거대 Limits(규칙 256개·우변 5·max_len = 1000, 2000)가 거대 할당이나 assert 패닉 없이 Error::Limits 로 거부됨
    let rules_256: Vec<Rule> = (0..256)
        .map(|i| Rule {
            lhs: 0,
            rhs: vec![
                1 + (i % 5),
                1 + ((i / 5) % 5),
                1 + ((i / 25) % 5),
                1 + ((i / 125) % 5),
                1,
            ],
            req: 0,
        })
        .collect();
    for big_len in [1000usize, 2000usize, usize::MAX] {
        let big_lim = Limits { max_rules: 256, max_rhs: 5, max_len: big_len };
        assert_eq!(
            Grammar::new(6, 0b000001, 0, rules_256.clone(), None, None, big_lim).err(),
            Some(Error::Limits)
        );
    }
    // 빈 항목에 거대한 n을 넘겨도 OOM 없이 즉시 반환
    let (ts, _bs, ws) = lean_closed_tables(&g, &[], 1_000_000_000).unwrap();
    assert_eq!(ts, "[]");
    assert_eq!(ws, "[]");
}

#[test]
fn certificate_checks() {
    let g = g();
    let lat = vec![vec![1]; 4];
    let c = recognize(&g, &lat, 0).unwrap();
    let (cert, missing) = certificate(&c);
    assert_eq!(missing, 0);
    assert_eq!(cert.len(), c.items.len());
    assert_eq!(check_certificate(&g, &lat, &cert), Ok(()));
    // 근거를 하나 망가뜨리면 검사가 잡는다.
    let mut bad = cert.clone();
    if let Some(e) = bad.iter_mut().find(|e| matches!(e.1, Just::Scan(_))) {
        e.0.k += 1;
    }
    assert!(check_certificate(&g, &lat, &bad).is_err());
    // 격자 길이를 벗어난 Pred 항목(k = org = 999) 거부
    let mut bad_pred = cert[..1].to_vec();
    bad_pred[0].0.k = 999;
    bad_pred[0].0.org = 999;
    assert_eq!(check_certificate(&g, &lat, &bad_pred), Err(0));
}

#[test]
fn unpruned_chart_is_closed() {
    let g = g();
    for lat in [vec![vec![1]; 3], vec![vec![1], vec![2]], vec![vec![1], vec![]]] {
        let c = recognize_with(&g, &lat, 0, false).unwrap();
        assert_eq!(check_closed(&g, &lat, 0, &c.items), Ok(()));
        let mut less = c.items.clone();
        less.pop();
        let _ = check_closed(&g, &lat, 0, &less);
    }
}

#[test]
fn text_protocol_rejects_truncation_duplicates_misordered_lines_and_bad_masks() {
    let lim = Limits::default();
    // 정상 입력
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nE\n", lim).unwrap().starts_with("OK "));
    // 문장 끝 E 누락
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\n", lim).is_err());
    // E 중복 및 S 없이 L/E
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nE\nE\n", lim).is_err());
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nE\nL 1\nE\n", lim).is_err());
    // S 뒤 R, S 전 L
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nR 0 2 1\nL 1\nE\n", lim).is_err());
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nL 1\nS 0\nE\n", lim).is_err());
    // S 여분 숫자, E 여분 토큰
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0 999\nL 1\nE\n", lim).is_err());
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nE extra\n", lim).is_err());
    // 음수 마스크 및 -2 특수 기호
    assert!(text::run("G 2 -1 0 -1 -1\nR 0 0 1\nS 0\nL 1\nE\n", lim).is_err());
    assert!(text::run("G 2 1 -1 -1 -1\nR 0 2 1\nS 0\nL 1\nE\n", lim).is_err());
    assert!(text::run("G 2 1 0 -2 -1\nR 0 2 1\nS 0\nL 1\nE\n", lim).is_err());
}

#[test]
fn grammar_validates_masks_lhs_req_and_count_trees_saturates_on_cycle() {
    let lim = Limits::default();
    // 1) 빈 유도 불가능한 기호 A(1)에 빈 규칙 마스크 비트가 켜진 경우 거부
    let rules_bad_null = vec![
        Rule { lhs: 0, rhs: vec![1, 2], req: 0 },
        Rule { lhs: 1, rhs: vec![3], req: 0 },
    ];
    assert_eq!(
        Grammar::new(4, 0b0011, 0b0010, rules_bad_null, None, None, lim).err(),
        Some(Error::Mask)
    );
    // 2) 좌변이 단말인 규칙 거부
    assert_eq!(
        Grammar::new(2, 0b01, 0, vec![Rule { lhs: 1, rhs: vec![1], req: 0 }], None, None, lim).err(),
        Some(Error::LhsTerm(0))
    );
    // 3) 요구 마스크(req)에 비단말 비트, 기호 수 밖 비트, 또는 우변에서 유도되지 않는 단말 비트가 켜진 경우 거부
    assert_eq!(
        Grammar::new(2, 0b01, 0, vec![Rule { lhs: 0, rhs: vec![1], req: 0b01 }], None, None, lim).err(),
        Some(Error::RuleReq(0))
    );
    assert_eq!(
        Grammar::new(2, 0b01, 0, vec![Rule { lhs: 0, rhs: vec![1], req: 0b100 }], None, None, lim).err(),
        Some(Error::RuleReq(0))
    );
    // S -> [a] 에 req = {b} 지정 거부
    assert_eq!(
        Grammar::new(3, 0b001, 0, vec![Rule { lhs: 0, rhs: vec![1], req: 1 << 2 }], None, None, lim).err(),
        Some(Error::RuleReq(0))
    );
    // nullable 우회 모순 재현 차단: S -> [A] (req=0), A -> [] (req={b}) 거부
    assert_eq!(
        Grammar::new(
            3,
            0b011,
            0b011,
            vec![
                Rule { lhs: 0, rhs: vec![1], req: 0 },
                Rule { lhs: 1, rhs: vec![], req: 1 << 2 },
            ],
            None,
            None,
            lim,
        )
        .err(),
        Some(Error::RuleReq(1))
    );
    // 중복 규칙 (lhs, rhs) 거부
    assert_eq!(
        Grammar::new(
            2,
            0b01,
            0,
            vec![
                Rule { lhs: 0, rhs: vec![1], req: 1 << 1 },
                Rule { lhs: 0, rhs: vec![1], req: 1 << 1 },
            ],
            None,
            None,
            lim,
        )
        .err(),
        Some(Error::Rules)
    );
    // 4) 단말 특수 기호 또는 동일한 Elems/Args 거부
    assert_eq!(
        Grammar::new(3, 0b011, 0, vec![Rule { lhs: 0, rhs: vec![2], req: 0 }], Some(2), None, lim).err(),
        Some(Error::SpecialSym)
    );
    assert_eq!(
        Grammar::new(3, 0b011, 0, vec![Rule { lhs: 0, rhs: vec![2], req: 0 }], Some(0), Some(0), lim).err(),
        Some(Error::SpecialSym)
    );
    // 5) 순환 유도 A -> A | a 에서 count_trees 는 u128::MAX 로 포화
    let cyc_g = Grammar::new(
        2,
        0b01,
        0,
        vec![
            Rule { lhs: 0, rhs: vec![0], req: 0 },
            Rule { lhs: 0, rhs: vec![1], req: 1 << 1 },
        ],
        None,
        None,
        lim,
    )
    .unwrap();
    let c = recognize(&cyc_g, &[vec![1]], 0).unwrap();
    assert!(c.parsed(0));
    let dag = extract_dag(&c, 0);
    assert_eq!(count_trees(&dag), u128::MAX);
}

#[test]
fn start_symbol_lattice_tags_slot_aliasing_and_verifier_bounds_do_not_panic() {
    let g = g();
    // 단말 시작 기호 및 범위 밖 시작 기호 거부
    assert_eq!(recognize(&g, &[vec![1]], 1).err(), Some(Error::StartSym));
    assert_eq!(recognize(&g, &[vec![1]], 99).err(), Some(Error::StartSym));
    assert!(check_closed(&g, &[vec![1]], 1, &[]).is_err());

    // 격자 내 비단말 태그(0 = S) 및 중복 단말 태그([1, 1]) 거부
    assert_eq!(recognize(&g, &[vec![1], vec![0]], 0).err(), Some(Error::TagId(1)));
    assert_eq!(recognize(&g, &[vec![1, 1]], 0).err(), Some(Error::TagId(0)));
    assert!(check_closed(&g, &[vec![0]], 0, &[]).is_err());
    assert!(check_closed(&g, &[vec![1, 1]], 0, &[]).is_err());

    // Chart::slot 앨리어싱 차단 (org > k, k > n, ri >= rules.len()) 및 범위 밖 질의 무패닉
    let c = recognize(&g, &[vec![1]], 0).unwrap();
    assert!(c.slot(1, 1, 1, 0).is_some());
    assert_eq!(c.slot(0, 1, 1, 2), None); // 이전에는 slot(1, 1, 1, 0)과 앨리어싱됨
    assert_eq!(c.slot(2, 1, 0, 0), None);
    assert_eq!(c.slot(0, 99, 0, 0), None);
    assert_eq!(c.bps(999).count(), 0);
    assert!(!c.parsed(99));
    assert!(!c.parsed(1));
    assert_eq!(extract_dag(&c, 99), Dag::default());
    assert_eq!(extract_dag(&c, 1), Dag::default());

    // check_closed_with: 완성 항목 뒤에 ri=99 항목이 있어도 패닉 없이 Err 반환
    let (mut cert, missing) = certificate(&c);
    assert_eq!(missing, 0);
    assert_eq!(root_index(&c, &cert, 99), None);
    let mut bad_items = c.items.clone();
    let mut bogus = bad_items[0].clone();
    bogus.ri = 99;
    bad_items.push(bogus.clone());
    assert!(check_closed(&g, &[vec![1]], 0, &bad_items).is_err());

    // root_index / lean_closed_tables / prune_certificate: 범위 밖 항목·역전 근거 무패닉 및 usize::MAX 미방출
    cert.push((bogus, Just::Pred));
    assert!(root_index(&c, &cert, 0).is_some());
    assert!(lean_closed_tables(&g, &bad_items, 1).is_err());
    assert!(prune_certificate(&cert, 999).is_empty());
    let forward_ref_cert = vec![
        (c.items[0].clone(), Just::Scan(1)),
        (c.items[0].clone(), Just::Pred),
    ];
    assert!(prune_certificate(&forward_ref_cert, 0).is_empty());
}

#[test]
fn count_trees_avoids_dead_cycle_memo_pollution_and_deep_chain_stack_overflow() {
    // 1) 죽은 가지(0 곱)를 통과하는 순환이 다른 대안의 메모를 u128::MAX 로 오염시키지 않음 (정확한 값 2)
    // Sym(0) -> Item(0) [Item(1) * Sym(2_dead)] | Item(2) [Sym(1)]
    // Item(1) -> Sym(1)
    // Sym(1) -> Item(3) [Item(0) * Term] | ε | Item(4) [Term]
    // Sym(2_dead) -> []
    let polluted_dag = Dag {
        sym_nodes: vec![
            vec![(0, Some(0)), (1, Some(2))],
            vec![(2, Some(3)), (3, None), (4, Some(4))],
            vec![],
        ],
        item_nodes: vec![
            vec![(Some(1), Child::Sym(2))],
            vec![(None, Child::Sym(1))],
            vec![(None, Child::Sym(1))],
            vec![(Some(0), Child::Term { m: 0, stem: 0 })],
            vec![(None, Child::Term { m: 0, stem: 0 })],
        ],
    };
    assert_eq!(count_trees(&polluted_dag), 2);

    // 범위 밖 노드 번호가 들어 있어도 패닉 없이 0 처리
    let oob_dag = Dag {
        sym_nodes: vec![vec![(0, Some(99)), (1, None)]],
        item_nodes: vec![],
    };
    assert_eq!(count_trees(&oob_dag), 1);

    // 2) 기호 노드 20,000개 사슬 DAG를 작은 스택(256 KiB) 스레드에서 계수해도 스택 오버플로 없음
    let depth = 20_000usize;
    let mut sym_nodes = Vec::with_capacity(depth);
    let mut item_nodes = Vec::with_capacity(depth);
    for idx in 0..depth {
        sym_nodes.push(vec![(0, Some(idx))]);
        let child = if idx + 1 < depth {
            Child::Sym(idx + 1)
        } else {
            Child::Term { m: 0, stem: 0 }
        };
        item_nodes.push(vec![(None, child)]);
    }
    let chain_dag = Dag { sym_nodes, item_nodes };
    let cnt = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || count_trees(&chain_dag))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(cnt, 1);
}

#[test]
fn text_streaming_cert_validation_dump_exclusivity_and_cli_exit_codes() {
    // 1) --cert: req_same 불일치 시 조용히 OK 를 내지 않고 Err 반환 (비인증 모드에서는 req=0 허용)
    let under_req_input = "G 2 1 0 -1 -1\nR 0 0 1\nS 0\nL 1\nE\n";
    assert!(text::run_with(under_req_input, Limits::default(), false).is_ok());
    assert!(text::run_with(under_req_input, Limits::default(), true).is_err());

    // 2) 스트리밍: 두 번째 문장에서 오류가 나도 첫 번째 문장의 출력은 이미 기록됨
    let two_sents = "G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nE\nS 99\nL 1\nE\n";
    let mut streamed = Vec::new();
    let res = text::run_streaming(std::io::Cursor::new(two_sents.as_bytes()), &mut streamed, Limits::default(), false);
    assert!(res.is_err());
    let partial = String::from_utf8(streamed).unwrap();
    assert!(partial.starts_with("OK 1 1 1\n"), "앞 문장 출력이 보존되어야 함: {partial:?}");

    // 3) 입력 상한: Limits.max_rules 및 max_len 초과를 메모리 누적 전에 즉시 거부, 거대 오류 토큰 절단
    let tiny_lim = Limits { max_rules: 1, max_rhs: 1, max_len: 1 };
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nR 0 0\nS 0\nL 1\nE\n", tiny_lim).is_err());
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1 1\nS 0\nL 1\nE\n", tiny_lim).is_err());
    assert!(text::run("G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nL 1\nE\n", tiny_lim).is_err());
    let huge_tok = "X".repeat(500);
    let err_msg = text::run(&format!("G 2 1 0 -1 -1\nR 0 2 {huge_tok}\nS 0\nL 1\nE\n"), Limits::default()).unwrap_err();
    assert!(err_msg.len() < 120, "오류 메시지에 거대 토큰이 그대로 복사되면 안 됨: len={}", err_msg.len());

    // 4) Lean 인증 덤프: Closed00000.lean, Closed00002.lean 이 있을 때 Closed00002.lean 을 덮어쓰지 않고 Closed00003.lean 생성
    let bin = env!("CARGO_BIN_EXE_ksem-earley");
    let tmp_dir = std::env::temp_dir().join(format!(
        "ksem-earley-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let keep_0 = tmp_dir.join("Closed00000.lean");
    let keep_2 = tmp_dir.join("Closed00002.lean");
    std::fs::write(&keep_0, "-- keep0").unwrap();
    std::fs::write(&keep_2, "-- keep2").unwrap();

    let valid_input = b"G 2 1 0 -1 -1\nR 0 2 1\nS 0\nL 1\nE\n";
    let mut child = Command::new(bin)
        .arg("--cert")
        .env("KSEM_CLOSED_LEAN_DIR", &tmp_dir)
        .env("KSEM_CERT_LEAN_DIR", &tmp_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(valid_input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "stderr={}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&keep_2).unwrap(), "-- keep2");
    assert!(tmp_dir.join("Closed00003.lean").is_file());
    assert!(tmp_dir.join("Cert00000.lean").is_file());

    // 빈 환경변수 값은 루트 디렉터리 쓰기 시도 대신 종료 코드 2로 거부
    let mut empty_env_child = Command::new(bin)
        .arg("--cert")
        .env("KSEM_CLOSED_LEAN_DIR", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    empty_env_child.stdin.take().unwrap().write_all(valid_input).unwrap();
    let empty_env_out = empty_env_child.wait_with_output().unwrap();
    assert_eq!(empty_env_out.status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 5) CLI: 알 수 없는 플래그, 비UTF-8 표준 입력, 끊긴 출력 파이프에서 패닉(101) 대신 종료 코드 2 반환
    let bad_flag = Command::new(bin).arg("--certs").output().unwrap();
    assert_eq!(bad_flag.status.code(), Some(2));

    let mut non_utf8 = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    non_utf8.stdin.take().unwrap().write_all(&[0xff, 0xfe, b'\n']).unwrap();
    let non_utf8_out = non_utf8.wait_with_output().unwrap();
    assert_eq!(non_utf8_out.status.code(), Some(2));

    let mut broken_pipe = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(broken_pipe.stdout.take());
    broken_pipe.stdin.take().unwrap().write_all(valid_input).unwrap();
    let broken_status = broken_pipe.wait().unwrap();
    assert_eq!(broken_status.code(), Some(2));
}

#[test]
fn lean_closed_tables_rows_follow_items_and_enforce_byte_budget_and_ranges() {
    let g = g(); // 규칙 2개, 기호 3개
    let c = recognize(&g, &[vec![1]], 0).unwrap();
    // 양성: 작은 차트의 표는 항목을 모두 보존하고 byLhs 를 그대로 싣는다.
    let (ts, bs, ws) = lean_closed_tables(&g, &c.items, c.n).unwrap();
    assert_eq!(bs, format!("{:?}", g.by_lhs));
    for it in &c.items {
        assert!(ts.contains(&format!("({}, {})", it.dot, it.org)), "T 누락: {it:?}");
        if g.rules[it.ri].rhs.get(it.dot).is_some() {
            assert!(ws.contains(&format!("({}, {}, {})", it.ri, it.dot, it.org)), "W 누락: {it:?}");
        }
    }
    // 표 행 수는 `n` 이 아니라 실제 최대 항목 위치(`k`)에서 정해진다.
    let probe = c
        .items
        .iter()
        .find(|it| it.org == 0 && g.rules[it.ri].rhs.get(it.dot).is_some())
        .cloned()
        .unwrap();
    let vec_hdr = std::mem::size_of::<Vec<()>>();
    let row_bytes = 2 * vec_hdr + (g.rules.len() + g.num_syms) * vec_hdr;
    let entry_bytes = 2 * vec_hdr;
    let max_ok_rows = (MAX_LEAN_TABLE_BYTES - entry_bytes) / row_bytes;
    // 양성 경계: 예산 안 최대 행 수까지는 통과하고, 실제 k+1 행만 만든다.
    let mut ok_item = probe.clone();
    ok_item.k = max_ok_rows - 1;
    let (ts_ok, _, ws_ok) =
        lean_closed_tables(&g, std::slice::from_ref(&ok_item), max_ok_rows + 10).unwrap();
    assert!(ts_ok.starts_with("[[],\n [],"));
    assert!(ts_ok.contains(&format!("({}, {})", ok_item.dot, ok_item.org)));
    assert!(ws_ok.contains(&format!("({}, {}, {})", ok_item.ri, ok_item.dot, ok_item.org)));
    // 음성 경계: 한 행만 더 필요해도 할당 전에 명시적 Err.
    let mut over_item = probe.clone();
    over_item.k = max_ok_rows;
    let err = lean_closed_tables(&g, &[over_item], max_ok_rows).unwrap_err();
    assert!(err.contains("상한 초과"), "err={err}");
    // 행 수가 usize 를 넘는 입력도 Err.
    let mut max_item = probe.clone();
    max_item.k = usize::MAX;
    assert!(lean_closed_tables(&g, &[max_item], usize::MAX).is_err());

    // 음성: 범위 밖 항목은 조용히 버리지 않고 Err.
    let mut k_over_n = probe.clone();
    k_over_n.k = 5;
    assert!(lean_closed_tables(&g, &[k_over_n], 4).is_err());
    let mut org_over_k = probe.clone();
    org_over_k.k = 1;
    org_over_k.org = 2;
    assert!(lean_closed_tables(&g, &[org_over_k], 4).is_err());
    let mut dot_over_rhs = probe.clone();
    dot_over_rhs.dot = 99;
    assert!(lean_closed_tables(&g, &[dot_over_rhs], 4).is_err());
    let mut ri_over_rules = probe.clone();
    ri_over_rules.ri = 99;
    assert!(lean_closed_tables(&g, &[ri_over_rules], 4).is_err());
}


fn parse_lean_nat_lists(s: &str) -> Vec<Vec<usize>> {
    let trimmed = s.trim();
    assert!(trimmed.starts_with('[') && trimmed.ends_with(']'));
    let inner = trimmed[1..trimmed.len() - 1].trim();
    if inner.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '[' => {
                if depth == 0 {
                    start = idx;
                }
                depth += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    let sub = inner[start + 1..idx].trim();
                    let row = if sub.is_empty() {
                        Vec::new()
                    } else {
                        sub.split(',')
                            .map(|tok| tok.trim().parse::<usize>().unwrap())
                            .collect()
                    };
                    out.push(row);
                }
            }
            _ => {}
        }
    }
    out
}

/// Lean KLawC.Theories.EarleyCert.reqOk 의 정의를 그대로 옮긴 검증기.
fn mirror_lean_req_ok(g: &Grammar, sym_req_lists: &[Vec<usize>], rule_req_lists: &[Vec<usize>]) -> bool {
    let rules_ok = (0..g.rules.len()).all(|ri| {
        let r = &g.rules[ri];
        let rq = rule_req_lists.get(ri).cloned().unwrap_or_default();
        let rhs_u: Vec<usize> = r
            .rhs
            .iter()
            .flat_map(|&x| sym_req_lists.get(x).cloned().unwrap_or_default())
            .collect();
        let lhs_sr = sym_req_lists.get(r.lhs).cloned().unwrap_or_default();
        rq.iter().all(|t| rhs_u.contains(t)) && lhs_sr.iter().all(|t| rq.contains(t))
    });
    // Lean `reqOk` 는 단말 검사를 `List.range symReq.length` 범위로 돈다(길이가 어긋나면 그 자체가 어긋남).
    let terms_ok = (0..sym_req_lists.len()).all(|s| {
        g.is_nonterm(s)
            || sym_req_lists
                .get(s)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .all(|x| x == s)
    });
    rules_ok && terms_ok
}

#[test]
fn ruleless_nonterminal_lean_req_ok_and_linear_certificate_and_mutated_bounds() {
    // 1) 규칙 없는 비-nullable 비단말(기호 1 = U)이 포함된 문법:
    //    0: S (NT), 1: U (규칙 없는 NT), 2: t0 (단말), 3: t1 (단말)
    let base_rules = vec![
        Rule { lhs: 0, rhs: vec![2], req: 0 },
        Rule { lhs: 0, rhs: vec![1, 3], req: 0 },
    ];
    let tmp = Grammar::new(4, 0b0011, 0, base_rules, None, None, Limits::default()).unwrap();
    let sr = sym_req(&tmp);
    // U(1)는 생성 규칙이 없고 nullable도 아니므로 전체 단말 마스크(0b1100)를 유지한다.
    assert_eq!(sr[1], 0b1100);
    assert_eq!(sr[0], 0b0100); // S -> t0 갈래와의 교집합으로 t0 만 필수

    // 양성 대조: 고정점 요구 마스크로 생성한 문법의 lean_req 는 Lean reqOk 를 정확히 만족한다.
    let checked_rules = vec![
        Rule { lhs: 0, rhs: vec![2], req: sr[2] },
        Rule { lhs: 0, rhs: vec![1, 3], req: sr[1] | sr[3] },
    ];
    let g_req = Grammar::new(4, 0b0011, 0, checked_rules, None, None, Limits::default()).unwrap();
    let (srs, rrs) = lean_req(&g_req);
    let sr_lists = parse_lean_nat_lists(&srs);
    let rr_lists = parse_lean_nat_lists(&rrs);
    // 양성 대조가 공허하지 않게 정확한 값과 길이를 단언한다(빈 목록·길이 불일치가 통과하지 않음).
    assert_eq!(sr_lists.len(), g_req.num_syms, "symReq 길이는 num_syms 와 같아야 합니다");
    assert_eq!(rr_lists.len(), g_req.rules.len(), "ruleReq 길이는 규칙 수와 같아야 합니다");
    assert_eq!(srs, "[[2], [2, 3], [2], [3]]");
    assert_eq!(rrs, "[[2], [2, 3]]");
    assert!(mirror_lean_req_ok(&g_req, &sr_lists, &rr_lists));

    // 음성 대조: Lean reqOk 에서 단말 기호 요구 집합에 다른 단말을 섞거나, 우변 밖 단말 비트를 요구하면 거부된다.
    let mut bad_sr = sr_lists.clone();
    bad_sr[2].push(3);
    assert!(!mirror_lean_req_ok(&g_req, &bad_sr, &rr_lists));
    // 미러의 나머지 두 조건(lhs_sr ⊆ rule_req, rule_req ⊆ rhs_u)도 위반을 실제로 거부한다.
    let mut bad_lhs_subset = rr_lists.clone();
    bad_lhs_subset[0].clear();
    assert!(!mirror_lean_req_ok(&g_req, &sr_lists, &bad_lhs_subset));
    let mut bad_rhs_superset = rr_lists.clone();
    bad_rhs_superset[0].push(3);
    assert!(!mirror_lean_req_ok(&g_req, &sr_lists, &bad_rhs_superset));
    let bad_rule = vec![Rule { lhs: 0, rhs: vec![2], req: 1 << 3 }];
    assert_eq!(
        Grammar::new(4, 0b0011, 0, bad_rule, None, None, Limits::default()).err(),
        Some(Error::RuleReq(0))
    );

    // 2) 깊은 유도 사슬(어절 800개)에서 certificate 와 check_closed_with 가 완료되고
    //    check_certificate 를 통과한다. 이차 재스캔으로 되돌아가면 이 규모가 크게 느려지지만,
    //    시간 단언은 불안정하므로 규모 완료 자체를 회귀 가드로 둔다.
    let deep_lim = Limits { max_rules: 16, max_rhs: 4, max_len: 900 };
    // 0: S (NT), 1: A (NT), 2: t (단말)
    // S -> A S | A, A -> t (우재귀 사슬: 완성 순서가 뒤에서 앞으로 풀려 과거 retain 루프에서 O(N^2) 패스 유발)
    let deep_g = Grammar::new(
        3,
        0b011,
        0,
        vec![
            Rule { lhs: 0, rhs: vec![1, 0], req: 1 << 2 },
            Rule { lhs: 0, rhs: vec![1], req: 1 << 2 },
            Rule { lhs: 1, rhs: vec![2], req: 1 << 2 },
        ],
        None,
        None,
        deep_lim,
    )
    .unwrap();
    let deep_lat = vec![vec![2usize]; 800];
    let mut deep_chart = recognize(&deep_g, &deep_lat, 0).unwrap();
    assert!(deep_chart.parsed(0));
    let (cert, missing) = certificate(&deep_chart);
    assert_eq!(missing, 0);
    assert_eq!(cert.len(), deep_chart.items.len());
    assert_eq!(check_certificate(&deep_g, &deep_lat, &cert), Ok(()));
    assert!(check_closed_with(&deep_g, &deep_lat, 0, &deep_chart.items, true).is_ok());

    // 3) 음성/방어 대조: 공개 필드 Chart.items 에 근거 없는 항목이나 범위 밖 규칙 항목을 주입해도
    //    패닉하지 않고 missing 으로 정확히 집계하며, 방출된 인증서는 여전히 check_certificate 를 만족한다.
    let mut bogus_unjust = deep_chart.items[0].clone();
    bogus_unjust.dot = 1;
    bogus_unjust.k = 1;
    bogus_unjust.org = 0;
    let mut bogus_oob = deep_chart.items[0].clone();
    bogus_oob.ri = 999;
    deep_chart.items.push(bogus_unjust);
    deep_chart.items.push(bogus_oob);
    let (cert_mut, missing_mut) = certificate(&deep_chart);
    assert_eq!(missing_mut, 2);
    assert_eq!(check_certificate(&deep_g, &deep_lat, &cert_mut), Ok(()));
}

#[test]
fn tampered_public_fields_never_panic_in_certificate_sym_req_and_closed_check() {
    // 1) 변조된 `Grammar.num_syms = 100`: sym_req·lean_req·check_closed_with 가
    //    시프트 오버플로 패닉 없이 방어한다(u64 비트 폭으로 자름 / 유효하지 않은 기호 수로 거부).
    let rules = vec![
        Rule { lhs: 0, rhs: vec![1, 0], req: 1 << 2 },
        Rule { lhs: 0, rhs: vec![1], req: 1 << 2 },
        Rule { lhs: 1, rhs: vec![2], req: 1 << 2 },
    ];
    let g = Grammar::new(3, 0b011, 0, rules, None, None, Limits::default()).unwrap();
    let mut g_bad = g.clone();
    g_bad.num_syms = 100;
    let sr_bad = sym_req(&g_bad);
    assert!(sr_bad.len() <= MAX_SYMS, "변조된 num_syms 는 MAX_SYMS 로 잘려야 함: {}", sr_bad.len());
    let (srs_bad, rrs_bad) = lean_req(&g_bad);
    assert!(parse_lean_nat_lists(&srs_bad).len() <= MAX_SYMS);
    assert!(parse_lean_nat_lists(&rrs_bad).len() == g_bad.rules.len());
    assert!(check_closed_with(&g_bad, &[vec![70]], 0, &[], false).is_err());
    assert!(check_closed_with(&g_bad, &[vec![2]], 0, &[], false).is_err());

    // 2) 역포인터가 가리키는 앞 항목의 공개 필드 `dot` 만 `usize::MAX` 로 바꿔도
    //    certificate() 가 `ep.dot + 1` 오버플로 패닉 없이 missing 을 돌려주고,
    //    방출된 인증서는 check_certificate 를 통과한다.
    let lat = vec![vec![2usize]; 4];
    let mut chart = recognize(&g, &lat, 0).unwrap();
    assert!(chart.parsed(0));
    let target = {
        let mut found = None;
        'outer: for (id, it) in chart.items.iter().enumerate() {
            if it.dot == 0 {
                continue;
            }
            for e in chart.bps(id) {
                if let Some(p) = chart.slot(e.m, it.ri, it.dot - 1, it.org) {
                    if p != id {
                        found = Some(p);
                        break 'outer;
                    }
                }
            }
        }
        found
    };
    let p = target.expect("변조 대상 앞 항목을 찾지 못함");
    chart.items[p].dot = usize::MAX;
    let (cert, missing) = certificate(&chart);
    assert!(missing >= 1, "변조된 앞 항목에 기대던 항목은 missing 이어야 함: {missing}");
    assert_eq!(check_certificate(&g, &lat, &cert), Ok(()));
}

#[test]
fn tampered_scalars_and_rule_index_never_hang_or_panic() {
    // 양성 대조: 변조 없는 문법·차트는 그대로 동작한다.
    let g = g();
    let lat = [vec![1usize], vec![2]];
    let c = recognize(&g, &lat, 0).unwrap();
    assert_eq!(c.best_prefix(), 1);
    let (gs, _, _) = lean_cert(&g, &lat, &[]);
    assert!(gs.contains("nonterm := [true, false, false]"), "{gs}");

    // 음성 대조 1: `Chart.n = usize::MAX` 변조에서도 best_prefix가 변조값에 비례해
    // 훑지 않고 즉시 반환한다(과잉 무효화 방향, 패닉·무한 점유 없음).
    let mut c_bad = recognize(&g, &lat, 0).unwrap();
    c_bad.n = usize::MAX;
    assert!(c_bad.best_prefix() <= g.limits.max_len);

    // 음성 대조 2: `Grammar.num_syms = usize::MAX` 변조에서도 lean_cert의 nonterm
    // 목록이 MAX_SYMS로 잘린다.
    let mut g_bad = g.clone();
    g_bad.num_syms = usize::MAX;
    let (gs_bad, _, _) = lean_cert(&g_bad, &lat, &[]);
    let nonterm_list = gs_bad.split("nonterm := [").nth(1).and_then(|rest| rest.split(']').next()).expect("nonterm 목록 없음");
    assert_eq!(nonterm_list.split(", ").count(), MAX_SYMS, "{gs_bad}");

    // 음성 대조 3: 내용이 어긋난 by_lhs·rules 변조는 recognize 진입부에서 Err로
    // 거부된다(인덱스·시프트 패닉 없음).
    let mut g_by_lhs = g.clone();
    g_by_lhs.by_lhs[0] = vec![999];
    assert_eq!(recognize(&g_by_lhs, &lat, 0).err(), Some(Error::Mask));

    let mut g_rhs = g.clone();
    g_rhs.rules[0].rhs = vec![100];
    assert_eq!(recognize(&g_rhs, &lat, 0).err(), Some(Error::RhsSym(0)));

    let mut g_lhs = g.clone();
    g_lhs.rules[0].lhs = 100;
    assert_eq!(recognize(&g_lhs, &lat, 0).err(), Some(Error::RuleShape(0)));

    // 규칙이 by_lhs에서 빠진 변조(예측 누락으로 건전성이 깨지는 형태)도 거부한다.
    let mut g_missing = g.clone();
    g_missing.by_lhs[0].pop();
    assert_eq!(recognize(&g_missing, &lat, 0).err(), Some(Error::Mask));

    // 우변 길이를 늘려 dot_off와 어긋난 변조(슬롯 코드 겹침)도 거부한다.
    let mut g_dot = g.clone();
    g_dot.rules[1].rhs = vec![1, 1];
    assert_eq!(recognize(&g_dot, &lat, 0).err(), Some(Error::Mask));
}
