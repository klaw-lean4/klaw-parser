# Contributing to klaw-parser

## 개발 환경

- Rust `1.100.1` (`rust-toolchain.toml` 자동 적용)
- Python 3

## 변경 및 검증 절차

1. `develop` 브랜치에서 작업 브랜치를 생성합니다.
2. 코드를 수정하고 관련 단위/통합 테스트를 추가합니다.
3. 제출 전 반드시 전체 검증을 통과해야 합니다.

```bash
bash scripts/check.sh
```

4. PR 작성 시 `.github/PULL_REQUEST_TEMPLATE.md`의 항목을 채우고 `develop` 브랜치를 대상으로 생성합니다.
