#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "[1/5] bash -n scripts/check.sh"
bash -n scripts/check.sh

echo "[2/5] cargo build --locked --workspace"
cargo build --locked --workspace

echo "[3/5] cargo test --locked --workspace"
cargo test --locked --workspace

echo "[4/5] sentences.txt 100% parse regression (ksem-front run)"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
KSEM_FRONT_BIN="$TARGET_DIR/debug/ksem-front"
if [[ ! -x "$KSEM_FRONT_BIN" ]]; then
  echo "ERROR: ksem-front binary not found at $KSEM_FRONT_BIN" >&2
  exit 1
fi

python3 - "$KSEM_FRONT_BIN" "$ROOT/tests/sentences.txt" <<'PY'
import json, subprocess, sys

bin_path, sent_path = sys.argv[1], sys.argv[2]
with open(sent_path, encoding="utf-8") as f:
    lines = [l.strip() for l in f if l.strip() and not l.strip().startswith("#")]

if not lines:
    print("ERROR: tests/sentences.txt is empty", file=sys.stderr)
    sys.exit(1)

req = "\n".join(json.dumps({"op": "text", "text": s}, ensure_ascii=False) for s in lines) + "\n"
proc = subprocess.run([bin_path, "run"], input=req, text=True, capture_output=True, check=True)
outs = [json.loads(l) for l in proc.stdout.splitlines() if l.strip()]

if len(outs) != len(lines):
    print(f"ERROR: output line count mismatch ({len(outs)} != {len(lines)})", file=sys.stderr)
    sys.exit(1)

total_sents = 0
ok_sents = 0
failed = []
for line, obj in zip(lines, outs):
    sents = obj.get("out", [])
    if not sents:
        failed.append((line, "empty out"))
        continue
    for s in sents:
        total_sents += 1
        if s.get("ok"):
            ok_sents += 1
        else:
            failed.append((line, s.get("err") or "ok=false"))

print(f"sentences.txt regression: {ok_sents}/{total_sents} sentences OK ({len(lines)} input lines)")
if failed:
    for line, why in failed[:10]:
        print(f"  FAIL: {line[:80]} -> {why}", file=sys.stderr)
    sys.exit(1)
PY

echo "[5/5] klaw-knp libkiwi smoke gate"
KLAW_KNP_BIN="$TARGET_DIR/debug/klaw-knp"
if [[ -n "${KLAW_KIWI_LIB:-}" && -f "${KLAW_KIWI_LIB:-}" && -n "${KLAW_KIWI_MODEL:-}" && -d "${KLAW_KIWI_MODEL:-}" ]]; then
  printf '{"text":"위원장은 입법예고를 하여야 한다."}\n' | "$KLAW_KNP_BIN" tokens --kiwi-lib "$KLAW_KIWI_LIB" --kiwi-model "$KLAW_KIWI_MODEL" >/dev/null
  echo "klaw-knp libkiwi smoke: OK"
else
  if [[ "${KLAW_REQUIRE_KIWI:-0}" == "1" ]]; then
    echo "ERROR: KLAW_REQUIRE_KIWI=1 이지만 KLAW_KIWI_LIB 또는 KLAW_KIWI_MODEL 이 없습니다." >&2
    exit 1
  fi
  echo "SKIPPED (kiwi 없음: 1개 — klaw-knp libkiwi 실행 스모크)"
fi

echo "CHECK OK"
