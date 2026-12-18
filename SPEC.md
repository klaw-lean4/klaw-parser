# klaw-parser Specification

## 범위

`klaw-parser`는 한국 법령 문장을 구조화된 중간표현(IR) 및 명사구 단위로 분석하는 파서 계층을 제공한다.

## 크레이트 계약

1. **`ksem-earley`**
   - 문맥자유문법(CFG) 규칙에 대한 Earley 인식기와 공유 포리스트(SPPF)를 제공한다.
   - 외부 런타임 의존성이 없다.
2. **`ksem-front`**
   - `ksem-front run [--jobs N]`: 표준 입력 JSONL(`{"op": "text"|"item"|"clean"|"karith", "text": "...", "article": bool}`)을 줄 단위로 처리해 동일 순서의 JSONL(`{"out": [...]}`)을 표준 출력으로 반환한다.
   - 비정상 CLI 인자는 패닉 없이 종료 코드 `2`로 종료한다.
   - `tests/sentences.txt`의 모든 법령 문장은 100% 파싱 성공(`ok: true`)을 유지해야 한다.
3. **`klaw-knp`**
   - `libkiwi` `0.25.0`을 `dlopen`(`libloading`)으로 동적 적재한다. 빌드 시점 링크 의존성은 없다.
   - `KLAW_KIWI_LIB` / `KLAW_KIWI_MODEL` 미설정 시 단위·경계 테스트는 정상 실행되며, `scripts/check.sh`의 `libkiwi` 실행 스모크는 `KLAW_REQUIRE_KIWI=1`이면 실패, 아니면 명시적 `SKIPPED (kiwi 없음)`을 출력한다.
4. **`klaw-kb`**
   - 국가법령정보센터 지식베이스 Open API 수집 및 결정적 검증 게이트를 거쳐 `crates/ksem-front/data/kb_term_rules.json` 스키마의 정적 규칙표를 생성한다.

## 불변 조건

- `Cargo.lock`을 저장소에 추적하며 CI와 로컬 검증은 `--locked`로 실행한다.
- 공개 저장소에 내부 서버 IP, 호스트명, 내부 절대경로를 포함하지 않는다.
