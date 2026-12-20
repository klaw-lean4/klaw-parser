# ksem-earley

`ksem` 한국 법령 문장 문법의 결정적 Earley 인식기, 공유 파스 포리스트(DAG) 추출기 및 Lean 4 인증서·닫힘 표 직렬화 라이브러리입니다 (`klaw-lean4#180`, `klaw-parser#6`).

구 `ksem/_ksem_fast.c` C 확장의 `run_earley_core`·`py_parse_dag`와 항목·역포인터·대기 목록 삽입 순서를 동일하게 유지해 같은 입력에서 노드 번호까지 동일한 결정적 DAG를 생성합니다. 런타임에 파이썬이나 LLM을 사용하지 않습니다.

## 주요 구성

| 모듈 / 항목 | 역할 |
|---|---|
| [`src/lib.rs`](src/lib.rs) `Grammar`, `Rule`, `Limits` | 문맥자유문법 검증(`num_syms <= 64`, `nonterm`·`nullable` 마스크, `elems_sym`·`args_sym`, `req` 고정점 상한) |
| [`src/lib.rs`](src/lib.rs) `recognize`, `recognize_with` | 세대 표(`Stamped`) 기반 요구 단말 비트마스크 가지치기 Earley 인식기 |
| [`src/lib.rs`](src/lib.rs) `extract_dag`, `count_trees` | 파싱 성공 차트에서 공유 포리스트(`Dag`: `sym_nodes`, `item_nodes`) 결정적 추출 및 파스 트리 개수 산출 |
| [`src/lib.rs`](src/lib.rs) `certificate`, `prune_certificate`, `check_certificate`, `check_closed`, `check_closed_with` | 파싱 유도 인증서 추출·가지치기 및 차트 닫힘 불변식 자체 검증 |
| [`src/lib.rs`](src/lib.rs) `lean_cert`, `lean_req`, `lean_closed_tables` | Lean 4 커널(`KLawC.Theories.EarleyCert`) `decide +kernel` 검증용 표·인증서 직렬화 |
| [`src/text.rs`](src/text.rs) `run`, `run_with`, `run_streaming` | 외부 의존성 없는 줄 단위 텍스트 프로토콜(`G`/`R`/`S`/`L`/`E` → `C`/`T`/`OK`/`NO`) 스트리밍 실행기 |

## 공개 필드 및 불변식 계약

- `Grammar`와 `Chart`는 다운스트림 직렬화·GPU 커널 업로드(`ksem-front`, `klaw-gpu`)의 무복사 읽기를 위해 메타데이터 필드(`num_syms`, `nonterm`, `nullable`, `rules`, `by_lhs`, `items` 등)를 공개하되, 내부 색인(`dot_off`, `dots`, `slots`, `bp`)은 비공개로 봉인해 검증되지 않은 외부 리터럴 생성을 차단합니다.
- 생성 이후 가변 참조로 공개 필드를 직접 수정하면 파싱·인증 건전성은 보장되지 않으나, 모든 공개 질의·인증·검증 함수(`slot`, `bps`, `best_prefix`, `extract_dag`, `certificate`, `check_certificate`, `check_closed_with`, `lean_cert`, `lean_closed_tables`, `sym_req`, `lean_req`)는 변조된 좌표·스칼라에서도 패닉하거나 변조값에 비례해 무한 점유·할당하지 않고 경계를 방어합니다. `recognize`/`recognize_with`는 내용이 어긋난 `by_lhs`·`rules` 변조를 진입부에서 `Err`로 거부합니다.

## 상한 및 자원 경계

- `MAX_SYMS = 64`: 기호 비트마스크가 `u64`이므로 문법 기호 수는 `1..=64`로 고정됩니다.
- `Limits::default()`: `max_rules: 256`, `max_rhs: 5`, `max_len: 63` (`MAX_TABLE_CELLS = 1 << 26` = 67,108,864칸 범위 안에서 조정 가능).
- `MAX_LEAN_TABLE_BYTES = 64 << 20` (64 MiB): `lean_closed_tables` 직렬화 시 할당 바이트 예산 상한.
- `text::MAX_TEXT_BYTES = 16 MiB`, `text::MAX_LINE_BYTES = 256 KiB`: 줄 단위 텍스트 실행기 입력 크기 상한.

## 줄 단위 텍스트 프로토콜 (`ksem_earley::text`)

입력 형식:

```text
G <기호 수> <비단말 마스크> <빈 규칙 기호 마스크> <Elems 또는 -1> <Args 또는 -1>
R <좌변> <요구 마스크> <우변 기호...>
S <시작 기호>
L <품사 번호...>
E
```

출력 형식(문장 `E`마다 즉시 기록 및 flush):

- `cert = true` 실행 시: `C <인증 항목 수> 0 ok <줄인 인증 항목 수> <비가지치기 항목 수> closed true true true` (인증·닫힘 검증이 하나라도 실패하면 조용히 `OK`를 내지 않고 즉시 `Err` 반환)
- 파싱 성공 시: (`cert = true`면 `T <파스 트리 수>` 출력 후) `OK <어절 수> <기호 노드 수> <항목 노드 수>` 뒤에 `s ...` 및 `i ...` DAG 노드 줄
- 파싱 실패 시: `NO <최장 접두 위치>`

## 환경변수

`ksem-earley` 코어 라이브러리(`recognize`, `extract_dag`)는 환경변수를 읽지 않습니다. [`src/text.rs`](src/text.rs)의 인증 실행(`run_with(..., true)` / `run_streaming(..., true)`)에서만 선택적 Lean 덤프 환경변수를 참조합니다.

| 환경변수 | 기본값 | 설명 |
|---|---|---|
| `KSEM_CLOSED_LEAN_DIR` | 미설정 (덤프 안 함) | 설정 시 문장마다 닫힘 검증 모듈(`Closed<NNNNN>.lean`)을 `create_new(true)`로 배타 생성합니다. 빈 값이거나 디렉터리가 아니면 오류로 중단합니다. |
| `KSEM_CERT_LEAN_DIR` | 미설정 (덤프 안 함) | 설정 시 파싱 성공 문장의 줄인 인증서 모듈(`Cert<NNNNN>.lean`)을 배타 생성합니다. 빈 값이거나 디렉터리가 아니면 오류로 중단합니다. |

## 빌드 및 검증

구 파이썬/C 확장 대조 스크립트(`compare.py`, `ksem/_ksem_fast.c`)는 순수 Rust 워크스페이스 전환과 함께 퇴역했으며, 현행 동치·경계·인증서 불변식은 모두 Rust 단위·통합 시험과 워크스페이스 회귀 게이트로 검증합니다.

```bash
# 크레이트 단독 빌드 및 단위·경계 시험
cargo build --locked -p ksem-earley
cargo test --locked -p ksem-earley

# 워크스페이스 전체 검증 (sentences.txt 100% 파싱 회귀 포함)
bash scripts/check.sh
```

관련 인터페이스 규격은 [`../../SPEC.md`](../../SPEC.md)를 참조하세요.
