# klaw-parser

한국 법령 문장 파싱·형태소/명사구 분석·지식베이스 용어 규칙 생성을 담당하는 Rust 워크스페이스입니다.

## 구성 크레이트

| 크레이트 | 역할 |
|---|---|
| [`crates/ksem-earley`](crates/ksem-earley/README.md) | `ksem` 문장 문법의 Earley 인식기, 공유 포리스트(DAG) 및 Lean 인증서 직렬화 |
| [`crates/ksem-front`](crates/ksem-front/README.md) | 문장층 앞단(`clean`·`split`·렉서·격자 태거·문법·K-최선 의미·IR), `klaw.spec.v1.sentence_ir` 단위 보존 방출·검증(`sentence-ir`, `verify-ir`) 및 `ksem-front` CLI |
| [`crates/klaw-knp`](crates/klaw-knp/README.md) | 명사구 층(`libkiwi` 0.25.0 동적 적재 + CYK + SQLite 캐시) 및 `klaw-knp` CLI |
| [`crates/klaw-kb`](crates/klaw-kb/README.md) | 국가법령정보센터 법령정보 지식베이스 용어·연계 수집, 게이트, 규칙표 생성 도구 |

## 요구 사항

- Rust `1.100.1` (`rust-toolchain.toml` 고정)
- Python 3 (`scripts/check.sh`의 `tests/sentences.txt` 회귀 검증용)
- (선택) `libkiwi` 0.25.0 및 Kiwi 모델 (`klaw-knp` 런타임 실행 시 `KLAW_KIWI_LIB`, `KLAW_KIWI_MODEL`)

## 검증

```bash
bash scripts/check.sh
```

`libkiwi` 실행 스모크까지 강제하려면 `KLAW_REQUIRE_KIWI=1`과 함께 `KLAW_KIWI_LIB`, `KLAW_KIWI_MODEL`을 지정합니다.

## 문서

- [SPEC.md](SPEC.md) — 워크스페이스 인터페이스 및 입출력 규격
- [MIGRATION.md](MIGRATION.md) — `klaw-lean4` 모노레포에서의 분할 이관 기록
- [CONTRIBUTING.md](CONTRIBUTING.md) — 기여 및 검증 절차
- [AGENTS.md](AGENTS.md) — 에이전트 작업 규칙
