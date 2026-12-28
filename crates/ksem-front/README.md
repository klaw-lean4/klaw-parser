# ksem-front

구 `ksem/ksem.py` 의 문장층 앞단 전체(원문 → 절 → 읽기·IR)를 순수 Rust 로 구현한 크레이트입니다 (`klaw-lean4#180`, `klaw-parser#3`).
단위마다 `clean`, `analyze_text`, `analyze_item` 을 결정적으로 수행하며, `klaw-spec@v0.1.0` 정규 `klaw.spec.v1.sentence_ir` 스트림 방출(`sentence-ir`)과 보존 등식 검증(`verify-ir`)을 담당합니다. 파이프라인에 파이썬이나 LLM 은 없습니다.

## 옮긴 것 (구 파이썬 대비 매핑 기록)

| 구 파이썬 모듈 (퇴역) | Rust 구현 |
|---|---|
| `ksem.py`: `clean`, `sentences`, `PROVISO`, `clauses`(`CLAUSE_SPLIT`, `CLAUSE_END_FIX`) | `src/lexer.rs` |
| `ksem.py`: `lex_refs`(`CITE_RX`, `ALIAS_RX`, 괄호 3겹, 산술 괄호 ⟦Ek⟧), `lex_pred`(`PRED_RULES` 31개, 조사 되돌리기) | `src/lexer.rs` |
| `ksem.py`: `_compute_tags`(격자 태거), `GRAMMAR`, 기호 번호(`_SYM_ID`), `NULLABLE`, 요구 마스크(`_RULE_REQ_MASK`), `RULE_COST`, `_sem_op_and_tag` | `src/grammar.rs` |
| `ksem.py`: `_parse_words` 의 C 확장 경로(`_ksem_fast.parse_eval`: K-최선 의미 평가, `np_str`, `arg_text`, `josa`) | `src/eval.rs` (+ `ksem-earley` 의 인식기와 포리스트) |
| `ksem.py`: `arith_of`, `ir_from_elems`, `analyze_clause`, `rank`, `analyze_item`, `analyze_text` | `src/analyze.rs` |
| `karith.py`: `number`, `tokens`, `parse_expr`, `sane`, `unwrap`, `is_arith`, `box_lines`, `formulas`, `has_table`, `variables`, `phrases` | `src/karith.rs` |
| `ktax.py`: `krw`, `_small`, `NUMK` | `src/karith.rs` |

명사구 층은 별도 크레이트인 [`crates/klaw-knp`](../klaw-knp/README.md) 가 담당하며, Earley 인식과 공유 포리스트(DAG)는 [`crates/ksem-earley`](../ksem-earley/README.md) 를 워크스페이스 경로 의존으로 씁니다.

## 빌드와 쓰기

```bash
# 워크스페이스 루트(klaw-parser/)에서 빌드 및 단위·통합 시험
cargo build --locked --release -p ksem-front
cargo test --locked -p ksem-front

# 1) 단건/배치 JSONL 요청 처리
target/release/ksem-front run [--jobs N] < 요청.jsonl > 결과.jsonl

# 2) klaw.spec.v1.ast → klaw.spec.v1.sentence_ir 단위 보존 스트림 방출
target/release/ksem-front sentence-ir [--input FILE|-] [--out FILE|-] [--jobs N] [--producer NAME] [--require-all-parsed]

# 3) klaw.spec.v1.sentence_ir 헤더·행 수·보존 등식 검증
target/release/ksem-front verify-ir [--input FILE|-] [--expected-units N] [--require-all-parsed]

# 4) 정규화 코드·규칙표 캐시 서명(schema: 1) JSON 조회
target/release/ksem-front --cache-sig
```

### `--cache-sig` 서브해시 전이 의존 폐쇄 및 조합 계약 (`#20`, `#26`)

`ksem-front --cache-sig`는 고정된 키 순서의 JSON(`schema`, `binary`, `bin_hash`, `sub_hashes`)을 출력하며, 각 코드 서브해시는 Rust 소스의 주석·비의미 공백·`#[cfg(test)]` 항목을 제거한 토큰 스트림과 기본 공통 빌드 메타(`Cargo.toml`, 워크스페이스 `Cargo.toml`·`Cargo.lock`·`rust-toolchain.toml`, `crates/buildsig.rs`, `build.rs`, `subhash_specs.rs`; `ksem-earley`를 링크하는 `bin_hash`·`tagger`·`earley_cfg`·`eval_ir`는 `../ksem-earley/Cargo.toml`을 추가 포함)까지 전이적으로 닫아 계산합니다. TOML/잠금 정규화는 주석·빈 줄·줄 앞뒤 공백·`CRLF -> LF`만 정리하고 줄 내부 토큰 간 공백(`a = 1` vs `a=1`)은 보수적으로 유지합니다(과소 무효화 방지).

| 키 | 도메인 접두사 | 포함 범위 (전이 의존 폐쇄) | 다운스트림 조합 계약 |
|---|---|---|---|
| `bin_hash` | `KSEM_ALL_` | `ksem-front/src/*.rs` 전체 + `ksem-earley/src/{lib,text}.rs`(`bin/ksem-earley.rs` 제외) + `ksem-earley/Cargo.toml` + 기본 공통 빌드 메타 + 두 규칙표 해시 결합 | 전체 바이너리·데이터 단일 무효화 키 |
| `sub_hashes.lex_pred` | `KSEM_L1_LEX_` | `src/{lexer,brackets,karith,py,pytables}.rs` + 기본 공통 빌드 메타(`ksem-earley/Cargo.toml` 미포함) | L1 정리·문장/절 분리·산술·술어 렉싱 불변성 판정 |
| `sub_hashes.tagger` | `KSEM_L2_TAG_` | `src/{grammar,py,pytables}.rs` + `ksem-earley/src/lib.rs` + `ksem-earley/Cargo.toml` + 기본 공통 빌드 메타 | L2 품사 격자 태거(`compute_tags`) 불변성 판정 |
| `sub_hashes.earley_cfg` | `KSEM_L2_CFG_` | `src/{grammar,py,pytables}.rs` + `ksem-earley/src/{lib,text}.rs` + `ksem-earley/Cargo.toml` + 기본 공통 빌드 메타 | L2 CFG 규칙·Earley 인식·SPPF 추출 불변성 판정 |
| `sub_hashes.eval_ir` | `KSEM_L3_EVAL_` | `src/{analyze,topic,eval,sentence_ir,prov,knorm,kterm,gpu_client,grammar,lexer,brackets,karith,py,pytables}.rs` + `ksem-earley/src/lib.rs` + `ksem-earley/Cargo.toml` + 기본 공통 빌드 메타 | L3 K-최선 의미 평가·IR 조립·폴백 재시도 전이 폐쇄 서명 (`delta_rules.rs`·`lib.rs`·`main.rs` CLI 래퍼만 제외되며 해당 파일 변경은 `bin_hash`에서 포착) |
| `sub_hashes.norm_rules` | `KSEM_DATA_NORM_` | `norm_rules.json` (`CRLF -> LF` 정규화 UTF-8) | 1차 폴백 규칙표(`rules_ver` 축) |
| `sub_hashes.builtin_kb_terms` | `KSEM_DATA_KB_` | `data/kb_term_rules.json` (`CRLF -> LF` 정규화 UTF-8) | 내장 지식베이스 용어 규칙표(`rules_ver` 축; 외부 `KLAW_KB_TERMS` 사용 시 소비자가 활성 파일 바이트를 함께 결합) |

- **부분 재사용 규칙**: 다운스트림(`klaw-sem` `UnitCas` 등)이 코드 변경 시 층별 캐시를 건너뛰려면 해당 층과 그 선행 층(`L1 -> L2 -> L3`)의 서브해시를 함께 대조해야 하며, `norm_rules`·`builtin_kb_terms`만 변경된 경우에는 1차 파싱 직접 성공(`UnitProvenanceSummary::is_primary_invariant() == true`) 유닛을 재사용하고 비불변 유닛은 `DeltaRuleFilter::may_affect` (`0-FN`, 선행 치환 전상·복문 `clauses`·무쉼표 장문 `clauses_long`·세미콜론/쉼표 균형 분할 `split_comma_chunks` 파생 표면 포함)로 필터링합니다.
- **워크스페이스 빌드 전제**: 의존성·매니페스트·툴체인 변경이 캐시 서명에서 절대 누락되지 않도록 `build.rs`는 워크스페이스 루트 `Cargo.toml`·`Cargo.lock`·`rust-toolchain.toml`, 형제 `crates/ksem-earley/Cargo.toml`, `crates/buildsig.rs`, `subhash_specs.rs` 존재를 강제(부재 시 fail-loud 빌드 패닉)합니다.

`run` 모드의 요청은 한 줄에 하나(JSONL)입니다. 결과는 입력과 같은 순서로 한 줄씩 나옵니다(2048줄 창 단위로 rayon 병렬 처리,
전체를 들고 있지 않음). 결과 줄은 구 파이썬 `json.dumps(…, ensure_ascii=False)` 와 바이트까지 같은 꼴입니다.

| `run` 요청 | 동작 | 결과 |
|---|---|---|
| `{"op": "text", "text": 본문, "article": bool}` | 조·항 문장 및 절 분석 (`analyze_text`) | `{"out": [절 결과, …]}` |
| `{"op": "item", "text": 본문}` | 호·목 항목 분석 (`analyze_item`) | `{"ok": ok, "res": r}` |
| `{"op": "clean", "text": 본문, "article": bool}` | 머리말·개정표지 정리 (`clean`) | `{"out": 글}` |
| `{"op": "karith", "text": 글}` | 산술식·표·변수 추출 (`is_arith`/`parse_expr`/`phrases`/`formulas`/`has_table`) | `{"is_arith", "parse_expr", "phrases", "formulas", "has_table"}` |

라이브러리로는 `ksem_front::{analyze_text, analyze_item, analyze_clause, clean}` 가 `py::V`(삽입 순서 dict 를 가진 JSON 값)를
돌려주고, `ksem_front::handle(줄)` 이 위 JSONL 한 줄을 처리합니다. `klaw-verify` 의 `klaw-sem` 은 이 라이브러리를 직접 호출합니다.

## 환경변수

| 환경변수 | 기본값 | 설명 |
|---|---|---|
| `KLAW_KB_TERMS` | 미설정·빈 값(공백뿐 포함): 내장 `crates/ksem-front/data/kb_term_rules.json` | 지식베이스 용어 2차 재시도 규칙 표 제어 (앞뒤 공백 제거·대소문자 무시 후 `0`·`off`·`false`·`no`·`n`·`f`·`disabled`·`disable` 8종이면 비활성화, 그 외 비어 있지 않은 값이면 외부 JSON 파일 경로 로드; `src/kterm.rs`) |
| `KLAW_GPU_FORCE_CPU` | 미설정 | 정확히 `"1"`로 설정 시 GPU 보조 프로세스를 끄고 CPU Earley 경로만 사용 (`src/gpu_client.rs`) |
| `KLAW_GPU_BACKEND` | 미설정 (`KLAW_GPU` 폴백) | GPU 백엔드 지정 (앞뒤 공백 제거·소문자화 후 비어 있지 않으면 `KLAW_GPU`보다 우선하며, `off`·`0`·`false`·`cpu`면 비활성화) |
| `KLAW_GPU` | 미설정 | `KLAW_GPU_BACKEND`가 미설정이거나 빈 값(공백뿐인 값 포함)일 때 참조하는 GPU 백엔드 제어 변수 (앞뒤 공백 제거·소문자화 후 비어 있거나 `off`·`0`·`false`·`cpu`면 비활성화) |
| `KLAW_GPU_BIN` | 자동 탐색 | `klaw-gpu` 보조 실행 파일 경로 직접 지정 |

## 현행 회귀 검증

구 파이썬 동치 대조 스크립트(`compare.py`)는 순수 Rust 워크스페이스 전환과 함께 퇴역했습니다. 현행 파싱 동치·경계·단위 보존 회귀는 아래 명령으로 검증합니다.

```bash
# ksem-front 단위·통합 시험 (karith, lexer, sentence_ir 경계 포함)
cargo test --locked -p ksem-front

# tests/sentences.txt 100% 파싱 회귀 및 klaw.spec.v1.sentence_ir 보존·절단 음성 대조
bash scripts/check.sh
```

## 역사적 포팅 동치 대조 기록 (2026-12-09 스냅샷)

> 아래 표와 수치는 구 파이썬 `ksem` 파이프라인을 Rust 로 이관할 당시(`klaw-lean4#180`, 2026-12-09 스냅샷) 퇴역한 대조 하네스로 측정한 역사적 기준 기록입니다.

| 표본 | 파일 | 요청(clean/item/text/karith) | 불일치 |
|---|---|---|---|
| `--sentences` + `tests/samples` | 21 | 453 | 0 |
| law/body 50개마다 | 113 | 31,180 (karith 제외) | 0 |
| law/body 7개마다 | 806 | 324,242 (100,381 / 79,735 / 72,063 / 72,063) | 0 |
| admrul/body 200개마다 | 122 | 10,571 (karith 제외) | 0 |
| ordin/body 1000개마다 | 163 | 12,336 (karith 제외) | 0 |
| law/body 에서 `┌` 가 있는 파일 4개마다 60개 | 60 | 5,488 (karith 제외) | 0 |

## 맞춘 파이썬 의미 (함정)

- **공백·숫자**: 정규식 `\s`·`\S`·`\d`, `str.strip()`, `str.split()` 은 유니코드 판정 표(`src/pytables.rs`, 포팅 당시 파이썬 유니코드 15.0 기준으로 생성)로 판정합니다. `\s` 는 U+001C~U+001F 를 포함하고 `\d` 는 Nd 전체(값까지)입니다. 정규식은 `py::translate` 가
  `\s`/`\S`/`\d` 를 그 표의 문자 클래스로 바꾸고, 클래스 안의 `[` 는 글자로 이스케이프합니다(Rust 는 중첩 클래스로 읽음).
- **정규식 엔진**: 앞보기·뒤보기·역참조가 있어 `fancy-regex`(역추적)를 씁니다. 왼쪽 우선·탐욕/게으른 반복은 파이썬과 같습니다.
  `re.fullmatch` 는 `\A(?:…)\z`, `rx.match(s, pos)` 는 손으로(`_PRED_JOSA_RESTORE_RX`). `STYLE_TAG` 의 역참조 `\1`(re.I 라
  대소문자 무시)는 `style|script` 두 갈래로 풀었습니다. 이 단계의 `sub`/`split`/`finditer` 정규식은 빈 일치를 내지 않아
  빈 일치 규칙 차이가 생기지 않습니다.
- **`$`**: 파이썬 `$` 는 끝의 줄바꿈 앞에서도 맞지만, clean 뒤의 글에는 줄바꿈이 없고 clean 의 `HEAD` 는 앞의 `\s*` 가
  줄바꿈을 먹으므로 Rust `$`(끝)와 같습니다.
- **`re.split(r"(?=[│├])", box)`**: 폭 0 분할이라 0 자리에서 맞으면 첫 조각이 `""` 입니다(손으로 자름).
- **상자 줄 표지**: 파이썬 `box_lines` 는 가로 구분선을 글 `"├"`, 분수 가로줄을 글 `"─"` 로 넣으므로 내용이 꼭 그 글인 줄도
  표지로 읽힙니다. 그대로 따랐습니다.
- **수**: `Fraction` 과 `krw` 는 큰 정수 유리수(`num-rational`)로 계산합니다. `Fraction("1.")`, `Fraction(".5")` 가 받는 꼴과
  `"0분의 1"`(분모 0 → None), `krw` 의 `ValueError` → `None` 을 따릅니다. 정수는 크기 제한 없이 JSON 에 씁니다.
- **같은 비용 안의 순서**: 파이썬(C 확장)은 의미값의 `repr` UTF-8 바이트 순으로 정렬합니다. 이 판은 repr 문자열을 만들지 않고
  구조로 비교합니다. 파이썬 repr 은 접두어 없는 부호(str 은 닫는 따옴표, 튜플은 짝 맞는 닫는 괄호로 끝남)라서, 튜플끼리는
  처음 다른 원소의 repr 비교로 정해지고, 한쪽이 앞부분이면 `)`·`,)`·`, ` 의 바이트를 견주면 됩니다(시험
  `cmp_repr_matches_repr_strings`). str 의 repr 은 따옴표 고르기·`\x`/`\u`/`\U` 이스케이프·`isprintable` 표까지 파이썬과 같습니다.
- **`rank`**: 호 IR 에는 `n`·`subj` 가 없어 `(0, True, repr(dict))` 순입니다. dict repr 을 그대로 만들어 견줍니다.
- **K-최선**: `(비용, 규칙, 순번)`·`(비용, 순번)` 정렬, K번째 값의 비용을 넘으면 멈추기, 같은 값 합치기, `sort_ties` 는 뿌리
  기호 노드에서만, 방문 중 노드는 빈 목록 — 모두 C판(`ksem-fast-py` 와 같음)을 따릅니다. 항목 노드에서는 값 `pk + (cv,)` 가
  해시 콘싱이라 `(pk, cv)` 짝이 같을 때만 같으므로, 뽑힌 K개만 튜플로 만듭니다(결과는 같고 할당이 줄어듦).
- **파이썬 예외 흉내**: 의미 함수의 `KeyError/IndexError/TypeError` 는 그 후보를 건너뜁니다(`np_str` 의 'leaf' 가 str 이
  아닌 값을 돌려주는 자리, `arg_text` 의 문자열 덧셈 등). 잘 만든 입력에서는 일어나지 않지만 같은 규칙으로 옮겼습니다.
- **키 순서**: `{**base, …}`, `res.update(sent, clause, role, text, ok)`, `ir["cost"]` 를 마지막에 붙이는 순서,
  `arith_of` 가 없는 키를 만들지 않는 것, `formulas` 의 `legend` 삽입 순서를 그대로 둡니다.
- **글자 단위**: `len(w)`, `w[:-len(suf)]`, `box[:80]` 은 코드포인트 단위입니다. `phrases` 의 `at` 정렬은 바이트 자리로 해도
  순서가 같습니다.

## 잰 값 (2026-12-09 포팅 당시 측정 기록)

law/body 7개마다(806개 법령, 요청 324,242개) 같은 요청 파일로, 같은 때 번갈아 두 번 잼(공용 서버라 부하에 따라
흔들림). 구 파이썬 비교 시에는 요청 목록을 메모리에 다 올린 채 대조 하네스의 `py_handle` 을 줄마다 부른 값이라 RSS 에 그 목록이
들어 있습니다. 결과 파일은 네 번 모두 구 파이썬 결과와 바이트까지 같았습니다.

| 실행 | 1회 시간 | 2회 시간 | 최대 RSS |
|---|---|---|---|
| 파이썬 (`ksem` + C 확장 `_ksem_fast`, 한 프로세스) | 173.7 s | 148.7 s | 922,188 KB |
| 고치기 전 `ksem-front run --jobs 1` | 201.0 s | 187.8 s | 48,132 KB |
| 지금 `ksem-front run --jobs 1` | 95.0 s | 101.7 s | 41,804 KB |
| 고치기 전 `ksem-front run --jobs 2` | 95.3 s | 107.1 s | 74,376 KB |
| 지금 `ksem-front run --jobs 2` | 43.9 s | 49.5 s | 68,028 KB |

- 세 번째로 `지금 jobs 1` → 파이썬 → `지금 jobs 1` 을 잇달아 재니 83.2 s, 148.5 s, 100.6 s 였습니다.
- 한 줄(스레드 하나)로 파이썬보다 1.46~1.83배(대개 1.5배 넘음), 고치기 전보다 1.9~2.1배 빠릅니다. 같은 1/16 표본을 부하가
  낮을 때 재면 파이썬 8.7~9.0 s, 고치기 전 9.4 s, 지금 4.7 s 였습니다. 메모리는 파이썬의 20분의 1 아래입니다.
- 정규식을 처음 쓸 때 컴파일하므로(`LazyLock`) 프로세스마다 첫 요청에 수십 ms 가 더 듭니다.

### 빠르게 한 것 (결과 바이트는 그대로)

`pprof`(SIGPROF 표본) 로 잰 뒤 큰 것부터 고쳤습니다. 모두 결과를 바꾸지 않는다는 근거가 있는 것만 넣었습니다.

- **같은 비용 묶음 정렬**(`eval.rs` `select_by`·`top_by`): 묶음 전체를 정렬하지 않고 앞 `rem` 개만 고릅니다
  (`select_nth_unstable` 뒤 그 부분만 정렬). (repr 비교, 자리) 는 전순서라 결과가 안정 정렬의 앞부분과 같습니다.
- **항목 노드의 후보 순서**: 한 항목 노드의 앞 값은 모두 (점 위치 − 1) 원소 튜플이라, `pk + (cv,)` 의 repr 비교는
  "앞 값끼리 비교, 같으면 자식 값끼리 비교" 와 같습니다. 그래서 앞 값을 많아야 `rem` 개까지만 repr 순으로 고르고, 앞 값
  묶음마다 필요한 만큼만 자식 값을 고릅니다(길이가 다르면 예전 구조 비교로 돌아감).
- **값 표 다시 쓰기**(`eval::Pooled`): 문장마다 새 `Store` 를 만들지 않고 스레드마다 하나를 비워 다시 씁니다(해시 표를 다시 키우는
  재해시가 사라짐). 글은 한 판(`String`)에 이어 두고 repr 도 그 뒤에 붙입니다. vid 번호는 같음 판정에만 쓰여 결과와 무관합니다.
  튜플 repr 비교 결과는 작은 직접 사상 캐시에 둡니다(값은 바뀌지 않으므로 비울 때까지 맞음).
- **할당 줄이기**: `apply`·`np_str`·`args_tail` 의 `to_vec`, 후보 목록의 `Vec` 복사를 없앴고, 같은 값 검사는 짧으면 훑고 길면
  해시 집합을 씁니다.
- **인식기**(`ksem-earley`): 칸 표를 스레드마다 하나 두고 세대 번호로 비웁니다(문장마다 표 전체를 채우지 않음). 칸은 `u32` 하나에
  (세대, 항목 번호)를 담고, (규칙, 점) 칸은 우변 길이만큼만 둡니다. 역포인터는 항목마다 `Vec` 대신 차트 한 판의 이은 목록입니다.
  포리스트 추출의 SipHash `HashMap` 두 개는 같은 세대 표로 바꿨습니다. 항목·노드 번호와 순서는 C 확장 기준과 동일하게 유지됩니다.
- **정규식**: `karith.phrases` 는 식마다 꼭 들어가는 글자(수와 `곱한`·`나눈`·`중` 등)가 없으면 정규식을 돌리지 않습니다.
  `is_arith` 의 빼기 정규식(뒤보기)은 빼기 글자가 있을 때만 돌립니다. `karith.tokens` 의 `SPLIT`(뒤보기가 있어 역추적
  기계로 돎)은 손으로 옮겼습니다(`split_next`; 갈래마다 탐욕 `\s*` 뒤에 공백 아닌 글자를 요구해 되짚기가 결과를 바꾸지
  않음). 시험 `split_matches_regex` 가 무작위 글 20만 개로 정규식과 일치 자리를 견줍니다. `py::sub` 는 묶음이 필요 없으므로
  `captures_iter` 대신 `find_iter` 를 씁니다.

## 설계 한계 및 참고 (v2 순수 Rust)

- 현행 파이프라인에서는 `klaw-verify` 의 `klaw-sem` 이 `ksem-front` 라이브러리를 직접 호출하며 구 `ksemcheck.py` 는 퇴역했습니다.
- 구 파이썬의 64어절 이상 별도 폴백 Earley 경로는 두지 않습니다. 현행 `src/analyze.rs`는 `analyze_clause_with`·`analyze_item_inner` 모두 90어절 초과(`words.len() > 90`)에서 `tooLong`으로 판정하고, `src/grammar.rs`가 `ksem-earley` 문법을 `Limits { max_len: 128, ..Limits::default() }`로 생성하므로 `1..=90`어절 전 구간이 `ksem-earley`로 처리됩니다(선택적 GPU 배치 예열인 `src/gpu_client.rs`만 `6..=63`어절 격자를 예열하고 `1..=5`·`64..=90`어절은 동일 `ksem-earley` CPU 경로로 처리합니다).
- 정규식 `\b`(`<img\b`, `HTML_TAG`)는 Rust 의 유니코드 단어 경계이며, 대소문자 접기도 Rust 유니코드 단순 접기를 따릅니다.
- 숫자 4300자리를 넘는 구 파이썬 `int()`/`Fraction()` 한도 오류와 깊은 괄호의 `RecursionError` 는 재현하지 않습니다.
