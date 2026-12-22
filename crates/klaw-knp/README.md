# klaw-knp — 한국어 법령 명사구 층 (`libkiwi` 0.25.0 + CYK)

구 파이썬 명사구 층(`ksem/knp.py`, kiwipiepy 0.25.1, 현재 퇴역)을 순수 Rust 로 구현한 크레이트입니다 (`klaw-lean4#180`).
형태소 분석은 Kiwi(C++) v0.25.0 을 C API(`include/kiwi/capi.h`) `dlopen` 으로 호출하고, 그 위의 명사구 CYK 문법과 2층 SQLite 캐시는 Rust 로 동작합니다.
모델은 프로세스당 한 번만 적재해 모든 스레드(rayon)가 공유합니다.

## 옮긴 것 (구 파이썬 대비 매핑 기록)

| 구 파이썬 (퇴역) | Rust 구현 |
|---|---|
| `kiwi()` (`Kiwi(num_workers=0)`), `tokenize` | `kiwi::Kiwi::load`, `Kiwi::tokenize` |
| `_template_of`, `REF_RX`, `_tag_of` | `np::template_of` |
| `_units_from_body` | `np::units_from_body` |
| `BIN`, `UNARY`, `_close`, `parse` (CYK, `MAX_READINGS`) | `np::parse` |
| `to_ir`, `flat`, `heads`, `np_key` | `np::to_ir`, `np::flat`, `np::heads`, `np::np_key` |
| `_analyze_body`, `_sub_refs`, `analyze` | `np::analyze_body`, `np::finish`, `Analyzer::analyze` |
| 명사구 표 줄 (`--knp` 표) | `row_of`, `row_line` |

## libkiwi 와 모델

- **판**: kiwipiepy 0.25.1 은 Kiwi 하위 모듈을 커밋 `6ffacb7c59da6fabf3cc7a6e6ee3652126fc6004`(태그 `v0.25.0`)에 고정합니다.
  libkiwi 는 이 판(`kiwi_version()` 이 `0.25.0`)이어야 합니다. 다른 판이면 적재를 거부합니다.
- **얻는 법** (저장소에 넣지 않습니다):
  - Kiwi 릴리스 `v0.25.0` 의 `kiwi_lnx_x86_64_v0.25.0.tgz`(macOS 는 `kiwi_mac_*`)를 받아 풀면 `lib/libkiwi.so` 가 있습니다.
  - 또는 소스(`git clone https://github.com/bab2min/Kiwi && git checkout v0.25.0 && git submodule update --init --recursive`)를
    `cmake -DCMAKE_BUILD_TYPE=Release -DKIWI_BUILD_TEST=0 -DKIWI_BUILD_CLI=0 -DKIWI_BUILD_EVALUATOR=0 -DKIWI_BUILD_MODEL_BUILDER=0 -DKIWI_USE_MIMALLOC=0`
    로 빌드합니다(`cmake --build . --target kiwi`). `src/CoNgramModel.cpp` 하나를 컴파일하는 데 3 GB 넘게 듭니다.
- **경로**: 라이브러리는 `--kiwi-lib` 또는 `KLAW_KIWI_LIB`(없으면 시스템 탐색 `libkiwi.so`), 모델 디렉터리는 `--kiwi-model` 또는 `KLAW_KIWI_MODEL` 로 지정합니다.
- **링크**: 빌드할 때 링크하지 않고 실행 중에 `dlopen`(libloading) 합니다. 그래서 `libkiwi` 가 없는 환경에서도 `klaw-knp`·`klaw-rec`·`klaw-sem` 빌드가 가능하며, 실행 스모크 강제가 필요할 때는 `scripts/check.sh` 에 `KLAW_REQUIRE_KIWI=1` 을 지정합니다.
- **라이선스**: Kiwi 0.25.0 과 모델은 Apache-2.0 입니다(예전 판의 LGPL 이 아님; 릴리스의 `LICENSE`·`NOTICE` 확인).
  배포물에 libkiwi 를 넣게 되면 Kiwi 의 NOTICE 와 그 제3자 구성요소(Eigen MPL2, cpp-btree, streamvbyte, cpuinfo,
  mimalloc, nlohmann/json) 고지를 `THIRD_PARTY_NOTICES.md` 에 더해야 합니다(사람 승인이 필요해 이 변경에는 넣지 않음).

## kiwipiepy 와 맞춘 설정 (함정)

- 빌드 선택 `KIWI_BUILD_DEFAULT`(이형태 통합·기본/오타/다어절 사전), 모델 종류 none, 방언 standard, 오타 교정기 없음.
- `tokenize` 의 match_options: `Match.ALL`(=63, C 의 `KIWI_MATCH_ALL` 과 다름) | `Z_CODA` | `OOV_CHR_MODEL`(oov_handling=None).
- 전역 설정: kiwipiepy 는 분석마다 파이썬 `KiwiConfig` 데이터클래스 값을 넘깁니다. `oov_global_weight` 가 **75**(C++ 기본 35)라
  `kiwi_set_global_config` 로 같은 값을 넣습니다. 데이터클래스에 없는 칸(`max_unk_form_size_followed_by_j_class`,
  `oov_cut_off_threshold`, `oov_total_smoothness`)은 C++ 기본값.
- 위치: Kiwi 는 UTF-16 위치를 줍니다. kiwipiepy 처럼 코드 포인트 위치로 바꿉니다(시작 내림, 끝 올림). 본문 밖에서 시작한 토큰은 버리고,
  본문 끝을 넘어 뒤에 붙인 문맥(`에 관한 규정`)까지 걸친 토큰은 본문 부분만 씁니다(예전에는 문맥 글자까지 단위가 됐습니다, #755).
  NUL(U+0000)이 들어 있는 본문, 음수·상한(1,048,576) 초과 토큰 수, 본문 범위 밖 위치, UTF-8 로 읽지 못하는 표기·태그, 빈 표기는 빈 결과가 아니라 오류입니다.
  본문의 공백 아닌 글자를 어떤 토큰도 덮지 않거나 토큰 시작 위치가 뒤로 가면 그 본문은 형태소 실패로 돌리고 까닭을 남깁니다(빠진 토큰이 조용히 사라지던 경로, #815).
  길이 0 토큰은 줄어든 말에서 복원된 문법 형태소(`하려는` ← `하려고 하는` 의 `하/VX`, `자라` ← `자이라` 의 `이/VCP`)라 정상으로 받습니다.
  다만 옆에 어떤 토큰도 덮지 않은 글자가 있거나 서로게이트 쌍 가운데를 가리키면 오류이고, `VCP`·`VX`·`VV`·`XSV`·`XSA` 가 아닌 태그(명사·조사·어미 등)면 그 본문을 형태소 실패로 돌립니다(#11, #44).
  이때 복원된 길이 0 토큰(`하`·`이`)은 단위 표기(`하려고하는`·`의사이라는`)에 들어가 원문 글자열(`하려는`·`의사라는`)보다 길어지므로, 원문 글자 완전 일치를 요구하는 형태소 캐시(`rm`) 대조(`units_match_body`)는 의도적으로 통과하지 않고 생략되며 대신 같은 프로세스의 인메모리 메모(`BoundedMemo`)와 문법 층 캐시(`rg`)가 결과를 캐시합니다(캐시 유무·콜드/웜 결과 바이트 100% 동일, `INV-02`·`INV-05`·`INV-06`).
- 태그: C API 는 `VV-R`/`VV-I` 꼴을 줍니다. knp.py 는 `tag.split("-")[0]` 만 씁니다.
- `str.strip`·`\s` 는 파이썬 `isspace`(U+001C..U+001F 포함), `\d` 는 유니코드 Nd(블록 표, `int()` 값까지).
- CYK 칸은 기호를 넣은 차례를 지킵니다(`_close` 가 차례대로 돌고 `MAX_READINGS` 에서 자르므로 결과가 차례에 달림).
  나무는 해시 콘싱해 `t not in lst` 가 번호 비교가 됩니다.
- `flat` 은 접속 dict 에 붙은 det/rel/gen 을 **보존합니다**(예전에는 버렸습니다). 버리면 `위원장의 (승인 및 지명)` 의 첫 읽기가
  수식어 없는 `승인 및 지명` 으로 변질돼, 다른 읽기와 구분되지 않습니다(#755).
- 자리표시자 표지는 본문에 없는 제어 문자(U+0001–U+0007 중 첫 번째)를 골라 `finish` 가 되돌립니다. 본문에 원래 있던
  `\x01<숫자>\x01` 같은 표기를 인용으로 바꾸지 않습니다(#755).
- IR dict 의 같음은 열쇠 차례와 무관하고, 중복 열쇠는 개수까지 맞아야 합니다(`x not in irs`).
- `np_key` 는 값 안의 구분자(`\ , = [ ] { }`)를 이스케이프합니다. 없으면 `{"a": "x,b=y"}` 와 `{"a":"x","b":"y"}`, 문자열 `"[a,b]"` 와 목록이 같은 열쇠가 됩니다(#815).
- 입력 한 줄 원시 바이트 상한은 1 MiB(`MAX_LINE_BYTES`), 원문·본문 상한은 각각 512 KiB(`MAX_TEXT_BYTES`)·128 KiB(`MAX_BODY_BYTES`), 단위 수 상한은 512(`MAX_UNITS`)이며, 넘으면 형태소 토큰화·CYK·캐시 저장 전에 `truncated: true` 로 실패를 알립니다. CYK 칸이 상한(8)에 차 단항 읽기를 버려도, 나무가 없어도 `truncated` 가 켜집니다(#815, #11).
  - 줄 상한은 줄 내용 바이트 기준으로 줄바꿈과 CRLF 의 `\r` 을 세지 않으며(`\r` 은 바로 뒤 `\n` 이 올 때만 지웁니다; 개행 없는 마지막 줄 끝의 `\r` 는 내용), 배치 하나의 입력 바이트 합도 16 MiB(`MAX_BATCH_BYTES`)에서 끊어 최대 약 17 MiB까지만 메모리에 쌓습니다.
  - 상한 초과 처리는 명령마다 다릅니다: `table`·`bodies` 는 그 줄을 `truncated: true` 결과로 내지만, `tokens` 는 결과 칸이 없어 그 줄 오류로 실행 전체가 실패합니다(파일 산출물은 확정되지 않고, 표준 출력은 앞선 배치까지 나간 부분 출력이 남을 수 있습니다). `MAX_TEXT_BYTES` 를 넘은 `table` 줄의 `--templates` 열쇠는 빈 본문 대신 앞 64글자·길이·해시 꼬리를 넣어 서로 다른 거대 입력이 같은 열쇠로 뭉치지 않게 합니다.
- 어미(ETM·EC·ETN)는 단위 종류만 바꾸지 않고 표기에 남기고, 기호 토큰은 단위가 되지 않지만 명사 경계를 만듭니다(`승인/지명` 이 한 단위로 합쳐지지 않음).
  웹·이모지 토큰(`W_URL`·`W_EMAIL`·`W_HASHTAG`·`W_MENTION`·`W_EMOJI`)은 명사로 봅니다(#815).
- 표 줄은 `json.dumps(..., ensure_ascii=False)` 와 같은 바이트(`, `·`: ` 구분, 제어 문자 `\uXXXX`).

## 빌드 및 명령

```bash
cargo build --locked --release -p klaw-knp
cargo test --locked -p klaw-knp

target/release/klaw-knp table  --texts T.jsonl [--out K.jsonl|-] [--templates TPL.jsonl|-] [--jobs N] [--window N] [--kiwi-lib F] [--kiwi-model D]
target/release/klaw-knp tokens --texts T.jsonl [--out F|-] [--jobs N] [--window N] [--kiwi-lib F] [--kiwi-model D]
target/release/klaw-knp bodies --texts B.jsonl [--out F|-] [--jobs N] [--window N] [--kiwi-lib F] [--kiwi-model D]
target/release/klaw-knp --cache-sig
```

### `--cache-sig` 서브해시 전이 의존 폐쇄 및 조합 계약 (`#20`, `#26`)

`klaw-knp --cache-sig`는 고정된 키 순서의 JSON(`schema`, `binary`, `bin_hash`, `sub_hashes`)을 방출하며, 각 서브해시는 공통 토큰 정규화기(`crates/buildsig.rs`)와 공통 빌드 메타(`Cargo.toml`, 워크스페이스 `Cargo.toml`·`Cargo.lock`·`rust-toolchain.toml`, `build.rs`, `subhash_specs.rs`)를 포함합니다. TOML/잠금 정규화는 주석·빈 줄·줄 앞뒤 공백·`CRLF -> LF`만 정리하고 줄 내부 토큰 간 공백(`a = 1` vs `a=1`)은 보수적으로 유지합니다(과소 무효화 방지).

| 키 | 도메인 접두사 | 포함 범위 (전이 의존 폐쇄) | 다운스트림 조합 계약 |
|---|---|---|---|
| `bin_hash` | `KLW_KNP_ALL_` | `src/{kiwi,lib,main,np,store}.rs` + 공통 빌드 메타 | CLI(`main.rs`) 포함 전체 바이너리 무효화 키 |
| `sub_hashes.np_grammar` | `KLW_KNP_NP_` | `src/{np,kiwi}.rs` + 공통 빌드 메타 | 형태소 토큰화·단위 매핑·명사구 CYK 문법·IR 변환 계층 (`store.rs`·`lib.rs`·`main.rs` 전용 수정에 불변) |
| `sub_hashes.store` | `KLW_KNP_STORE_` | `src/{store,kiwi,np,lib}.rs` + 공통 빌드 메타 | 라이브러리 소비자(`Analyzer` + SQLite `Store` 캐시 검증 `units_match_body`/`readings_match_units`) 전이 폐쇄 서명 (`main.rs` CLI 전용 수정에만 불변) |

- 런타임 SQLite 캐시(`knp.sqlite`)의 형태소 이름공간(`rm<sha256>`)은 `Analyzer::load`가 적재된 심볼 주소(`dladdr` / `GetModuleFileNameW`)에서 확정한 실제 `libkiwi` 바이너리 SHA-256과 모델 내용 지문(절대 경로·`mtime`·심볼릭 링크 대상 경로 문자열 배제, 파일명 원시 바이트 정렬 순회 및 비UTF-8 무손실 경로 인코딩, 읽기 오류는 경로·오류 종류 기반 결정론적 격리 표식) 및 `crates/buildsig.rs` 정규화 토큰을 결합합니다. `Store::open_with_lib` / `try_namespaces_with_lib`에 단독 파일명(`libkiwi.so` 등)을 직접 넘긴 경우에도 사용자 공간 경로 추측을 하지 않고 OS 동적 로더(`dlopen`/`LoadLibraryW` + 심볼 매핑 경로 확정)로 실제 적재 대상을 해싱하며, 적재 경로를 확정할 수 없으면 상수 센티널 대신 즉시 `Err`를 반환해 과소 무효화를 차단합니다 (`namespaces_with_lib` 비실패 래퍼는 오류 시 호출마다 고유한 격리 태그를 생성하여 충돌을 막되 행/용량 정리 상한까지 누적될 수 있으므로, 실패 즉시 거부가 필요한 경로는 `try_namespaces_with_lib` 또는 `Store::open_with_lib`을 사용합니다). `build.rs`는 워크스페이스 `Cargo.toml`·`Cargo.lock`·`rust-toolchain.toml`·`crates/buildsig.rs`·`subhash_specs.rs` 부재 시 fail-loud 로 중단됩니다.

- `T.jsonl`: 줄마다 JSON 문자열(주어 글). `K.jsonl`: `_knp_rows` 와 같은 줄을 같은 차례로(klaw-rec·klaw-sem `--knp` 가 받는 표).
- `--templates`: 줄마다 `{"text","key","res"}` — `knp._analyze_body` 의 열쇠(`[body, n_refs]` 또는 `[body, n_refs, pfx]`)와 결과.
- 실행 경계(#755, #815): `--out` 이 `--texts` 와 같거나, `--templates` 가 입력·출력과 같으면 종료 코드 2 로 거부합니다(입력을 연 뒤 출력을 만들면 입력이 0줄이 됩니다).
  `--templates` 는 `table` 에서만 받습니다(`tokens`·`bodies` 에서는 쓰지 않고 파일만 절삭하던 경로). 빈 줄은 건너뛰지 않고 줄 번호를 붙여 오류입니다(줄 차례 대응).
  같은 플래그의 반복, `bodies` 의 잘못된 원소(문자열이 아닌 pfx·빈 pfx·넷째 원소·음수/거대 `n_refs`), 상한을 넘는 `--jobs`(`0`은 기본 rayon 스레드 풀)·`--window` 도 오류이고 패닉이 아닙니다.
  빈 입력 파일은 `texts=0` 성공이 아니라 오류입니다(예전에는 기존 `--out`·`--templates` 를 빈 파일로 만들었습니다). 명시한 빈 `--kiwi-lib`·`--kiwi-model`(공백뿐 포함)과
  UTF-8 이 아닌 인자도 오류입니다(예전에는 환경변수·시스템 탐색으로 조용히 폴백하거나 `args()` 에서 패닉했습니다).
- 산출물: `--out`·`--templates` 파일은 같은 폴더의 임시 파일에 쓰고, 모든 줄이 성공했을 때만 이름을 바꿉니다. 중간에 실패하면 임시 파일을 지우고 기존 산출물은 그대로 둡니다.
  `-` 는 `--out`·`--templates` 모두 표준 출력이고, 둘 다 `-` 이면 한 줄기에 뒤섞이므로 거부합니다. 병렬 처리에서 한 줄이 실패하면 그 줄 번호를 붙여 멈추고, 그때까지의
  산출물은 확정하지 않습니다(예전에는 `process::exit` 로 버퍼와 캐시 `pending` 을 버렸습니다). 표준 출력 등 비임시 스트림은 파일 백업을 지우기 전에 먼저 비우고,
  거기서 flush 가 실패하면 놓았던 파일 산출물까지 백업으로 되돌립니다(표준 출력 파이프·터미널에 이미 기록된 바이트는 OS 파일 기술자 특성상 되돌릴 수 없으므로 전체 원자성이 필요한 파이프라인은 파일 경로 `--out`·`--templates`를 사용합니다). 원자적 교체 성공 뒤 백업 파일 삭제만 실패한 경우에는 이미 확정된 정상 산출물을 거짓 실패로 깨뜨리지 않도록 표준 오류 경고만 남기며, 백업 이름은 실행마다 유일하게 생성(`create_unique`)되므로 삭제에 실패한 `.bak` 파일은 다음 실행에서 덮어써지지 않고 남을 수 있어 수동 정리가 필요합니다.

## 공유 캐시 (`knp.sqlite`)

`KLAW_KNP_CACHE`(없으면 `XDG_CACHE_HOME` 또는 `$HOME/.cache` 아래 `klaw/knp.sqlite`)의 두 층 캐시를 씁니다. 상대 `XDG_CACHE_HOME` 은
XDG 규격대로 무시합니다(#755).

- 값은 열쇠·이름공간과 함께 서명(SHA-256)해 저장하고, 서명이 없거나 맞지 않는 값(다른 판·다른 도구가 쓴 값, 손상, 열쇠를 바꿔 옮긴 값)은
  캐시 없음으로 보고 다시 계산합니다(#815). 서명이 맞아도 열쇠가 맞아도 값이 본문·단위와 대응하지 않으면 무효로 봅니다. 형태소 층은 자리표시자를 뺀
  글자열이 본문과 같은지, 자리표시자 번호가 인용 개수 안이고 본문과 개수가 같은지, 이 층이 만들 수 없는 단위(빈 표기·동사)와
  생성기가 만들 수 없는 단위 종류 열(첫 단위 Gen·Cj·Case·Cv, 전부 Case/Adv, 마지막이 N 이 아닌 열, Gen·Case 표면 불일치, Gen·Cj·Det·Vetm 뒤의 관형격·조사·접속·연결어미, 뒤에 Vetm 이 없는 Cv)이 없는지 봅니다.
  이 종류 열 검사는 생성기가 실제로 내는 종류 열과 모양이 같은 어휘 오염(예: 관형사 꼴 표기를 Adv 로 적은 열이나, `위원장이 승인하고 심의하여 지명한 사항`처럼 어간+EC 연쇄가 만드는 `Cv -> Cv` 종류 열과 구분되지 않는 표면 분할 오염)까지는 형태소 재분석 없이 막지 않으며, `_`·유니코드 16.0 결합 표시 전체(General_Category `M` = `Mn`·`Mc`·`Me`, 321구간 / 2,501 코드포인트 SHA-256 고정)·위/아래첨자·분수의 소실은 토큰 덮음 검사와 같은 술어로 거릅니다(반면 로마 숫자 `U+2160–U+2188`·원문자 `①` 등은 Kiwi 가 `SW` 기호 토큰으로 분류해 단위에서 제외하므로 토큰 덮음 검사와 캐시 대조 양쪽에서 의도적으로 제외됩니다). 보수적 종류 열 규칙(`의`로 끝나는 드문 `Adv`, 영숫자 포함 `Case` 등)이나 준말 복원 길이 0 토큰(`하려는` → `하려고하는`, #44)처럼 단위 표기가 원문 글자열과 달라지는 단위 열은 `units_match_body` 원문 글자 보존(`INV-02`·`INV-05`)을 느슨하게 풀지 않고 형태소 캐시(`rm`) 적재를 건너뛰어 재분석+문법 층 캐시(`rg`)로 안전하게 처리하며, 쓰기 경로(`put_morph`)도 동일한 `units_match_body`를 통과한 단위 열만 적재해 읽기가 매번 거부할 행이 SQLite 에 누적되는 낭비를 막습니다.
  문법 층은 읽기의 모든 표기가 단위 표기이고 GEN 을 뺀 단위가 **그 개수만큼** 읽기에 나오는지 봅니다. `readings` 상한(8)과 중복도 거부합니다.
- 실패 결과(`ok: false`)는 캐시에 넣지 않고, 캐시에 있어도 쓰지 않습니다. 읽기가 없어 단위와 대조할 것이 없기 때문입니다.
- 조회·쓰기 실패(기존 `kv` 스키마가 다른 경우 등)는 경고로 드러내고 그 실행에서는 캐시를 끊습니다. 성공한 flush 는 `pending` 을 비웁니다(예전에는
  성공해도 남겨 상한(512)에 닿은 뒤 전건을 다시 넣었습니다). 실패한 값도 버려 pending 이 상한을 넘지 않습니다.
- 캐시 파일이 행 수 상한(400,000행) 또는 저장 바이트 상한(256 MiB)을 넘으면 열 때와 실행 중 `flush` 마다 다른 이름공간 행부터 필요한 초과분만큼만 지우고, 그래도 넘으면 현재 이름공간에서 열쇠가 작은 행부터 지웁니다. SQLite 잠금 대기는 5초로 제한해 잠금 경합 시 무캐시 계산으로 즉시 전환합니다(#11).
  - 여기서 저장 바이트는 이름공간·열쇠·값의 **페이로드 바이트 합** 기준입니다. 실행 중 `flush` 마다 `VACUUM`을 수행하면 다중 프로세스·병렬 워커 전체에 배타 잠금(`SQLITE_BUSY`)과 `O(DB)` 재기록 증폭이 발생하므로, 행 수 상한(400,000행)·페이로드 상한(256 MiB) 이중 제한으로 논리 데이터 총량을 묶고 회수된 B-tree 자유 페이지는 후속 쓰기에서 제자리 재사용하도록 설계했습니다. 정리는 처음 한 번 통계를 재고 지운 행만큼 빼며 진행해 반복마다 전체 합산을 다시 돌지 않습니다.
  - 쓰기 쪽 열쇠(160 KiB)·값(256 KiB) 상한을 넘는 정상 결과는 캐시하지 않으며(결과에는 영향 없음), 읽기 쪽도 기존·오염 행의 원시 값이 값 상한(256 KiB)을 넘으면 SQLite 조회 단계(`length`/`CAST(v AS BLOB)`)에서 먼저 걸러 거대 문자열·JSON 파싱을 건너뛰고, 256 KiB 이내 JSON 파싱 뒤에도 단위 배열 길이가 512(`MAX_UNITS`)를 넘으면 `Vec<(K, String)>` 단위 벡터를 만들기 전에 캐시 없음으로 봅니다.
- 모델 지문은 깊이 256 상한(초과 시 `__depth_cap` 표식 기록)까지, 절대 경로·`mtime`·심볼릭 링크 대상 경로 문자열을 배제하고 풀어낸 실제 파일·디렉터리 내용(SHA-256 전체)·바이트 길이·빈 폴더·순환 여부만 파일명 원시 바이트 정렬 순회와 무손실 바이트 인코딩(`%XX`)으로 반영합니다(손실 변환이 서로 다른 이름을 같은 글자열로 만들거나 모델 폴더 이동 시 캐시가 깨지던 경로 차단, #20·#26).
  모델 내부 폴더·항목·파일 읽기 오류는 `(표식 종류, 상대 경로, 오류 종류)` SHA-256 기반 결정론적 격리 표식(`fp_err_tag`)으로 기록해 동일 상태 결정론(`INV-06`)과 배치 경로 이동 불변성·무오염 격리(`0` 오적중)를 동시에 보장합니다. 반면 비실패 래퍼 `namespaces_with_lib`에서 `libkiwi` 바이너리 적재·해싱이 실패한 경우에만 시각·PID·번호를 섞은 고유 격리 표식(`unique_fp_err_tag`)으로 미지정(`None`) 및 타 실행 캐시와의 충돌을 막고, 그렇게 생긴 격리 이름공간은 위 400,000행 / 256 MiB 페이로드 상한 정리에 의해 유계로 회수됩니다(실패 즉시 거부가 필요한 운영 경로는 `Store::open_with_lib` / `try_namespaces_with_lib` 사용).
- `KLAW_KNP_CACHE` 값은 앞뒤 공백을 자르지 않고, 끄는 값(`0`·`off`·`false`·`none` 등, 대소문자 무시)이면 캐시를 끄며, 상대 경로 `HOME` 은 받지 않습니다(작업 디렉터리에 따라 캐시 위치가 달라지지 않게).

klaw-rec·klaw-sem 은 이 크레이트를 라이브러리로 씁니다: `--kiwi-model DIR [--kiwi-lib F]` 를 주면 표 없이 그 자리에서 분석하고,
`--knp-templates FILE [--knp-keep IDS.json]` 은 분석한 글의 템플릿(keep 이 있으면 그 법령 id 에서 부른 글만)을 씁니다.

## 환경변수

현행 소스가 실제로 읽는 환경변수는 아래와 같습니다(구 파이썬 드라이버 시절의 `KLAW_RUST`, `KLAW_KIWI` 변수는 퇴역해 효과가 없습니다).

| 환경변수 | 참조 위치 | 설명 |
|---|---|---|
| `KLAW_KIWI_LIB` | `src/kiwi.rs` | `--kiwi-lib` 미지정 시 적재할 `libkiwi` v0.25.0 공유 라이브러리 경로 (미설정 시 시스템 라이브러리 경로 탐색) |
| `KLAW_KIWI_MODEL` | `src/kiwi.rs` | `--kiwi-model` 미지정 시 사용할 Kiwi 모델 디렉터리 경로 |
| `KLAW_KNP_CACHE` | `src/store.rs` | `knp.sqlite` 캐시 파일 경로 (`0`/`off`/`false`/`none` 등일 때 캐시 비활성화) |
| `XDG_CACHE_HOME`, `HOME` | `src/store.rs` | `KLAW_KNP_CACHE` 미설정 시 기본 캐시 경로(`$XDG_CACHE_HOME/klaw/knp.sqlite` 또는 `$HOME/.cache/klaw/knp.sqlite`; 상대 경로는 무시) |
| `KLAW_GPU_BIN` | `src/lib.rs` | GPU CYK 배치 커널 보조 바이너리(`klaw-gpu`) 경로 지정 (미설정 시 CPU CYK 사용) |
| `KLAW_REQUIRE_KIWI` | `scripts/check.sh` | `1`로 설정 시 `scripts/check.sh` 의 `libkiwi` 실행 스모크에서 라이브러리·모델 부재 시 `SKIPPED` 대신 즉시 실패 처리 |

## 현행 검증

구 파이썬 대조 스크립트(`compare.py`, `scripts/compare_build.py`, `tests/test_rust_pipeline.py`)와 파이썬 kiwipiepy 폴백 경로는 v2 순수 Rust 전환과 함께 퇴역했습니다. 현행 검증은 아래 명령으로 수행합니다.

```bash
# 단위·경계·캐시 무결성 시험
cargo test --locked -p klaw-knp

# 워크스페이스 전체 게이트 (libkiwi 스모크 강제 시 KLAW_REQUIRE_KIWI=1 지정)
bash scripts/check.sh
```

## 역사적 포팅 동치 대조 및 측정 기록 (2026-12-09 스냅샷)

> 아래 표와 수치는 구 파이썬 `kiwipiepy` 0.25.1 파이프라인을 Rust `klaw-knp`(`libkiwi` 0.25.0 공식 릴리스 `kiwi_lnx_x86_64_v0.25.0.tgz`)로 이관할 당시(`klaw-lean4#180`, 2026-12-09 스냅샷) 퇴역한 대조 하네스로 측정한 역사적 기록입니다.

모두 불일치 0 입니다. `--jobs 2`, `MemoryMax=3G`.

| 입력 | 형태소 (form, tag, start, len) | 표 줄 (바이트) | 템플릿 |
|---|---|---|---|
| `tests/samples` 8개의 주어 글 24 | 0 / 24 | 0 / 24 | 0 / 24 |
| law 20번째마다 282 + admrul 20번째마다 1219 + ordin 200번째마다 812 의 주어 글 20,588 | 0 / 20,588 | 0 / 20,588 | 0 / 20,588 |
| 전체 코퍼스 빌드가 남긴 캐시의 템플릿 열쇠 전부 52,100 | 0 / 52,100 | — | 0 / 52,100 |

처음 대조에서 형태소 1건이 태그 표시만 달랐습니다("이른 경우, 장관" 의 `이르`: kiwipiepy `VA-R`, C API `VA`).
kiwipiepy 의 `getTagStr` 규칙을 옮겨(`kiwi::py_tag`) 맞췄습니다. `-` 앞만 쓰므로 표·템플릿에는 영향이 없었습니다.

명사구 표 만들기(주어 글 20,588, 디스크 캐시 없음):

| | 시간 | 최대 RSS |
|---|---|---|
| 구 파이썬 `knp_table` jobs 1 | 30.0 s | 779 MB |
| 구 파이썬 `knp_table` jobs 2 | 17.4 s | 633 MB (작업자마다 모델 따로, 프로세스 셋) |
| `klaw-knp table` jobs 1 | 17.1 s | 620 MB |
| `klaw-knp table` jobs 2 | 13.2 s | 620 MB (프로세스 하나, 모델 하나) |

포팅 당시 파이프라인 비교(2026-12-09 스냅샷, 산출물 전건 SAME):

| 입력 | 구 파이썬 | kiwipiepy 표 → `libkiwi` (`all`) | kiwipiepy 표 → `libkiwi` (`all,sem`) |
|---|---|---|---|
| law/30 188 + admrul/60 407, `--no-lean` | 61.8 s, 903 MB, sem 53 s | 46.5 s, 919 MB, sem 40 s → 43.0 s, 938 MB, sem 37 s | 49.3 s, 959 MB, sem 45 s → 51.6 s, **668 MB**, sem 48 s |
| ordin/300 542 + 문맥 law 5640, `--no-lean` | 37.0 s, 1399 MB, sem 13 s | 31.3 s, 1026 MB, sem 13 s → 27.2 s, **721 MB**, sem 12 s | 31.1 s, 1032 MB, sem 17 s → 30.7 s, **720 MB**, sem 16 s |

- kiwipiepy 작업자(모델 약 283 MB씩)가 제거되어 ordin 표본 최대 프로세스 RSS 가 1026 → 721 MB, `all,sem` law+admrul 이 959 → 668 MB 로 감소했습니다.
- 현행 v2 파이프라인에서는 구 파이썬 피클 캐시(`_knp_cache.pkl`) 대신 본 크레이트의 SHA-256 서명 기반 SQLite 캐시(`knp.sqlite`)만 사용합니다.
