# klaw-parser Specification

## 범위

`klaw-parser`는 한국 법령 문장을 구조화된 중간표현(IR) 및 명사구 단위로 분석하는 파서 계층을 제공한다.

## 크레이트 계약

1. **`ksem-earley`**
   - 문맥자유문법(CFG) 규칙에 대한 Earley 인식기와 공유 포리스트(SPPF)를 제공한다.
   - 외부 런타임 의존성이 없다.
2. **`ksem-front`**
   - `ksem-front run [--jobs N]`: 표준 입력 JSONL(`{"op": "text"|"item"|"clean"|"karith", "text": "...", "article": bool}`)을 줄 단위로 처리해 동일 순서의 JSONL(`{"out": [...]}`)을 표준 출력으로 반환한다.
   - `ksem-front sentence-ir [--input FILE|-] [--out FILE|-] [--jobs N] [--producer NAME] [--require-all-parsed]`: `klaw-spec` (`v0.1.0`) `klaw.spec.v1.ast` 스트림(`StreamHeader` + `AstUnit`)을 읽어 단위 보존 등식(`input == ok + failed + skipped`)을 검증하고 `klaw.spec.v1.sentence_ir` 스트림(`StreamHeader` + `ClauseParseResult`)을 원자적으로 방출한다. 헤더·행 수 누락, 봉투·좌표 오류(중복 `UnitCoord` 포함), 보존 등식 불일치 시 종료 코드 `1`로 실패한다. 봉투 스킵은 `is_context_skeleton=true`, `Lifecycle::Deleted`, `norm_semantic_enabled=false`가 대상이며, `Live`/`Future`/`Expired` 단위는 `norm_semantic_enabled`를 단일 파싱 게이트로 삼는다(시효 구분이 필요한 소비자는 `coord`로 원본 `AstUnit` 봉투와 조인한다). 이와 별도로 `clean` 후 빈 텍스트, 삭제 전용 텍스트, `[수식]`·표 전용 비규범 텍스트는 각각 `empty_after_clean`, `deleted_clause_text`, `non_normative_formula_or_table` 사유로 스킵한다.
   - `ksem-front verify-ir [--input FILE|-] [--expected-units N] [--require-all-parsed]`: `klaw.spec.v1.sentence_ir` 스트림의 `StreamHeader.expected_rows`, 공허 `ParsedReadings` 부재, 단위·절 보존 등식을 검증한다.
   - 비규범 텍스트·플래그·출력 계약:
     - 호·목(`ItemCode` 존재) 단위를 포함한 `[수식]` 자리표시자 전용 텍스트(괄호 감싸기·끝 문장부호 변형, 예: `([수식])`, `[수식]:` 포함)는 비-item 단위와 동일하게 `SkippedByEnvelope`(`non_normative_formula_or_table`)로 보존한다. `[수식]에 따라 산정한다`처럼 규범 텍스트 일부로 쓰인 경우는 스킵하지 않는다.
     - `--require-all-parsed`는 `sentence-ir`·`verify-ir` 모두 `failed`뿐 아니라 `skipped`(`units.skipped`·`clauses.skipped`)도 0이어야 통과하며, 하나라도 있으면 종료 코드 `1`로 실패한다(모든 단위·절이 `ParsedReadings`여야 함).
     - `--out FILE`은 원자적 `rename` 교체가 가능한 정규 파일 또는 아직 없는 경로만 허용한다. 기존 경로가 심볼릭 링크(댕글링 포함)·디렉터리·`/dev/null`·FIFO 같은 비정규 파일이면 종료 코드 `1`로 거부하며 표준출력은 `--out -`(기본값)을 쓴다.
   - 비정상 CLI 인자는 패닉 없이 종료 코드 `2`로 종료한다.
   - `tests/sentences.txt`의 모든 법령 문장은 100% 파싱 성공(`ok: true` 및 `sentence_ir.v1` `failed == 0`)을 유지해야 한다.
3. **`klaw-knp`**
   - `libkiwi` `0.25.0`을 `dlopen`(`libloading`)으로 동적 적재한다. 빌드 시점 링크 의존성은 없다.
   - `KLAW_KIWI_LIB` / `KLAW_KIWI_MODEL` 미설정 시 단위·경계 테스트는 정상 실행되며, `scripts/check.sh`의 `libkiwi` 실행 스모크는 `KLAW_REQUIRE_KIWI=1`이면 실패, 아니면 명시적 `SKIPPED (kiwi 없음)`을 출력한다.
4. **`klaw-kb`**
   - 국가법령정보센터 지식베이스 Open API 수집 및 결정적 검증 게이트를 거쳐 `crates/ksem-front/data/kb_term_rules.json` 스키마의 정적 규칙표를 생성한다.

## 불변 조건

- `Cargo.lock`을 저장소에 추적하며 CI와 로컬 검증은 `--locked`로 실행한다.
- 공개 저장소에 내부 서버 IP, 호스트명, 내부 절대경로를 포함하지 않는다.
