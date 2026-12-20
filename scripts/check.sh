#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "[1/6] bash -n scripts/check.sh"
bash -n scripts/check.sh

echo "[2/6] cargo build --locked --workspace"
cargo build --locked --workspace

echo "[3/6] cargo test --locked --workspace"
cargo test --locked --workspace

echo "[4/6] sentences.txt 100% parse regression (ksem-front run)"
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

echo "[5/6] sentences.txt klaw.spec.v1.sentence_ir conservation regression"
python3 - "$KSEM_FRONT_BIN" "$ROOT/tests/sentences.txt" <<'PY'
import json, os, subprocess, sys, tempfile

bin_path, sent_path = sys.argv[1], sys.argv[2]
with open(sent_path, encoding="utf-8") as f:
    lines = [l.strip() for l in f if l.strip() and not l.strip().startswith("#")]

if not lines:
    print("ERROR: tests/sentences.txt is empty", file=sys.stderr)
    sys.exit(1)

doc = {"corpus": "law", "raw_id": "001706", "mst": "253527", "eff_date": "2026-01-01"}
env = {
    "lifecycle": "live",
    "doc_role": "primary_norm",
    "hierarchy_level": 2,
    "norm_semantic_enabled": True,
    "is_context_skeleton": False,
    "valid_window": {"from": "2026-01-01", "to": None},
}
ast_lines = [
    json.dumps(
        {"schema_id": "klaw.spec.v1.ast", "producer": "check.sh", "expected_rows": len(lines)},
        ensure_ascii=False,
    )
]
for idx, text in enumerate(lines):
    ast_lines.append(
        json.dumps(
            {
                "coord": [doc, f"제{idx + 1}조", 1, None, None],
                "heading": None,
                "text": text,
                "envelope": env,
            },
            ensure_ascii=False,
        )
    )
ast_payload = "\n".join(ast_lines) + "\n"

with tempfile.TemporaryDirectory(prefix="klaw-parser-check-") as tmp:
    ir_out = os.path.join(tmp, "sentence_ir.jsonl")
    subprocess.run(
        [bin_path, "sentence-ir", "--out", ir_out, "--jobs", "2", "--require-all-parsed"],
        input=ast_payload,
        text=True,
        capture_output=True,
        check=True,
    )
    verify = subprocess.run(
        [
            bin_path,
            "verify-ir",
            "--input",
            ir_out,
            "--expected-units",
            str(len(lines)),
            "--require-all-parsed",
        ],
        text=True,
        capture_output=True,
        check=True,
    )
    summary = json.loads(verify.stdout)
    u = summary["units"]
    c = summary["clauses"]
    assert u["input"] == len(lines) and u["input"] == u["ok"] + u["failed"] + u["skipped"]
    assert u["failed"] == 0 and u["skipped"] == 0
    assert c["input"] == c["ok"] + c["failed"] + c["skipped"] and c["failed"] == 0

    # Negative control: truncating one emitted row must exit nonzero (exit != 0)
    with open(ir_out, encoding="utf-8") as f:
        ir_rows = f.read().splitlines()
    bad_payload = "\n".join(ir_rows[:-1]) + "\n"
    neg = subprocess.run([bin_path, "verify-ir"], input=bad_payload, text=True, capture_output=True)
    if neg.returncode == 0:
        print("ERROR: truncated sentence_ir stream unexpectedly exited 0", file=sys.stderr)
        sys.exit(1)

    # Positive control: item unit with [수식] only is skipped as non_normative_formula_or_table
    formula_unit = {
        "coord": [doc, "제1조", 1, "1", None],
        "heading": None,
        "text": "[수식]",
        "envelope": env,
    }
    formula_payload = (
        json.dumps({"schema_id": "klaw.spec.v1.ast", "producer": "check.sh", "expected_rows": 1}, ensure_ascii=False)
        + "\n"
        + json.dumps(formula_unit, ensure_ascii=False)
        + "\n"
    )
    formula = subprocess.run([bin_path, "sentence-ir"], input=formula_payload, text=True, capture_output=True)
    if formula.returncode != 0:
        print("ERROR: item [수식] unit unexpectedly failed", file=sys.stderr)
        sys.exit(1)
    formula_rows = [json.loads(l) for l in formula.stdout.splitlines()[1:]]
    if (
        len(formula_rows) != 1
        or formula_rows[0].get("status") != "skipped_by_envelope"
        or formula_rows[0].get("envelope_reason") != "non_normative_formula_or_table"
    ):
        print(f"ERROR: item [수식] unit not skipped as expected: {formula_rows}", file=sys.stderr)
        sys.exit(1)

    # Positive/negative control: skipped-only stream passes by default but --require-all-parsed rejects it
    skipped_env = dict(env)
    skipped_env["lifecycle"] = "deleted"
    skip_unit = json.loads(ast_lines[1])
    skip_unit["envelope"] = skipped_env
    skip_payload = (
        json.dumps({"schema_id": "klaw.spec.v1.ast", "producer": "check.sh", "expected_rows": 1}, ensure_ascii=False)
        + "\n"
        + json.dumps(skip_unit, ensure_ascii=False)
        + "\n"
    )
    skip_ok = subprocess.run([bin_path, "sentence-ir"], input=skip_payload, text=True, capture_output=True)
    if skip_ok.returncode != 0:
        print("ERROR: skipped-only stream unexpectedly failed without --require-all-parsed", file=sys.stderr)
        sys.exit(1)
    skip_strict = subprocess.run(
        [bin_path, "sentence-ir", "--require-all-parsed"], input=skip_payload, text=True, capture_output=True
    )
    if skip_strict.returncode == 0:
        print("ERROR: skipped-only stream unexpectedly exited 0 under --require-all-parsed", file=sys.stderr)
        sys.exit(1)

print(
    f"sentence_ir.v1 conservation: units {u['ok']}/{u['input']} OK, clauses {c['ok']}/{c['input']} OK "
    f"(truncated negative control exit={neg.returncode}, item-[수식] skip={formula_rows[0].get('envelope_reason')}, "
    f"require-all-parsed skipped exit={skip_strict.returncode})"
)
PY

echo "[6/6] klaw-knp libkiwi smoke gate"
KLAW_KNP_BIN="$TARGET_DIR/debug/klaw-knp"
if [[ -n "${KLAW_KIWI_LIB:-}" && -f "${KLAW_KIWI_LIB:-}" && -n "${KLAW_KIWI_MODEL:-}" && -d "${KLAW_KIWI_MODEL:-}" ]]; then
  KNP_TMP="$(mktemp)"
  trap 'rm -f "$KNP_TMP"' EXIT
  printf '"위원장은 입법예고를 하여야 한다."\n' > "$KNP_TMP"
  "$KLAW_KNP_BIN" tokens --texts "$KNP_TMP" --kiwi-lib "$KLAW_KIWI_LIB" --kiwi-model "$KLAW_KIWI_MODEL" >/dev/null
  rm -f "$KNP_TMP"
  trap - EXIT
  echo "klaw-knp libkiwi smoke: OK"
else
  if [[ "${KLAW_REQUIRE_KIWI:-0}" == "1" ]]; then
    echo "ERROR: KLAW_REQUIRE_KIWI=1 이지만 KLAW_KIWI_LIB 또는 KLAW_KIWI_MODEL 이 없습니다." >&2
    exit 1
  fi
  echo "SKIPPED (kiwi 없음: 1개 — klaw-knp libkiwi 실행 스모크)"
fi

echo "CHECK OK"
