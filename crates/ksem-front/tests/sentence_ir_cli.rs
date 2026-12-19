//! `ksem-front sentence-ir` / `verify-ir` CLI 통합·보존·원자적 스테이징 대조 시험 (`INV-01`~`INV-10`).
use klaw_spec::{
    AstUnit, CalendarDate, CorpusKind, DocRole, DocUid, Lifecycle, ScopeEnvelope, StreamHeader,
    UnitCoord, ValidWindow,
};
use ksem_front::{AST_SCHEMA_ID, SENTENCE_IR_SCHEMA_ID};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_ksem-front");
const SENTENCES_TXT: &str = include_str!("../../../tests/sentences.txt");

fn temp_test_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "ksem-front-sentence-ir-{tag}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn live_envelope() -> ScopeEnvelope {
    ScopeEnvelope {
        lifecycle: Lifecycle::Live,
        doc_role: DocRole::PrimaryNorm,
        hierarchy_level: 2,
        norm_semantic_enabled: true,
        is_context_skeleton: false,
        valid_window: ValidWindow {
            from: CalendarDate::new(2026, 1, 1).unwrap(),
            to: None,
        },
    }
}

fn sample_doc() -> DocUid {
    DocUid {
        corpus: CorpusKind::Law,
        raw_id: "001706".to_string(),
        mst: "253527".to_string(),
        eff_date: CalendarDate::new(2026, 1, 1).unwrap(),
    }
}

fn encode_ast_stream(units: &[AstUnit]) -> Vec<u8> {
    let mut buf = Vec::new();
    let hdr = StreamHeader {
        schema_id: AST_SCHEMA_ID.to_string(),
        producer: "ksem-front-test".to_string(),
        expected_rows: units.len() as u64,
    };
    serde_json::to_writer(&mut buf, &hdr).unwrap();
    buf.push(b'\n');
    for u in units {
        serde_json::to_writer(&mut buf, u).unwrap();
        buf.push(b'\n');
    }
    buf
}

#[test]
fn sentences_txt_full_stream_conserves_units_and_clauses() {
    let dir = temp_test_dir("sentences-txt");
    let lines: Vec<&str> = SENTENCES_TXT
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert_eq!(lines.len(), 81);

    let units: Vec<AstUnit> = lines
        .iter()
        .enumerate()
        .map(|(idx, text)| AstUnit {
            coord: UnitCoord(
                sample_doc(),
                format!("제{}조", idx + 1),
                Some(1),
                None,
                None,
            ),
            heading: None,
            text: (*text).to_string(),
            envelope: live_envelope(),
        })
        .collect();

    let ast_path = dir.join("ast.jsonl");
    let ir_path = dir.join("sentence_ir.jsonl");
    fs::write(&ast_path, encode_ast_stream(&units)).unwrap();

    let emit = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            ir_path.to_str().unwrap(),
            "--jobs",
            "2",
            "--require-all-parsed",
        ])
        .output()
        .unwrap();
    assert!(
        emit.status.success(),
        "sentence-ir failed: {}",
        String::from_utf8_lossy(&emit.stderr)
    );

    let verify = Command::new(BIN)
        .args([
            "verify-ir",
            "--input",
            ir_path.to_str().unwrap(),
            "--expected-units",
            "81",
            "--require-all-parsed",
        ])
        .output()
        .unwrap();
    assert!(
        verify.status.success(),
        "verify-ir failed: {}",
        String::from_utf8_lossy(&verify.stderr)
    );

    let summary: serde_json::Value = serde_json::from_slice(&verify.stdout).unwrap();
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["schema_id"], SENTENCE_IR_SCHEMA_ID);
    assert_eq!(summary["units"]["input"], 81);
    assert_eq!(summary["units"]["ok"], 81);
    assert_eq!(summary["units"]["failed"], 0);
    assert_eq!(summary["units"]["skipped"], 0);
    assert_eq!(summary["clauses"]["input"], 85);
    assert_eq!(summary["clauses"]["ok"], 85);
    assert_eq!(summary["clauses"]["failed"], 0);
    assert_eq!(summary["clauses"]["skipped"], 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mixed_parsed_failed_skipped_and_multi_sentence_items_conserve_units() {
    let mut skel_env = live_envelope();
    skel_env.is_context_skeleton = true;

    let mut del_env = live_envelope();
    del_env.lifecycle = Lifecycle::Deleted;

    let units = vec![
        AstUnit {
            coord: UnitCoord(sample_doc(), "제1조".into(), Some(1), None, None),
            heading: None,
            text: "신청인은 서류를 제출하여야 한다. 다만, 긴급한 경우에는 생략할 수 있다.".into(),
            envelope: live_envelope(),
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제2조".into(), Some(1), Some("2".into()), None),
            heading: None,
            text: r#"2. "단서시설"이란 토지에 정착하는 영구 구조물을 말한다. 다만, 임시천막은 제외한다."#
                .into(),
            envelope: live_envelope(),
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제3조".into(), Some(1), None, None),
            heading: None,
            text: "질병관리청장이 인정하는 경우 이를 조정할 수 있".into(),
            envelope: live_envelope(),
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제4조".into(), Some(1), None, None),
            heading: None,
            text: "시장은 허가를 취소할 수 있다.".into(),
            envelope: skel_env,
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제5조".into(), None, None, None),
            heading: None,
            text: "제5조 삭제".into(),
            envelope: del_env,
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제6조".into(), Some(1), None, None),
            heading: None,
            text: "[수식]".into(),
            envelope: live_envelope(),
        },
    ];

    let mut child = Command::new(BIN)
        .args(["sentence-ir", "--jobs", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&encode_ast_stream(&units))
        .unwrap();
    let emit = child.wait_with_output().unwrap();
    assert!(
        emit.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&emit.stderr)
    );

    // 1) 보존 등식 검증 통과: 6 units == 2 ok + 1 failed + 3 skipped, 8 clauses == 4 ok + 1 failed + 3 skipped
    let mut v_ok = Command::new(BIN)
        .args(["verify-ir", "--expected-units", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    v_ok.stdin.as_mut().unwrap().write_all(&emit.stdout).unwrap();
    let v_res = v_ok.wait_with_output().unwrap();
    assert!(
        v_res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&v_res.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&v_res.stdout).unwrap();
    assert_eq!(summary["units"]["input"], 6);
    assert_eq!(summary["units"]["ok"], 2);
    assert_eq!(summary["units"]["failed"], 1);
    assert_eq!(summary["units"]["skipped"], 3);
    assert_eq!(summary["clauses"]["input"], 8);
    assert_eq!(summary["clauses"]["ok"], 4);
    assert_eq!(summary["clauses"]["failed"], 1);
    assert_eq!(summary["clauses"]["skipped"], 3);

    // 2) --require-all-parsed 지정 시 failed == 1 이므로 exit 1로 거부되어야 한다.
    let mut v_strict = Command::new(BIN)
        .args(["verify-ir", "--require-all-parsed"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    v_strict
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&emit.stdout)
        .unwrap();
    let strict_res = v_strict.wait_with_output().unwrap();
    assert_eq!(strict_res.status.code(), Some(1));
}

#[test]
fn truncated_or_corrupt_streams_exit_nonzero_and_preserve_existing_output() {
    let dir = temp_test_dir("neg-controls");
    let out_path = dir.join("existing_out.jsonl");
    let sentinel = "SENTINEL_PRIOR_OUTPUT\n";
    fs::write(&out_path, sentinel).unwrap();

    // expected_rows=2 이지만 실제 AstUnit 이 1줄뿐인 누락(절단) 입력 -> exit 1 + 기존 산출물 보존 + .tmp 잔재 0개
    let u = AstUnit {
        coord: UnitCoord(sample_doc(), "제1조".into(), Some(1), None, None),
        heading: None,
        text: "시장은 허가를 취소할 수 있다.".into(),
        envelope: live_envelope(),
    };
    let mut truncated_ast = format!(
        "{{\"schema_id\":\"{AST_SCHEMA_ID}\",\"producer\":\"test\",\"expected_rows\":2}}\n"
    );
    truncated_ast.push_str(&serde_json::to_string(&u).unwrap());
    truncated_ast.push('\n');
    let in_path = dir.join("truncated_ast.jsonl");
    fs::write(&in_path, &truncated_ast).unwrap();

    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            in_path.to_str().unwrap(),
            "--out",
            out_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&out_path).unwrap(), sentinel);
    let leftover_tmps: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        leftover_tmps.is_empty(),
        "임시 파일 잔재가 남음: {leftover_tmps:?}"
    );

    // verify-ir 음성 대조군: 빈 입력, expected_rows=0, 행 누락, 빈 readings, 빈 줄, 잘못된 schema_id
    let bad_ir_streams: &[&[u8]] = &[
        b"",
        b"{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"test\",\"expected_rows\":0}\n",
        b"{\"schema_id\":\"klaw.spec.v1.ast\",\"producer\":\"test\",\"expected_rows\":1}\n",
        b"{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"test\",\"expected_rows\":2}\n{\"status\":\"skipped_by_envelope\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"\xec\xa0\x9c1\xec\xa1\xb0\",null,null,null],\"clause_index\":0,\"envelope_reason\":\"lifecycle=deleted\"}\n",
        b"{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"test\",\"expected_rows\":1}\n\n{\"status\":\"skipped_by_envelope\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"\xec\xa0\x9c1\xec\xa1\xb0\",null,null,null],\"clause_index\":0,\"envelope_reason\":\"lifecycle=deleted\"}\n",
        b"{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"test\",\"expected_rows\":1}\n{\"status\":\"parsed_readings\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"\xec\xa0\x9c1\xec\xa1\xb0\",null,null,null],\"clause_index\":0,\"readings\":[]}\n",
        b"{\xff}\n",
    ];

    for (idx, payload) in bad_ir_streams.iter().enumerate() {
        let mut child = Command::new(BIN)
            .args(["verify-ir"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(payload).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(1),
            "case #{idx} should fail with exit 1, stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_argument_errors_exit_2_without_panic() {
    let dir = temp_test_dir("arg-errors");
    let same = dir.join("same.jsonl");
    fs::write(&same, "ORIGINAL\n").unwrap();
    let s = same.to_str().unwrap();

    let bad_arg_sets: Vec<Vec<&str>> = vec![
        vec!["sentence-ir", "--input", s, "--out", s],
        vec!["sentence-ir", "--out", ""],
        vec!["sentence-ir", "--producer", "   "],
        vec!["sentence-ir", "--jobs", "0"],
        vec!["sentence-ir", "--jobs", "1", "--jobs", "2"],
        vec!["sentence-ir", "--unknown"],
        vec!["verify-ir", "--expected-units", "0"],
        vec!["verify-ir", "--input", "a", "--input", "b"],
        vec!["verify-ir", "--bogus"],
    ];

    for args in bad_arg_sets {
        let out = Command::new(BIN)
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "args={args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!err.contains("panicked"), "args={args:?}: {err}");
    }
    assert_eq!(fs::read_to_string(&same).unwrap(), "ORIGINAL\n");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn skipped_only_stream_requires_all_parsed_policy() {
    let mut del_env = live_envelope();
    del_env.lifecycle = Lifecycle::Deleted;
    let mut skel_env = live_envelope();
    skel_env.is_context_skeleton = true;
    let mut no_sem_env = live_envelope();
    no_sem_env.norm_semantic_enabled = false;

    let units = vec![
        AstUnit {
            coord: UnitCoord(sample_doc(), "제1조".into(), Some(1), None, None),
            heading: None,
            text: "제1조 삭제".into(),
            envelope: del_env,
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제2조".into(), Some(1), None, None),
            heading: None,
            text: "시장은 허가를 취소할 수 있다.".into(),
            envelope: skel_env,
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제3조".into(), Some(1), None, None),
            heading: None,
            text: "보조 참고 문장이다.".into(),
            envelope: no_sem_env,
        },
        AstUnit {
            coord: UnitCoord(sample_doc(), "제4조".into(), Some(1), Some("1".into()), None),
            heading: None,
            text: "[수식]".into(),
            envelope: live_envelope(),
        },
    ];

    // 1) 기본 모드: 전부 스킵이어도 보존 등식과 함께 rc 0 으로 방출된다.
    let mut child = Command::new(BIN)
        .args(["sentence-ir"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&encode_ast_stream(&units))
        .unwrap();
    let emit = child.wait_with_output().unwrap();
    assert!(
        emit.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&emit.stderr)
    );

    let out_text = String::from_utf8(emit.stdout.clone()).unwrap();
    let rows: Vec<serde_json::Value> = out_text
        .lines()
        .skip(1)
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r["status"] == "skipped_by_envelope"));
    let reasons: Vec<&str> = rows
        .iter()
        .map(|r| r["envelope_reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        vec![
            "lifecycle=deleted",
            "is_context_skeleton=true",
            "norm_semantic_enabled=false",
            "non_normative_formula_or_table",
        ]
    );

    // 2) verify-ir 기본 모드: rc 0, units 4 skipped 4
    let mut v_ok = Command::new(BIN)
        .args(["verify-ir"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    v_ok.stdin.as_mut().unwrap().write_all(&emit.stdout).unwrap();
    let v_res = v_ok.wait_with_output().unwrap();
    assert!(
        v_res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&v_res.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&v_res.stdout).unwrap();
    assert_eq!(summary["ok"], true);
    assert_eq!(summary["units"]["input"], 4);
    assert_eq!(summary["units"]["ok"], 0);
    assert_eq!(summary["units"]["failed"], 0);
    assert_eq!(summary["units"]["skipped"], 4);
    assert_eq!(summary["clauses"]["skipped"], 4);

    // 3) verify-ir --require-all-parsed: failed==0 이지만 skipped>0 이므로 rc 1
    let mut v_strict = Command::new(BIN)
        .args(["verify-ir", "--require-all-parsed"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    v_strict
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&emit.stdout)
        .unwrap();
    let strict_res = v_strict.wait_with_output().unwrap();
    assert_eq!(strict_res.status.code(), Some(1));
    let err = String::from_utf8_lossy(&strict_res.stderr);
    assert!(err.contains("skipped_units=4"), "stderr={err}");
    assert!(!err.contains("panicked"));

    // 4) sentence-ir --require-all-parsed --out: rc 1, 기존 산출물 보존 + .tmp 잔재 0
    let dir = temp_test_dir("require-all-skipped");
    let ast_path = dir.join("ast.jsonl");
    let out_path = dir.join("existing_out.jsonl");
    fs::write(&ast_path, encode_ast_stream(&units)).unwrap();
    fs::write(&out_path, "SENTINEL\n").unwrap();
    let strict_emit = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            out_path.to_str().unwrap(),
            "--require-all-parsed",
        ])
        .output()
        .unwrap();
    assert_eq!(strict_emit.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&out_path).unwrap(), "SENTINEL\n");
    let leftover_tmps = fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leftover_tmps, 0);

    // 5) 절 단위 스킵(parsed_readings + skipped_by_envelope 혼합)도 --require-all-parsed 가 rc 1 로 거부
    let mixed_stream = concat!(
        "{\"schema_id\":\"klaw.spec.v1.sentence_ir\",\"producer\":\"test\",\"expected_rows\":2}\n",
        "{\"status\":\"parsed_readings\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"제1조\",1,null,null],\"clause_index\":0,\"readings\":[{\"reading_id\":\"r0\",\"modality\":\"DECL\",\"subject\":null,\"condition\":null,\"consequence\":\"신고하여야 한다\"}]}\n",
        "{\"status\":\"skipped_by_envelope\",\"coord\":[{\"corpus\":\"law\",\"raw_id\":\"1\",\"mst\":\"1\",\"eff_date\":\"2026-01-01\"},\"제1조\",1,null,null],\"clause_index\":1,\"envelope_reason\":\"is_context_skeleton=true\"}\n"
    );
    let mut vm = Command::new(BIN)
        .args(["verify-ir", "--require-all-parsed"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    vm.stdin
        .as_mut()
        .unwrap()
        .write_all(mixed_stream.as_bytes())
        .unwrap();
    let vm_res = vm.wait_with_output().unwrap();
    assert_eq!(vm_res.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&vm_res.stderr).contains("skipped_clauses=1"));
    let mut v_ok2 = Command::new(BIN)
        .args(["verify-ir"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    v_ok2
        .stdin
        .as_mut()
        .unwrap()
        .write_all(mixed_stream.as_bytes())
        .unwrap();
    let v_ok2_res = v_ok2.wait_with_output().unwrap();
    assert!(v_ok2_res.status.success());
    let s2: serde_json::Value = serde_json::from_slice(&v_ok2_res.stdout).unwrap();
    assert_eq!(s2["units"]["ok"], 1);
    assert_eq!(s2["clauses"]["ok"], 1);
    assert_eq!(s2["clauses"]["skipped"], 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn output_directory_target_is_rejected_and_new_path_is_accepted() {
    // 플랫폼 무관 대조: 디렉터리 --out 거부, 아직 없는 경로 --out 허용, --out - 허용.
    let dir = temp_test_dir("out-targets-portable");
    let ast_path = dir.join("ast.jsonl");
    let units = vec![AstUnit {
        coord: UnitCoord(sample_doc(), "제1조".into(), Some(1), None, None),
        heading: None,
        text: "시장은 허가를 취소할 수 있다.".into(),
        envelope: live_envelope(),
    }];
    fs::write(&ast_path, encode_ast_stream(&units)).unwrap();

    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&res.stderr).contains("디렉터리"));

    let new_out = dir.join("new.jsonl");
    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            new_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert_eq!(fs::read_to_string(&new_out).unwrap().lines().count(), 2);

    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert_eq!(String::from_utf8(res.stdout).unwrap().lines().count(), 2);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn output_symlink_and_non_regular_targets_are_rejected_without_side_effects() {
    use std::os::unix::fs::symlink;
    use std::path::Path;

    let dir = temp_test_dir("out-targets");
    let ast_path = dir.join("ast.jsonl");
    let units = vec![AstUnit {
        coord: UnitCoord(sample_doc(), "제1조".into(), Some(1), None, None),
        heading: None,
        text: "시장은 허가를 취소할 수 있다.".into(),
        envelope: live_envelope(),
    }];
    fs::write(&ast_path, encode_ast_stream(&units)).unwrap();

    // 1) 심볼릭 링크 --out: 거부(rc 1), 링크·대상 파일·.tmp 모두 무변경
    let target = dir.join("target.jsonl");
    let link = dir.join("link.jsonl");
    fs::write(&target, "TARGET_SENTINEL\n").unwrap();
    symlink(&target, &link).unwrap();
    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            link.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(1));
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(err.contains("심볼릭 링크"), "stderr={err}");
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_to_string(&target).unwrap(), "TARGET_SENTINEL\n");
    let leftover_tmps = fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leftover_tmps, 0);

    // 2) /dev/null 같은 비정규 파일 --out: 거부(rc 1)
    if Path::new("/dev/null").exists() {
        let res = Command::new(BIN)
            .args([
                "sentence-ir",
                "--input",
                ast_path.to_str().unwrap(),
                "--out",
                "/dev/null",
            ])
            .output()
            .unwrap();
        assert_eq!(res.status.code(), Some(1));
        let err = String::from_utf8_lossy(&res.stderr);
        assert!(err.contains("정규 파일이 아닙니다"), "stderr={err}");
    }

    // 3) 디렉터리 --out: 거부(rc 1)
    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&res.stderr).contains("디렉터리"));

    // 3b) dangling 심볼릭 링크 --out: 대상이 없어도 링크 자체를 거부하고 링크를 보존한다
    let dangling = dir.join("dangling.jsonl");
    symlink(dir.join("missing-target.jsonl"), &dangling).unwrap();
    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            dangling.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&res.stderr).contains("심볼릭 링크"));
    assert!(fs::symlink_metadata(&dangling)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!dir.join("missing-target.jsonl").exists());

    // 3c) FIFO --out: 비정규 파일로 거부한다
    let fifo = dir.join("out.fifo");
    let mkfifo = Command::new("mkfifo").arg(&fifo).output().unwrap();
    assert!(
        mkfifo.status.success(),
        "mkfifo failed: {}",
        String::from_utf8_lossy(&mkfifo.stderr)
    );
    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            fifo.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&res.stderr).contains("정규 파일이 아닙니다"));

    // 4) 음성 대조: --out - 는 표준출력으로 정상 방출
    let res = Command::new(BIN)
        .args([
            "sentence-ir",
            "--input",
            ast_path.to_str().unwrap(),
            "--out",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
    let out = String::from_utf8(res.stdout).unwrap();
    assert!(
        out.starts_with("{\"schema_id\":\"klaw.spec.v1.sentence_ir\""),
        "out={out}"
    );
    assert_eq!(out.lines().count(), 2);

    let _ = fs::remove_dir_all(&dir);
}
