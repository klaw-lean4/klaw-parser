# AGENTS.md — klaw-parser

## 작업 원칙

- 기본 브랜치는 `develop`이다. 모든 변경은 `develop` 기준 브랜치에서 PR로 제출한다.
- 모든 변경 후 `bash scripts/check.sh`를 실행해 `CHECK OK`를 확인한다.
- 테스트를 조용히 비활성화하거나 스킵하지 않는다. `libkiwi` 부재 시에는 `KLAW_REQUIRE_KIWI=1` 실패 / 미설정 시 명시적 `SKIPPED (kiwi 없음)` 규칙을 유지한다.
- `Cargo.lock`은 항상 최신 상태로 추적하며 `cargo build --locked --workspace` / `cargo test --locked --workspace`가 통과해야 한다.
- 공개 저장소에 내부 서버 IP, 호스트명, 내부 경로를 절대 커밋하지 않는다.
