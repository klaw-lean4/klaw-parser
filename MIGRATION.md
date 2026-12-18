# Migration Notes

- **Source**: Imported from `klaw-lean4/klaw-lean4@607125d8552e86190ad545dce7369da3eb3c2ee7`
- **Rust Toolchain Pin**: `1.100.1`

## 경로 이관 표

| 원본 경로 (`klaw-lean4/klaw-lean4`) | 이관 경로 (`klaw-lean4/klaw-parser`) |
|---|---|
| `rust/ksem-earley/` | `crates/ksem-earley/` |
| `rust/ksem-front/` | `crates/ksem-front/` |
| `rust/klaw-knp/` | `crates/klaw-knp/` |
| `rust/klaw-kb/` | `crates/klaw-kb/` |
| `tests/sentences.txt` | `tests/sentences.txt` |
| `LICENSE` | `LICENSE` |

## 이관 중 수정 사항

1. 워크스페이스 루트 `Cargo.toml`(`members = ["crates/*"]`, `resolver = "2"`), `rust-toolchain.toml`(`1.100.1`), `Cargo.lock`, `.gitignore` 신설.
2. `crates/klaw-kb/src/client.rs`의 User-Agent 저장소 URL을 `klaw-lean4/klaw-parser`로 갱신.
3. `crates/klaw-kb/src/model.rs` 및 `crates/klaw-kb/README.md`의 문서 경로를 `rust/ksem-front/`에서 `crates/ksem-front/`로 갱신.
4. 레거시 `scripts/check.sh` Phase 4의 `tests/sentences.txt` 100% 파싱 회귀 검증을 `scripts/check.sh`로 이관 (`ksem-front run` 기반 81개 입력 줄 / 85개 문장 전수 검증).

## 테스트 및 `libkiwi` 게이트 현황

- `cargo test --locked --workspace`: 전체 193개 테스트 통과 ( 누락  복구 포함), 1개 `#[ignore]` (`grammar::tests::compute_tags_500k_unique_words_zero_diff_and_speedup` — 50만 어절 대량 벤치마크, `--ignored --release` 전용).
- `libkiwi` 의존 실행 스모크(`klaw-knp tokens`): `KLAW_KIWI_LIB` 및 `KLAW_KIWI_MODEL`이 없는 CI 환경에서는 조용히 생략하지 않고 `SKIPPED (kiwi 없음: 1개 — klaw-knp libkiwi 실행 스모크)`를 명시 출력한다. `KLAW_REQUIRE_KIWI=1` 지정 시 미설치 환경에서 즉시 실패한다.
