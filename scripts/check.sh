#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "[1/7] bash -n scripts/check.sh"
bash -n scripts/check.sh

echo "[2/7] cargo build --locked --workspace"
cargo build --locked --workspace

echo "[3/7] cargo test --locked --workspace"
cargo test --locked --workspace

echo "[4/7] sentences.txt 100% parse regression (ksem-front run)"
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

echo "[5/7] sentences.txt klaw.spec.v1.sentence_ir conservation regression"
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

echo "[6/7] klaw-knp libkiwi smoke gate"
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

echo "[7/7] supply-chain & manifest pin regression (INV-06, INV-08, INV-10)"
python3 - "$ROOT" <<'PY'
import pathlib, re, shutil, sys, tempfile, tomllib

root = pathlib.Path(sys.argv[1])
HEX40 = re.compile(r"^[0-9a-f]{40}$")
IMAGE_DIGEST_RE = re.compile(r"^[A-Za-z0-9_./:-]+@sha256:(?!0{64}$)[0-9a-f]{64}$")
AUTOMERGE_RE = re.compile(r"auto[-_\s]?merge", re.IGNORECASE)

ALLOWED_CHECKOUT_WITH_KEYS = {
    "persist-credentials",
}
ALLOWED_DEP_ENTRY_KEYS = {
    "directory",
    "target-branch",
    "schedule",
    "open-pull-requests-limit",
    "commit-message",
    "groups",
    "ignore",
}
# klaw-spec#45 allowlist extension (parity with klaw-gov supply-chain-check).
DEPENDABOT_ALLOWED_DAYS = {
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
}
DEPENDABOT_ALLOWED_UPDATE_TYPES = {"minor", "patch"}
DEPENDABOT_ALLOWED_IGNORE_DEPENDENCIES = {"klaw-*", "ksem-*"}
DEPENDABOT_ALLOWED_TIMEZONES = {"Asia/Seoul"}
SCHEDULE_TIME_RE = re.compile(r"^(?:[01][0-9]|2[0-3]):[0-5][0-9]$")
ALLOWED_WS_ROOT_DEP_KEYS = {
    "version",
    "features",
    "default-features",
    "package",
    "git",
    "tag",
    "rev",
    "path",
}
ALLOWED_MEMBER_WS_DEP_KEYS = {
    "workspace",
    "features",
    "optional",
    "default-features",
    "package",
}
ALLOWED_MEMBER_PATH_DEP_KEYS = {
    "path",
    "features",
    "optional",
    "default-features",
    "package",
}

def strip_yaml_comment(line: str) -> str:
    quote = None
    esc = False
    prev_ws = True
    for idx, ch in enumerate(line):
        if quote is not None:
            if esc:
                esc = False
            elif quote == '"' and ch == "\\":
                esc = True
            elif ch == quote:
                quote = None
            prev_ws = False
            continue
        if ch in ('"', "'"):
            quote = ch
            prev_ws = False
            continue
        if ch == "#" and prev_ws:
            return line[:idx]
        prev_ws = ch.isspace()
    return line

YAML_SINGLE_CHAR_ESCAPES = {
    "0": "\0",
    "a": "\a",
    "b": "\b",
    "t": "\t",
    "\t": "\t",
    "n": "\n",
    "v": "\v",
    "f": "\f",
    "r": "\r",
    "e": "\x1b",
    " ": " ",
    '"': '"',
    "/": "/",
    "\\": "\\",
    "N": "\x85",
    "_": "\xa0",
    "L": "\u2028",
    "P": "\u2029",
}

def decode_yaml_scalar(val: str) -> tuple[str, str | None]:
    t = val.strip()
    if not t:
        return "", None
    if t[0] == '"':
        out: list[str] = []
        i = 1
        closed = False
        while i < len(t):
            ch = t[i]
            if ch == '"':
                if i != len(t) - 1:
                    return t, "trailing characters after closing double quote"
                closed = True
                break
            if ch == "\\":
                if i + 1 >= len(t):
                    return t, "dangling backslash in double-quoted scalar"
                esc = t[i + 1]
                if esc in YAML_SINGLE_CHAR_ESCAPES:
                    out.append(YAML_SINGLE_CHAR_ESCAPES[esc])
                    i += 2
                    continue
                if esc in ("x", "u", "U"):
                    width = 2 if esc == "x" else (4 if esc == "u" else 8)
                    hex_part = t[i + 2 : i + 2 + width]
                    if len(hex_part) != width or not all(c in "0123456789abcdefABCDEF" for c in hex_part):
                        return t, f"invalid \\{esc} hex escape `{hex_part}`"
                    cp = int(hex_part, 16)
                    if cp > 0x10FFFF or 0xD800 <= cp <= 0xDFFF:
                        return t, f"invalid Unicode code point U+{cp:04X}"
                    out.append(chr(cp))
                    i += 2 + width
                    continue
                return t, f"unsupported YAML escape `\\{esc}`"
            out.append(ch)
            i += 1
        if not closed:
            return t, "unclosed double-quoted scalar"
        return "".join(out).strip(), None
    if t[0] == "'":
        out_sq: list[str] = []
        i = 1
        closed = False
        while i < len(t):
            if t[i] == "'":
                if i + 1 < len(t) and t[i + 1] == "'":
                    out_sq.append("'")
                    i += 2
                    continue
                if i != len(t) - 1:
                    return t, "trailing characters after closing single quote"
                closed = True
                break
            out_sq.append(t[i])
            i += 1
        if not closed:
            return t, "unclosed single-quoted scalar"
        return "".join(out_sq).strip(), None
    return t, None

def unquote_scalar(val: str) -> str:
    decoded, qerr = decode_yaml_scalar(val)
    if qerr is not None:
        return f"\x00MALFORMED_SCALAR:{val.strip()}"
    return decoded

def has_unquoted_chars(line: str, chars: str) -> bool:
    quote = None
    esc = False
    for ch in line:
        if quote is not None:
            if esc:
                esc = False
            elif quote == '"' and ch == "\\":
                esc = True
            elif ch == quote:
                quote = None
            continue
        if ch in ('"', "'"):
            quote = ch
            continue
        if ch in chars:
            return True
    return False

def has_unquoted_brace(line: str) -> bool:
    return has_unquoted_chars(line, "{}")

def split_yaml_kv(text: str) -> tuple[str, str] | None:
    quote = None
    esc = False
    prev_closed_quote = False
    for idx, ch in enumerate(text):
        if quote is not None:
            if esc:
                esc = False
            elif quote == '"' and ch == "\\":
                esc = True
            elif ch == quote:
                quote = None
                prev_closed_quote = True
                continue
            prev_closed_quote = False
            continue
        if ch in ('"', "'"):
            quote = ch
            prev_closed_quote = False
            continue
        if ch == ":" and (prev_closed_quote or idx + 1 == len(text) or text[idx + 1].isspace()):
            return unquote_scalar(text[:idx]), text[idx + 1:].strip()
        if not ch.isspace():
            prev_closed_quote = False
    return None

def check_workflow_text(name: str, txt: str) -> list[str]:
    errs: list[str] = []
    uses_n = 0
    saw_top_perm = False
    top_contents_read = False
    perm_block = None  # (indent, is_top)
    container_block = None  # (indent, lineno, [saw_image])
    services_block = None  # (indent, lineno, [svc_count])
    active_service = None  # (svc_indent, lineno, svc_name, [saw_image])
    pending_uses = None  # (indent, lineno)
    block_scalar_indent = None
    steps_indent = None
    step_dash_indent = None
    cur_step = None

    def finalize_step() -> None:
        nonlocal cur_step
        if cur_step is None:
            return
        st = cur_step
        cur_step = None
        if not st["is_checkout"]:
            return
        cline = st["checkout_lineno"] or st["lineno"]
        for err_msg in st["errs"]:
            errs.append(err_msg)
        if not st["saw_with"]:
            errs.append(
                f"{name}:{cline}: actions/checkout missing required `with: persist-credentials: false` (INV-08)"
            )
            return
        if not st["with_entries"]:
            errs.append(
                f"{name}:{st['with_lineno']}: actions/checkout `with:` block must not be empty (INV-08)"
            )
            return
        seen_wkeys: set[str] = set()
        for wline, wk, raw_wv, wkind in st["with_entries"]:
            if wkind != "kv":
                errs.append(
                    f"{name}:{wline}: actions/checkout malformed `with:` entry `{raw_wv}` ({wkind}; INV-08)"
                )
                continue
            if wk not in ALLOWED_CHECKOUT_WITH_KEYS:
                errs.append(
                    f"{name}:{wline}: actions/checkout disallowed `with.{wk}` "
                    "(only `persist-credentials: false` is permitted; `ref`/`repository`/`token` overrides are forbidden; INV-08)"
                )
                continue
            if wk in seen_wkeys:
                errs.append(f"{name}:{wline}: actions/checkout duplicate `with.{wk}` (INV-08)")
                continue
            seen_wkeys.add(wk)
            wv, werr = decode_yaml_scalar(raw_wv)
            if (
                werr is not None
                or not raw_wv
                or raw_wv[0] in ("|", ">", "&", "*", "!")
                or "${{" in wv
                or wv.lower() != "false"
            ):
                errs.append(
                    f"{name}:{wline}: actions/checkout `with.persist-credentials` must be literal `false` "
                    f"(got `{raw_wv}`; INV-08)"
                )
        if "persist-credentials" not in seen_wkeys:
            errs.append(
                f"{name}:{st['with_lineno']}: actions/checkout missing required `with.persist-credentials: false` (INV-08)"
            )

    def check_image_digest(lineno: int, raw_img: str, ctx: str) -> None:
        img = unquote_scalar(raw_img)
        if not img or img[0] in ("|", ">", "&", "*", "!") or not IMAGE_DIGEST_RE.match(img):
            errs.append(
                f"{name}:{lineno}: unpinned {ctx} image `{raw_img}` "
                "(must pin `@sha256:<64-lowercase-hex>`; INV-08)"
            )

    def check_uses_target(lineno: int, raw_target: str) -> None:
        nonlocal uses_n
        uses_n += 1
        target, qerr = decode_yaml_scalar(raw_target)
        if qerr is not None or not target or target[0] in ("|", ">", "&", "*", "!"):
            errs.append(f"{name}:{lineno}: invalid or block-scalar uses target `{raw_target}`")
            return
        if target.startswith("docker://"):
            check_image_digest(lineno, target[len("docker://"):], "docker:// action")
            return
        if "@" not in target:
            errs.append(f"{name}:{lineno}: uses without @ref: {target}")
            return
        act, ref = target.rsplit("@", 1)
        act_norm = act.strip().lower()
        if act_norm == "actions/checkout" or act_norm.startswith("actions/checkout/"):
            if cur_step is None:
                errs.append(f"{name}:{lineno}: actions/checkout outside `steps:` sequence is forbidden (INV-08)")
            else:
                cur_step["is_checkout"] = True
                cur_step["checkout_lineno"] = lineno
        if "/" not in act or act.startswith("./") or not HEX40.match(ref) or ref == "0" * 40:
            errs.append(f"{name}:{lineno}: unpinned action ref `{ref}`")

    for lineno, raw in enumerate(txt.splitlines(), 1):
        leading = len(raw) - len(raw.lstrip(" \t"))
        if "\t" in raw[:leading]:
            errs.append(f"{name}:{lineno}: tab indentation forbidden")
            continue
        if block_scalar_indent is not None:
            if not raw.strip() or leading > block_scalar_indent:
                continue
            block_scalar_indent = None
        clean = strip_yaml_comment(raw).rstrip()
        trimmed = clean.strip()
        if not trimmed:
            continue

        if pending_uses is not None:
            u_indent, u_line = pending_uses
            pending_uses = None
            if leading > u_indent and not trimmed.startswith("-") and split_yaml_kv(trimmed) is None:
                check_uses_target(lineno, trimmed)
                continue
            errs.append(f"{name}:{u_line}: dangling `uses:` without pinned target")

        if perm_block is not None and leading <= perm_block[0]:
            perm_block = None
        if container_block is not None and leading <= container_block[0]:
            if not container_block[2][0]:
                errs.append(f"{name}:{container_block[1]}: `container:` block missing pinned `image:`")
            container_block = None
        if active_service is not None and leading <= active_service[0]:
            if not active_service[3][0]:
                errs.append(
                    f"{name}:{active_service[1]}: service `{active_service[2]}` missing pinned `image:`"
                )
            active_service = None
        if services_block is not None and leading <= services_block[0]:
            if services_block[2][0] == 0:
                errs.append(f"{name}:{services_block[1]}: empty `services:` block is forbidden")
            services_block = None

        is_dash_item = trimmed == "-" or trimmed.startswith("- ")
        if cur_step is not None and cur_step["with_indent"] is not None and leading <= cur_step["with_indent"]:
            cur_step["with_indent"] = None
        if steps_indent is not None:
            if leading < steps_indent or (leading == steps_indent and not is_dash_item):
                finalize_step()
                steps_indent = None
                step_dash_indent = None
            elif is_dash_item and (cur_step is None or cur_step["with_indent"] is None):
                if step_dash_indent is None:
                    step_dash_indent = leading
                if leading != step_dash_indent:
                    errs.append(
                        f"{name}:{lineno}: inconsistent step list indentation (expected {step_dash_indent}, got {leading})"
                    )
                finalize_step()
                after_dash = trimmed[1:]
                ws_dash = len(after_dash) - len(after_dash.lstrip(" "))
                init_map_indent = (leading + 1 + ws_dash) if (trimmed != "-" and ws_dash > 0) else None
                cur_step = {
                    "lineno": lineno,
                    "map_indent": init_map_indent,
                    "is_checkout": False,
                    "checkout_lineno": None,
                    "saw_with": False,
                    "with_indent": None,
                    "with_child_indent": None,
                    "with_lineno": None,
                    "with_entries": [],
                    "errs": [],
                }
                if trimmed == "-":
                    continue

        if perm_block is not None:
            pkv = split_yaml_kv(trimmed)
            if pkv is None:
                errs.append(f"{name}:{lineno}: malformed permissions entry `{trimmed}`")
                continue
            pk, pv = pkv[0], unquote_scalar(pkv[1])
            if perm_block[1]:
                if pk == "contents" and pv == "read":
                    top_contents_read = True
                elif not (pk == "contents" and pv == "none"):
                    errs.append(f"{name}:{lineno}: top-level permission `{pk}: {pv}` exceeds contents: read")
            else:
                if not (pk == "contents" and pv in ("read", "none")):
                    errs.append(f"{name}:{lineno}: job-level permission `{pk}: {pv}` exceeds contents: read")
            continue

        key_indent = leading
        cand = trimmed
        if trimmed.startswith("-"):
            after = trimmed[1:]
            ws = len(after) - len(after.lstrip(" "))
            if ws > 0:
                key_indent = leading + 1 + ws
                cand = after.lstrip(" ")

        if cand.startswith(("&", "*")) or (cand.startswith("!") and not cand.startswith("!=")):
            errs.append(f"{name}:{lineno}: YAML anchor/alias/tag `{cand}` forbidden")
            continue

        kv = split_yaml_kv(cand)
        is_perm_flow = kv is not None and kv[0] == "permissions" and kv[1].startswith("{")
        if has_unquoted_brace(cand) and not is_perm_flow:
            errs.append(f"{name}:{lineno}: YAML flow mapping forbidden: `{cand}`")
            continue

        if cur_step is not None and cur_step["map_indent"] is None:
            if leading <= (step_dash_indent if step_dash_indent is not None else 0):
                cur_step["errs"].append(f"{name}:{lineno}: malformed step body indentation")
            else:
                cur_step["map_indent"] = key_indent

        if cur_step is not None and cur_step["with_indent"] is not None and leading > cur_step["with_indent"]:
            if cur_step["with_child_indent"] is None:
                cur_step["with_child_indent"] = leading
            elif leading != cur_step["with_child_indent"]:
                cur_step["with_entries"].append((lineno, "", trimmed, "inconsistent_indent"))
                continue
            if is_dash_item or kv is None:
                cur_step["with_entries"].append((lineno, "", trimmed, "non_kv"))
                continue
            wk, wv = kv
            if wk == "<<":
                errs.append(f"{name}:{lineno}: YAML merge key `<<` forbidden")
                continue
            if wv.startswith(("&", "*")) or (wv.startswith("!") and not wv.startswith("!=")):
                errs.append(f"{name}:{lineno}: YAML anchor/alias/tag `{wv}` forbidden")
                continue
            if wv and wv[0] in ("|", ">") and all(c in "+-0123456789" for c in wv[1:]):
                cur_step["with_entries"].append((lineno, wk, wv, "block_scalar"))
                block_scalar_indent = key_indent
            elif wv == "":
                cur_step["with_entries"].append((lineno, wk, trimmed, "nested_map_or_empty"))
            else:
                cur_step["with_entries"].append((lineno, wk, wv, "kv"))
            continue

        if container_block is not None and leading > container_block[0]:
            if kv is not None and kv[0] == "image":
                container_block[2][0] = True
                check_image_digest(lineno, kv[1], "container")
            continue

        if services_block is not None and leading > services_block[0]:
            if active_service is None:
                if kv is None or not kv[0]:
                    errs.append(f"{name}:{lineno}: malformed services entry `{trimmed}`")
                else:
                    services_block[2][0] += 1
                    if kv[1]:
                        check_image_digest(lineno, kv[1], f"service `{kv[0]}`")
                    else:
                        active_service = (leading, lineno, kv[0], [False])
                continue
            if leading > active_service[0] and kv is not None and kv[0] == "image":
                active_service[3][0] = True
                check_image_digest(lineno, kv[1], f"service `{active_service[2]}`")
            continue

        if kv is not None:
            key, val = kv
            if key == "<<":
                errs.append(f"{name}:{lineno}: YAML merge key `<<` forbidden")
                continue
            if val.startswith(("&", "*")) or (val.startswith("!") and not val.startswith("!=")):
                errs.append(f"{name}:{lineno}: YAML anchor/alias/tag `{val}` forbidden")
                continue
            if key == "permissions":
                is_top = leading == 0
                if is_top:
                    saw_top_perm = True
                if not val:
                    perm_block = (key_indent, is_top)
                elif val.startswith("{") and val.endswith("}"):
                    inner = val[1:-1].strip()
                    if not inner:
                        errs.append(f"{name}:{lineno}: empty permissions flow map")
                    for part in inner.split(","):
                        pkv = split_yaml_kv(part.strip())
                        if pkv is None:
                            errs.append(f"{name}:{lineno}: invalid permissions flow item `{part}`")
                            continue
                        pk, pv = pkv[0], unquote_scalar(pkv[1])
                        if is_top and pk == "contents" and pv == "read":
                            top_contents_read = True
                        elif not (pk == "contents" and pv in ("read", "none")):
                            errs.append(f"{name}:{lineno}: permission `{pk}: {pv}` exceeds contents: read")
                else:
                    errs.append(f"{name}:{lineno}: scalar permissions `{val}` forbidden")
                continue

            if key == "container":
                if val:
                    check_image_digest(lineno, val, "container")
                else:
                    container_block = (key_indent, lineno, [False])
                continue

            if key == "services":
                if val:
                    errs.append(
                        f"{name}:{lineno}: scalar `services: {val}` forbidden "
                        "(use block mapping with digest-pinned `image:`)"
                    )
                else:
                    services_block = (key_indent, lineno, [0])
                continue

            if key == "steps":
                finalize_step()
                if val:
                    errs.append(f"{name}:{lineno}: non-block `steps: {val}` forbidden")
                    steps_indent = None
                    step_dash_indent = None
                else:
                    steps_indent = key_indent
                    step_dash_indent = None
                continue

            if cur_step is not None and key == "with":
                if cur_step["map_indent"] is not None and key_indent != cur_step["map_indent"]:
                    cur_step["errs"].append(
                        f"{name}:{lineno}: misaligned `with:` at indent {key_indent} (expected {cur_step['map_indent']})"
                    )
                if cur_step["saw_with"]:
                    cur_step["errs"].append(f"{name}:{lineno}: duplicate `with:` block on step (INV-08)")
                cur_step["saw_with"] = True
                cur_step["with_lineno"] = lineno
                cur_step["with_child_indent"] = None
                if val:
                    cur_step["with_entries"].append((lineno, "", val, "scalar_with"))
                    if val[0] in ("|", ">") and all(c in "+-0123456789" for c in val[1:]):
                        block_scalar_indent = key_indent
                else:
                    cur_step["with_indent"] = key_indent
                continue

            if val and val[0] in ("|", ">") and all(c in "+-0123456789" for c in val[1:]):
                if key == "uses":
                    errs.append(f"{name}:{lineno}: block-scalar uses forbidden")
                block_scalar_indent = key_indent
                continue

            if key == "uses":
                if not val:
                    pending_uses = (key_indent, lineno)
                else:
                    check_uses_target(lineno, val)

    finalize_step()
    if container_block is not None and not container_block[2][0]:
        errs.append(f"{name}:{container_block[1]}: `container:` block missing pinned `image:`")
    if active_service is not None and not active_service[3][0]:
        errs.append(
            f"{name}:{active_service[1]}: service `{active_service[2]}` missing pinned `image:`"
        )
    if services_block is not None and services_block[2][0] == 0:
        errs.append(f"{name}:{services_block[1]}: empty `services:` block is forbidden")
    if pending_uses is not None:
        errs.append(f"{name}:{pending_uses[1]}: trailing `uses:` without value")
    if not saw_top_perm or not top_contents_read:
        errs.append(f"{name}: missing top-level permissions: contents: read")
    if uses_n == 0:
        errs.append(f"{name}: zero uses steps")
    return errs

def check_dependabot_text(dtxt: str) -> list[str]:
    errs: list[str] = []
    if AUTOMERGE_RE.search(dtxt):
        errs.append("dependabot.yml: auto-merge setting is forbidden")
    entries: list[dict] = []
    version_count = 0
    updates_count = 0
    in_updates = False
    update_dash_indent = None
    entry_indent = None
    in_sched = None
    in_commit_msg = None
    in_groups = None
    cur_group = None
    in_patterns = None
    in_update_types = None
    in_ignore = None
    for lineno, raw in enumerate(dtxt.splitlines(), 1):
        leading = len(raw) - len(raw.lstrip(" \t"))
        if "\t" in raw[:leading]:
            errs.append(f"dependabot.yml:{lineno}: tab indentation forbidden")
            continue
        trimmed = strip_yaml_comment(raw).strip()
        if not trimmed:
            continue
        if has_unquoted_chars(trimmed, "{}[]"):
            errs.append(f"dependabot.yml:{lineno}: flow collection forbidden")
            continue
        if trimmed in ("---", "...") or trimmed[0] in ("&", "*", "!"):
            errs.append(f"dependabot.yml:{lineno}: YAML indicator `{trimmed}` forbidden")
            continue
        if leading == 0:
            in_updates = False
            in_sched = in_commit_msg = in_groups = cur_group = in_patterns = None
            in_update_types = in_ignore = None
            kv = split_yaml_kv(trimmed)
            if kv is None:
                errs.append(f"dependabot.yml:{lineno}: malformed top-level line")
                continue
            k, v = kv[0], unquote_scalar(kv[1])
            if k == "version" and v == "2" and version_count == 0:
                version_count += 1
            elif k == "updates" and v == "" and updates_count == 0:
                updates_count += 1
                in_updates = True
            else:
                errs.append(f"dependabot.yml:{lineno}: unexpected top-level `{trimmed}`")
            continue
        if not in_updates:
            errs.append(f"dependabot.yml:{lineno}: unexpected indented line `{trimmed}` outside updates")
            continue
        if in_patterns is not None and leading <= in_patterns:
            in_patterns = None
        if in_update_types is not None and leading <= in_update_types:
            in_update_types = None
        if in_ignore is not None and leading <= in_ignore:
            in_ignore = None
        if cur_group is not None and leading <= cur_group[1]:
            cur_group = None
        if in_groups is not None and leading <= in_groups:
            in_groups = None
        if in_commit_msg is not None and leading <= in_commit_msg:
            in_commit_msg = None
        if in_sched is not None and leading <= in_sched:
            in_sched = None

        if trimmed.startswith("- "):
            item = trimmed[2:].strip()
            if in_patterns is not None and leading > in_patterns and cur_group is not None and entries:
                if split_yaml_kv(item) is not None:
                    errs.append(f"dependabot.yml:{lineno}: pattern item must be scalar `{trimmed}`")
                    continue
                entries[-1]["groups"].setdefault(cur_group[0], set()).add(unquote_scalar(item))
                continue
            if in_update_types is not None and leading > in_update_types and cur_group is not None and entries:
                if split_yaml_kv(item) is not None:
                    errs.append(f"dependabot.yml:{lineno}: update-types item must be scalar `{trimmed}`")
                    continue
                ut = unquote_scalar(item)
                if ut not in DEPENDABOT_ALLOWED_UPDATE_TYPES:
                    errs.append(
                        f"dependabot.yml:{lineno}: `groups.<name>.update-types` value `{ut}` "
                        "is not allowed (allowlist: minor, patch; major forbidden)"
                    )
                else:
                    entries[-1]["update_types"].setdefault(cur_group[0], set()).add(ut)
                continue
            if in_ignore is not None and leading > in_ignore and entries:
                ikv = split_yaml_kv(item)
                if ikv is None or ikv[0] != "dependency-name":
                    errs.append(
                        f"dependabot.yml:{lineno}: `ignore` item must be `- dependency-name: ...` "
                        f"(allowlist: dependency-name): `{trimmed}`"
                    )
                    continue
                dep_name = unquote_scalar(ikv[1])
                if dep_name not in DEPENDABOT_ALLOWED_IGNORE_DEPENDENCIES:
                    errs.append(
                        f"dependabot.yml:{lineno}: `ignore.dependency-name` value `{dep_name}` "
                        "is not allowed (allowlist: klaw-*, ksem-*)"
                    )
                else:
                    entries[-1]["ignore"].add(dep_name)
                continue
            kv = split_yaml_kv(item)
            if kv is not None and kv[0] == "package-ecosystem":
                if update_dash_indent is None:
                    update_dash_indent = leading
                if leading != update_dash_indent:
                    errs.append(f"dependabot.yml:{lineno}: inconsistent update list indentation")
                    continue
                entry_indent = leading + 2
                entries.append(
                    {
                        "eco": unquote_scalar(kv[1]),
                        "dir": "",
                        "target": "",
                        "interval": "",
                        "limit": None,
                        "prefix": "",
                        "day": "",
                        "time": "",
                        "timezone": "",
                        "groups": {},
                        "update_types": {},
                        "ignore": set(),
                        "seen_keys": {"package-ecosystem"},
                    }
                )
                in_sched = in_commit_msg = in_groups = cur_group = in_patterns = None
                in_update_types = in_ignore = None
                continue
            errs.append(f"dependabot.yml:{lineno}: invalid list item `{trimmed}`")
            continue

        kv = split_yaml_kv(trimmed)
        if not entries or kv is None:
            errs.append(f"dependabot.yml:{lineno}: unexpected entry `{trimmed}`")
            continue
        k, v = kv[0], unquote_scalar(kv[1])
        cur = entries[-1]
        if in_sched is not None and leading > in_sched:
            if k == "interval" and not cur["interval"]:
                cur["interval"] = v
            elif k == "day" and not cur["day"]:
                cur["day"] = v
                if v not in DEPENDABOT_ALLOWED_DAYS:
                    errs.append(
                        f"dependabot.yml:{lineno}: `schedule.day` value `{v}` is not allowed "
                        "(allowlist: monday..sunday lowercase)"
                    )
            elif k == "time" and not cur["time"]:
                cur["time"] = v
                if not SCHEDULE_TIME_RE.fullmatch(v):
                    errs.append(
                        f"dependabot.yml:{lineno}: `schedule.time` value `{v}` must be 24h "
                        "`HH:MM` in 00:00..23:59"
                    )
            elif k == "timezone" and not cur["timezone"]:
                cur["timezone"] = v
                if v not in DEPENDABOT_ALLOWED_TIMEZONES:
                    errs.append(
                        f"dependabot.yml:{lineno}: `schedule.timezone` value `{v}` is not allowed "
                        "(allowlist: Asia/Seoul)"
                    )
            else:
                errs.append(f"dependabot.yml:{lineno}: unsupported or duplicate schedule key `{k}`")
            continue
        if in_commit_msg is not None and leading > in_commit_msg:
            if k == "prefix" and not cur["prefix"]:
                cur["prefix"] = v
            else:
                errs.append(f"dependabot.yml:{lineno}: unsupported or duplicate commit-message key `{k}`")
            continue
        if in_groups is not None and leading > in_groups:
            if cur_group is None and v == "":
                cur_group = (k, leading)
                if k in cur["groups"]:
                    errs.append(f"dependabot.yml:{lineno}: duplicate group `{k}`")
                cur["groups"].setdefault(k, set())
                cur["update_types"].setdefault(k, set())
            elif cur_group is not None and leading > cur_group[1] and k == "patterns" and v == "":
                in_patterns = leading
            elif cur_group is not None and leading > cur_group[1] and k == "update-types" and v == "":
                in_update_types = leading
            else:
                errs.append(f"dependabot.yml:{lineno}: unsupported groups entry `{trimmed}`")
            continue
        if in_ignore is not None and leading > in_ignore:
            errs.append(
                f"dependabot.yml:{lineno}: `ignore` item only allows `- dependency-name: ...` "
                f"(additional keys forbidden): `{trimmed}`"
            )
            continue

        if leading != entry_indent:
            errs.append(f"dependabot.yml:{lineno}: unexpected indentation for `{trimmed}`")
            continue
        if k not in ALLOWED_DEP_ENTRY_KEYS:
            errs.append(f"dependabot.yml:{lineno}: unsupported or disallowed key `{k}`")
            continue
        if k in cur["seen_keys"]:
            errs.append(f"dependabot.yml:{lineno}: duplicate key `{k}`")
            continue
        cur["seen_keys"].add(k)
        if k == "directory" and v:
            cur["dir"] = v
        elif k == "target-branch" and v:
            cur["target"] = v
        elif k == "open-pull-requests-limit" and v.isdigit() and 1 <= int(v) <= 5:
            cur["limit"] = int(v)
        elif k == "schedule" and v == "":
            in_sched = leading
        elif k == "commit-message" and v == "":
            in_commit_msg = leading
        elif k == "groups" and v == "":
            in_groups = leading
        elif k == "ignore" and v == "":
            in_ignore = leading
        else:
            errs.append(f"dependabot.yml:{lineno}: invalid value for `{k}`: `{v}`")

    if version_count != 1:
        errs.append("dependabot.yml: missing version: 2")
    if len(entries) != 2:
        errs.append(f"dependabot.yml: expected exactly 2 update entries, found {len(entries)}")
    by_eco: dict[str, list[dict]] = {}
    for ent in entries:
        by_eco.setdefault(ent["eco"], []).append(ent)
    for req_eco, req_prefix in (("cargo", "chore(deps)"), ("github-actions", "ci(deps)")):
        matched = by_eco.get(req_eco, [])
        if len(matched) != 1:
            errs.append(f"dependabot.yml: expected exactly 1 `{req_eco}` entry, found {len(matched)}")
            continue
        ent = matched[0]
        if ent["dir"] != "/" or ent["target"] != "develop" or ent["interval"] != "weekly":
            errs.append(f"dependabot.yml: `{req_eco}` must use directory=/ target-branch=develop interval=weekly")
        if ent["limit"] is None:
            errs.append(f"dependabot.yml: `{req_eco}` must set open-pull-requests-limit in 1..5")
        if ent["prefix"] != req_prefix:
            errs.append(f"dependabot.yml: `{req_eco}` must set commit-message.prefix={req_prefix}")
        if req_eco == "cargo":
            pats = ent["groups"].get("rustcrypto-digest", set())
            if "rustcrypto-digest" not in ent["groups"] or not ({"sha2", "md-5"} <= pats):
                errs.append("dependabot.yml: cargo missing rustcrypto-digest group (sha2, md-5)")
        for gname, gpats in ent["groups"].items():
            if not gpats:
                errs.append(f"dependabot.yml: group `{gname}` has no patterns")
            for ut in ent["update_types"].get(gname, set()):
                if ut not in DEPENDABOT_ALLOWED_UPDATE_TYPES:
                    errs.append(
                        f"dependabot.yml: group `{gname}` update-types `{ut}` not allowed "
                        "(allowlist: minor, patch)"
                    )
    return errs

def check_repo(base: pathlib.Path) -> list[str]:
    errs: list[str] = []
    wf_dir = base / ".github" / "workflows"
    wfs = sorted(list(wf_dir.glob("*.yml")) + list(wf_dir.glob("*.yaml"))) if wf_dir.is_dir() else []
    if not wfs:
        errs.append("missing .github/workflows/*.yml")
    for wf in wfs:
        errs.extend(check_workflow_text(wf.name, wf.read_text(encoding="utf-8")))

    dep_yml = base / ".github" / "dependabot.yml"
    if not dep_yml.is_file():
        errs.append("missing .github/dependabot.yml")
    else:
        errs.extend(check_dependabot_text(dep_yml.read_text(encoding="utf-8")))

    if not (base / "Cargo.lock").is_file():
        errs.append("missing root Cargo.lock")

    crates_dir = base / "crates"
    members = sorted(p for p in crates_dir.iterdir() if p.is_dir()) if crates_dir.is_dir() else []
    if not members:
        errs.append("no crates/* members found")

    # Forbid in-repo Cargo config files that could redirect registries via [source] / replace-with
    cargo_cfg_dirs = [base, crates_dir, *members]
    for cdir in cargo_cfg_dirs:
        for cfg_name in ("config.toml", "config"):
            cfg_path = cdir / ".cargo" / cfg_name
            if cfg_path.exists():
                errs.append(
                    f"disallowed Cargo config `{cfg_path.relative_to(base)}` "
                    "(Cargo source replacement / replace-with bypass is forbidden; INV-08)"
                )

    tc_path = base / "rust-toolchain.toml"
    tc_ver = (1, 100, 1)
    if not tc_path.is_file():
        errs.append("missing rust-toolchain.toml")
    else:
        tc_toml = tomllib.loads(tc_path.read_text(encoding="utf-8"))
        ch = tc_toml.get("toolchain", {}).get("channel", "")
        parts = ch.split(".")
        if len(parts) != 3 or not all(p.isdigit() for p in parts):
            errs.append(f"rust-toolchain.toml: channel `{ch}` must be exact MAJOR.MINOR.PATCH")
        else:
            tc_ver = tuple(int(p) for p in parts)

    root_toml = tomllib.loads((base / "Cargo.toml").read_text(encoding="utf-8"))
    if "replace" in root_toml:
        errs.append("root Cargo.toml: [replace] is forbidden")
    if "patch" in root_toml:
        errs.append("root Cargo.toml: [patch] source override is forbidden (INV-08)")
    for root_dep_sec in ("dependencies", "dev-dependencies", "build-dependencies", "target"):
        if root_dep_sec in root_toml:
            errs.append(f"root Cargo.toml: virtual workspace root must not declare [{root_dep_sec}]")
    ws = root_toml.get("workspace", {})
    if "patch" in ws or "replace" in ws:
        errs.append("root Cargo.toml: [workspace.patch]/[workspace.replace] is forbidden (INV-08)")
    if ws.get("resolver") != "2":
        errs.append("root Cargo.toml: workspace.resolver != 2")
    ws_deps = ws.get("dependencies", {})
    if not ws_deps:
        errs.append("root Cargo.toml: missing [workspace.dependencies]")

    member_resolved_dirs = {m.resolve() for m in members}
    for wname, wspec in ws_deps.items():
        if isinstance(wspec, str):
            if not wspec.strip():
                errs.append(f"root Cargo.toml: [workspace.dependencies.{wname}] empty version")
        elif isinstance(wspec, dict):
            if "branch" in wspec:
                errs.append(
                    f"root Cargo.toml: [workspace.dependencies.{wname}] mutable git `branch` is forbidden "
                    "(pin `tag` or 40-char `rev`; INV-08)"
                )
            if "registry" in wspec or "registry-index" in wspec:
                errs.append(
                    f"root Cargo.toml: [workspace.dependencies.{wname}] custom `registry` is forbidden (INV-08)"
                )
            extra_wkeys = set(wspec) - ALLOWED_WS_ROOT_DEP_KEYS - {"branch", "registry", "registry-index"}
            if extra_wkeys:
                errs.append(
                    f"root Cargo.toml: [workspace.dependencies.{wname}] unsupported keys {sorted(extra_wkeys)}"
                )
            if "git" in wspec:
                if "rev" in wspec:
                    rev = wspec["rev"]
                    if not isinstance(rev, str) or not HEX40.match(rev) or rev == "0" * 40:
                        errs.append(
                            f"root Cargo.toml: [workspace.dependencies.{wname}] git `rev` `{rev}` "
                            "must be a non-zero 40-char lowercase commit SHA"
                        )
                if "tag" in wspec:
                    tag = wspec["tag"]
                    if not isinstance(tag, str) or not tag.strip():
                        errs.append(
                            f"root Cargo.toml: [workspace.dependencies.{wname}] git `tag` must be non-empty"
                        )
                if "tag" not in wspec and "rev" not in wspec:
                    errs.append(
                        f"root Cargo.toml: [workspace.dependencies.{wname}] git dependency must pin "
                        "`tag` or 40-char `rev` (INV-08)"
                    )
            elif "path" in wspec:
                p_resolved = (base / str(wspec["path"])).resolve()
                if p_resolved not in member_resolved_dirs:
                    errs.append(
                        f"root Cargo.toml: [workspace.dependencies.{wname}] path `{wspec['path']}` "
                        "escapes workspace members"
                    )
            else:
                ver = wspec.get("version")
                if not isinstance(ver, str) or not ver.strip():
                    errs.append(
                        f"root Cargo.toml: [workspace.dependencies.{wname}] missing non-empty `version`"
                    )
        else:
            errs.append(f"root Cargo.toml: invalid [workspace.dependencies.{wname}] spec")

    profiles = root_toml.get("profile", {})
    rel_prof = profiles.get("release", {})
    if rel_prof.get("overflow-checks") is not True or rel_prof.get("debug-assertions") is not True:
        errs.append("root Cargo.toml: [profile.release] must enable overflow-checks and debug-assertions")
    for pname, pcfg in profiles.items():
        if isinstance(pcfg, dict):
            for k in ("overflow-checks", "debug-assertions"):
                if k in pcfg and pcfg[k] is not True:
                    errs.append(f"root Cargo.toml: [profile.{pname}] sets {k} != true")

    member_manifests: dict[pathlib.Path, tuple[str, set[str], dict]] = {}
    for mdir in members:
        mtoml = tomllib.loads((mdir / "Cargo.toml").read_text(encoding="utf-8"))
        mpkg = mtoml.get("package", {})
        mpkg_name = mpkg.get("name", mdir.name)
        declared_feats = set(mtoml.get("features", {}).keys())
        for dsec in ("dependencies", "dev-dependencies", "build-dependencies"):
            for dk, dv in mtoml.get(dsec, {}).items():
                if isinstance(dv, dict) and dv.get("optional") is True:
                    declared_feats.add(dk)
        member_manifests[mdir.resolve()] = (mpkg_name, declared_feats, mtoml)

    dep_features: dict[str, set[tuple[bool, tuple[str, ...]]]] = {}

    def record_dep_table(mdir: pathlib.Path, tbl: dict) -> None:
        mdir_name = mdir.name
        for dname, dval in tbl.items():
            pkg_name = dval.get("package", dname) if isinstance(dval, dict) else dname
            if isinstance(dval, dict) and "path" in dval and "workspace" not in dval:
                extra_pkeys = set(dval) - ALLOWED_MEMBER_PATH_DEP_KEYS
                if extra_pkeys:
                    errs.append(
                        f"{mdir_name}: path dependency `{dname}` has disallowed override keys "
                        f"{sorted(extra_pkeys)}"
                    )
                target_dir = (mdir / str(dval["path"])).resolve()
                if target_dir not in member_manifests:
                    errs.append(
                        f"{mdir_name}: path dependency `{dname}` (`{dval['path']}`) escapes workspace members"
                    )
                    continue
                target_pkg_name, target_feats, _ = member_manifests[target_dir]
                if target_pkg_name != pkg_name:
                    errs.append(
                        f"{mdir_name}: path dependency `{dname}` points to `{target_pkg_name}`, "
                        f"expected `{pkg_name}`"
                    )
                raw_feats = dval.get("features", [])
                if not isinstance(raw_feats, list) or not all(isinstance(f, str) for f in raw_feats):
                    errs.append(f"{mdir_name}: path dependency `{dname}` has invalid `features`")
                    continue
                unknown_feats = sorted(set(raw_feats) - target_feats)
                if unknown_feats:
                    errs.append(
                        f"{mdir_name}: path dependency `{dname}` enables undeclared feature(s) {unknown_feats}"
                    )
                df = bool(dval.get("default-features", True))
                if df is False and "default" not in target_feats:
                    errs.append(
                        f"{mdir_name}: path dependency `{dname}` sets default-features=false "
                        "on crate without `default` feature"
                    )
                dep_features.setdefault(pkg_name, set()).add((df, tuple(sorted(raw_feats))))
                continue

            if isinstance(dval, dict) and dval.get("workspace") is True:
                extra_mkeys = set(dval) - ALLOWED_MEMBER_WS_DEP_KEYS
                if extra_mkeys:
                    errs.append(
                        f"{mdir_name}: `{dname}` mixes `workspace = true` with disallowed override keys "
                        f"{sorted(extra_mkeys)}"
                    )
                if dval.get("default-features") is False:
                    errs.append(f"{mdir_name}: {dname} cannot set default-features=false with workspace=true")
                base_spec = ws_deps.get(dname)
                if base_spec is None:
                    errs.append(f"{mdir_name}: {dname} workspace=true missing in root")
                    continue
                if isinstance(base_spec, dict):
                    pkg_name = dval.get("package", base_spec.get("package", dname))
                    df = True if dval.get("default-features") is True else bool(base_spec.get("default-features", True))
                    feats = set(base_spec.get("features", []))
                else:
                    df = True
                    feats = set()
                feats.update(dval.get("features", []))
                dep_features.setdefault(pkg_name, set()).add((df, tuple(sorted(feats))))
                continue

            errs.append(
                f"{mdir_name}: non-workspace inline dependency `{dname}` is forbidden "
                f"(use `{dname}.workspace = true`; INV-08)"
            )
            if isinstance(dval, dict):
                df = bool(dval.get("default-features", True))
                feats = set(dval.get("features", []))
            else:
                df = True
                feats = set()
            dep_features.setdefault(pkg_name, set()).add((df, tuple(sorted(feats))))

    for mdir in members:
        if (mdir / "Cargo.lock").exists():
            errs.append(f"dead member Cargo.lock: {mdir.name}/Cargo.lock")
        _, _, mtoml = member_manifests[mdir.resolve()]
        if "patch" in mtoml or "replace" in mtoml:
            errs.append(f"{mdir.name}: [patch]/[replace] in member Cargo.toml is forbidden")
        pkg = mtoml.get("package", {})
        if pkg.get("publish") is not False:
            errs.append(f"{mdir.name}: missing publish = false")
        if pkg.get("autobins") is not False:
            errs.append(f"{mdir.name}: missing autobins = false")
        rv = pkg.get("rust-version")
        if not isinstance(rv, str) or not rv:
            errs.append(f"{mdir.name}: missing explicit rust-version")
        else:
            rv_parts = rv.split(".")
            if len(rv_parts) in (2, 3) and all(p.isdigit() for p in rv_parts):
                rv_tuple = (int(rv_parts[0]), int(rv_parts[1]), int(rv_parts[2]) if len(rv_parts) == 3 else 0)
                if rv_tuple > tc_ver:
                    errs.append(f"{mdir.name}: rust-version {rv} exceeds toolchain {tc_ver}")
            else:
                errs.append(f"{mdir.name}: invalid rust-version {rv}")
        has_lib = "lib" in mtoml
        bins = mtoml.get("bin", [])
        if not has_lib and not bins:
            errs.append(f"{mdir.name}: missing explicit [lib]/[[bin]] target")
        if has_lib:
            lp = mtoml["lib"].get("path", "")
            if not lp or not (mdir / lp).is_file():
                errs.append(f"{mdir.name}: [lib] path `{lp}` missing")
        for b in bins:
            bn, bp = b.get("name", ""), b.get("path", "")
            if not bn or not bp or not (mdir / bp).is_file():
                errs.append(f"{mdir.name}: [[bin]] `{bn}` path `{bp}` missing")
        for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
            record_dep_table(mdir, mtoml.get(sec, {}))
        for tcfg in mtoml.get("target", {}).values():
            if isinstance(tcfg, dict):
                for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
                    record_dep_table(mdir, tcfg.get(sec, {}))

    for dname, sigs in dep_features.items():
        if len(sigs) > 1:
            errs.append(f"divergent feature set across workspace members for {dname}: {sorted(sigs)}")
    return errs

# Positive control 1: live workspace root must pass with zero errors
live_errs = check_repo(root)
if live_errs:
    for e in live_errs:
        print(f"SUPPLY-CHAIN FAIL: {e}", file=sys.stderr)
    sys.exit(1)

# Positive & Negative controls (INV-10): each violation class must fail closed while valid pins pass
with tempfile.TemporaryDirectory(prefix="klaw-parser-sc-") as td:
    base = pathlib.Path(td) / "repo"
    shutil.copytree(
        root,
        base,
        ignore=shutil.ignore_patterns(".git", "target", ".klaw-isolated", ".env.worktree"),
    )
    assert check_repo(base) == [], f"clean fixture copy must pass: {check_repo(base)}"

    ci = base / ".github" / "workflows" / "ci.yml"
    orig_ci = ci.read_text(encoding="utf-8")
    dep = base / ".github" / "dependabot.yml"
    orig_dep = dep.read_text(encoding="utf-8")
    kb_toml = base / "crates" / "klaw-kb" / "Cargo.toml"
    orig_kb = kb_toml.read_text(encoding="utf-8")
    rtoml = base / "Cargo.toml"
    orig_rtoml = rtoml.read_text(encoding="utf-8")

    # Positive control 2: Dependabot bumping an action SHA to a new valid 40-char SHA must keep passing
    bumped_ci, nb = re.subn(r"@[0-9a-f]{40}\b", "@" + ("a1b2c3d4" * 5), orig_ci, count=1)
    assert nb == 1 and bumped_ci != orig_ci, "expected at least one 40-char SHA in ci.yml"
    ci.write_text(bumped_ci, encoding="utf-8")
    assert check_repo(base) == [], f"Dependabot SHA bump must still pass: {check_repo(base)}"

    # Positive control 3: digest-pinned job container and services must pass
    digest_a = "1" * 64
    digest_b = "2" * 64
    pinned_container_ci = orig_ci.replace(
        "    runs-on: ubuntu-latest\n",
        f"    runs-on: ubuntu-latest\n"
        f"    container: ghcr.io/example/runner@sha256:{digest_a}\n"
        f"    services:\n"
        f"      db:\n"
        f"        image: ghcr.io/example/postgres@sha256:{digest_b}\n",
        1,
    )
    assert pinned_container_ci != orig_ci
    ci.write_text(pinned_container_ci, encoding="utf-8")
    assert check_repo(base) == [], f"digest-pinned container/services must pass: {check_repo(base)}"
    ci.write_text(orig_ci, encoding="utf-8")

    def sub_single_root_tag(toml_text: str, repl: str) -> str:
        ws_deps = tomllib.loads(toml_text).get("workspace", {}).get("dependencies", {})
        tag_pins = sorted(n for n, s in ws_deps.items() if isinstance(s, dict) and "tag" in s)
        assert len(tag_pins) == 1, f"expected exactly 1 git `tag` pin in root Cargo.toml, got {len(tag_pins)}"
        name = tag_pins[0]
        esc_name = re.escape(name)
        key_token = rf'(?:{esc_name}|"{esc_name}"|\'{esc_name}\')'
        tag_token = r'\btag[ \t]*=[ \t]*(?:"[^"\n]*"|\'[^\'\n]*\')'
        inline_re = re.compile(rf'^([ \t]*{key_token}[ \t]*=[ \t]*\{{[^\n}}]*?){tag_token}', re.MULTILINE)
        updated, n = inline_re.subn(lambda m: m.group(1) + repl, toml_text, count=1)
        if n == 0:
            dotted_re = re.compile(rf'^([ \t]*{key_token}[ \t]*\.[ \t]*){tag_token}', re.MULTILINE)
            updated, n = dotted_re.subn(lambda m: m.group(1) + repl, toml_text, count=1)
        if n == 0:
            table_re = re.compile(
                rf'(^\[[ \t]*workspace[ \t]*\.[ \t]*dependencies[ \t]*\.[ \t]*{key_token}[ \t]*\][ \t]*(?:#[^\n]*)?\n(?:[^\[\n][^\n]*\n)*?[ \t]*){tag_token}',
                re.MULTILINE,
            )
            updated, n = table_re.subn(lambda m: m.group(1) + repl, toml_text, count=1)
        assert n == 1, f"could not rewrite the `tag` pin of `{name}` in root Cargo.toml (matched {n})"
        assert updated != toml_text, "tag pin rewrite was a no-op: replacement equals the matched `tag = ...` token"
        return updated

    # Positive control 4: 40-char git rev pin in root Cargo.toml and bounded Dependabot limit 3 must pass
    rev_rtoml = sub_single_root_tag(orig_rtoml, f'rev = "{"a1b2c3d4" * 5}"')
    rtoml.write_text(rev_rtoml, encoding="utf-8")
    dep.write_text(orig_dep.replace("open-pull-requests-limit: 5", "open-pull-requests-limit: 3"), encoding="utf-8")
    assert check_repo(base) == [], f"40-char git rev and limit 3 must pass: {check_repo(base)}"
    rtoml.write_text(orig_rtoml, encoding="utf-8")
    dep.write_text(orig_dep, encoding="utf-8")

    # Neg 1: mutable workflow action tag (dashed or non-dashed uses:, SHA-agnostic for Dependabot bumps)
    neg1_ci, n1 = re.subn(r"@[0-9a-f]{40}\b", "@v4", orig_ci, count=1)
    assert n1 == 1 and neg1_ci != orig_ci, "expected at least one 40-char SHA in ci.yml"
    ci.write_text(neg1_ci, encoding="utf-8")
    assert any("unpinned action ref" in e for e in check_repo(base)), "mutable tag must fail"

    # Neg 2: YAML flow-mapping step bypass (`- { uses: ... }`, SHA-agnostic for Dependabot bumps)
    neg2_ci, n2 = re.subn(
        r"-\s+uses:\s+([^\s@#]+)@[0-9a-f]{40}[^\n]*",
        r"- { uses: \1@v2 }",
        orig_ci,
        count=1,
    )
    assert n2 == 1 and neg2_ci != orig_ci, "expected at least one `- uses:` step in ci.yml"
    ci.write_text(neg2_ci, encoding="utf-8")
    assert any("flow mapping forbidden" in e for e in check_repo(base)), "flow mapping step must fail"

    # Neg 3: job-level elevated permission (`contents: write`)
    ci.write_text(
        orig_ci.replace("  governance:\n", "  governance:\n    permissions:\n      contents: write\n"),
        encoding="utf-8",
    )
    assert any("exceeds contents: read" in e for e in check_repo(base)), "elevated job permission must fail"

    # Neg 4: unpinned job container (`:latest`) and unpinned service image (validNB-3)
    ci.write_text(
        orig_ci.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    container: ghcr.io/example/image:latest\n",
            1,
        ),
        encoding="utf-8",
    )
    assert any("unpinned container image" in e for e in check_repo(base)), "unpinned container image must fail"
    ci.write_text(
        orig_ci.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    services:\n      postgres:\n        image: postgres:16\n",
            1,
        ),
        encoding="utf-8",
    )
    assert any("unpinned service `postgres` image" in e for e in check_repo(base)), "unpinned service image must fail"
    ci.write_text(orig_ci, encoding="utf-8")

    # Neg 5: dependabot auto_merge, non-develop target-branch, and unknown keys (validNB-2)
    dep.write_text(orig_dep + "\n  # AUTO_MERGE: true\n", encoding="utf-8")
    assert any("auto-merge" in e for e in check_repo(base)), "auto_merge variant must fail"
    dep.write_text(orig_dep.replace('target-branch: "develop"', 'target-branch: "main"', 1), encoding="utf-8")
    assert any("target-branch=develop" in e for e in check_repo(base)), "target-branch main must fail"
    dep.write_text(
        orig_dep.replace('    directory: "/"\n', '    directory: "/"\n    insecure-external-code-execution: allow\n', 1),
        encoding="utf-8",
    )
    assert any("unsupported or disallowed key `insecure-external-code-execution`" in e for e in check_repo(base)), (
        "Dependabot insecure-external-code-execution must fail"
    )
    dep.write_text(
        orig_dep.replace('    directory: "/"\n', '    directory: "/"\n    registries: "*"\n', 1),
        encoding="utf-8",
    )
    assert any("unsupported or disallowed key `registries`" in e for e in check_repo(base)), (
        "Dependabot registries wildcard must fail"
    )
    dep.write_text(orig_dep, encoding="utf-8")

    # Neg 6: dead member Cargo.lock
    dead_lock = base / "crates" / "klaw-knp" / "Cargo.lock"
    dead_lock.write_text("version = 3\n", encoding="utf-8")
    assert any("dead member Cargo.lock" in e for e in check_repo(base)), "dead Cargo.lock must fail"
    dead_lock.unlink()

    # Neg 7: divergent serde_json features, member inline version pin, and path-dep undeclared features (validNB-1)
    kb_toml.write_text(
        orig_kb + '\n[target.\'cfg(unix)\'.dependencies]\nserde_json = "1"\n',
        encoding="utf-8",
    )
    kb_errs = check_repo(base)
    assert any("divergent feature set" in e for e in kb_errs) and any(
        "non-workspace inline dependency" in e for e in kb_errs
    ), "target cfg feature divergence and inline dep must fail"
    kb_toml.write_text(
        orig_kb.replace(
            "serde_json.workspace = true",
            'serde_json = { version = "=1.0.157", features = ["preserve_order"] }',
        ),
        encoding="utf-8",
    )
    assert any("non-workspace inline dependency `serde_json`" in e for e in check_repo(base)), (
        "member inline dependency version pin must fail even when features match"
    )
    kb_toml.write_text(
        orig_kb.replace(
            'ksem-front = { path = "../ksem-front" }',
            'ksem-front = { path = "../ksem-front", features = ["nonexistent"] }',
        ),
        encoding="utf-8",
    )
    assert any("enables undeclared feature(s)" in e for e in check_repo(base)), (
        "path dependency undeclared feature must fail"
    )
    kb_toml.write_text(orig_kb, encoding="utf-8")

    # Neg 8: root [patch], .cargo/config.toml source replacement, mutable git branch, and overflow-checks (validNB-1, validNB-4)
    rtoml.write_text(orig_rtoml.replace("overflow-checks = true", "overflow-checks = false"), encoding="utf-8")
    assert any("overflow-checks" in e for e in check_repo(base)), "overflow-checks=false must fail"
    rtoml.write_text(
        orig_rtoml + '\n[patch.crates-io]\nserde_json = { git = "https://github.com/serde-rs/json.git", tag = "v1.0.157" }\n',
        encoding="utf-8",
    )
    assert any("[patch] source override is forbidden" in e for e in check_repo(base)), "[patch.crates-io] must fail"
    branch_rtoml = sub_single_root_tag(orig_rtoml, 'branch = "main"')
    rtoml.write_text(branch_rtoml, encoding="utf-8")
    assert any("mutable git `branch` is forbidden" in e for e in check_repo(base)), "mutable git branch must fail"
    rtoml.write_text(orig_rtoml, encoding="utf-8")
    dup_tag_rtoml = orig_rtoml.replace(
        "[workspace.dependencies]\n",
        "[workspace.dependencies]\n"
        'klaw-dup = { git = "https://github.com/klaw-lean4/klaw-ingest.git", tag = "v0.1.2" }\n',
        1,
    )
    assert dup_tag_rtoml != orig_rtoml
    try:
        sub_single_root_tag(dup_tag_rtoml, 'branch = "main"')
    except AssertionError as exc:
        assert "got 2" in str(exc), f"unexpected duplicate-tag failure: {exc}"
    else:
        raise AssertionError("duplicate git `tag` pins in root Cargo.toml must fail single-tag assert")
    dup_table_rtoml = (
        orig_rtoml
        + '\n[workspace.dependencies.klaw-dup]\ngit = "https://github.com/klaw-lean4/klaw-ingest.git"\ntag = "v0.1.2"\n'
    )
    try:
        sub_single_root_tag(dup_table_rtoml, 'branch = "main"')
    except AssertionError as exc:
        assert "got 2" in str(exc), f"unexpected duplicate-table failure: {exc}"
    else:
        raise AssertionError("duplicate git `tag` pins in a dependency sub-table must fail single-tag assert")
    sole_tag_value = next(
        s["tag"]
        for s in tomllib.loads(orig_rtoml)["workspace"]["dependencies"].values()
        if isinstance(s, dict) and "tag" in s
    )
    tight_tag = f'tag="{sole_tag_value}"'
    sq_tag = f"tag = '{sole_tag_value}'"
    tight_rtoml, ntight = re.subn(r'\btag[ \t]*=[ \t]*(?:"[^"\n]*"|\'[^\'\n]*\')', tight_tag, orig_rtoml, count=1)
    sq_rtoml, nsq = re.subn(r'\btag[ \t]*=[ \t]*(?:"[^"\n]*"|\'[^\'\n]*\')', sq_tag, orig_rtoml, count=1)
    assert ntight == 1 and nsq == 1 and tight_rtoml != sq_rtoml
    rev_hex = "a1b2c3d4" * 5
    assert sub_single_root_tag(tight_rtoml, f'rev = "{rev_hex}"') == tight_rtoml.replace(tight_tag, f'rev = "{rev_hex}"')
    assert sub_single_root_tag(sq_rtoml, f'rev = "{rev_hex}"') == sq_rtoml.replace(sq_tag, f'rev = "{rev_hex}"')
    rtoml.write_text(sq_rtoml, encoding="utf-8")
    assert check_repo(base) == [], f"single-quoted git tag pin must pass check_repo: {check_repo(base)}"
    rtoml.write_text(orig_rtoml, encoding="utf-8")
    no_tag_rtoml, n0 = re.subn(
        r'\btag[ \t]*=[ \t]*(?:"[^"\n]*"|\'[^\'\n]*\')', f'rev = "{rev_hex}"', orig_rtoml, count=1
    )
    assert n0 == 1 and no_tag_rtoml != orig_rtoml
    try:
        sub_single_root_tag(no_tag_rtoml, 'branch = "main"')
    except AssertionError as exc:
        assert "got 0" in str(exc), f"unexpected zero-tag failure: {exc}"
    else:
        raise AssertionError("zero git `tag` pins in root Cargo.toml must fail single-tag assert")
    try:
        sub_single_root_tag(orig_rtoml, re.search(r'\btag[ \t]*=[ \t]*(?:"[^"\n]*"|\'[^\'\n]*\')', orig_rtoml).group(0))
    except AssertionError as exc:
        assert "no-op" in str(exc), f"unexpected no-op failure: {exc}"
    else:
        raise AssertionError("helper must reject an identical (no-op) tag-pin rewrite")

    # POS: quoted/dotted/table-header key spellings of the single git `tag` pin must rewrite
    # through sub_single_root_tag exactly like the bare inline form (valid TOML spellings).
    pin_name = next(
        n
        for n, s in tomllib.loads(orig_rtoml)["workspace"]["dependencies"].items()
        if isinstance(s, dict) and "tag" in s
    )
    pin_spec = tomllib.loads(orig_rtoml)["workspace"]["dependencies"][pin_name]

    def _toml_scalar(value) -> str:
        if isinstance(value, bool):
            return "true" if value else "false"
        if isinstance(value, str):
            return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'
        if isinstance(value, list):
            return "[" + ", ".join(_toml_scalar(v) for v in value) + "]"
        raise AssertionError(f"unsupported root Cargo.toml dependency value: {type(value).__name__}")

    pin_pairs = [(k, _toml_scalar(v)) for k, v in pin_spec.items()]
    assert any(k == "tag" for k, _ in pin_pairs)
    pin_tag_token = re.search(r'\btag[ \t]*=[ \t]*(?:"[^"\n]*"|\'[^\'\n]*\')', orig_rtoml).group(0)
    esc_pin = re.escape(pin_name)
    pin_key_re = rf'(?:{esc_pin}|"{esc_pin}"|\'{esc_pin}\')'
    # Strip the live pin definition (bare/quoted inline, dotted, or quoted table) so each
    # key-spelling fixture below is built from a spelling-independent base manifest.
    kept_lines = []
    rtoml_lines = orig_rtoml.splitlines(keepends=True)
    idx = 0
    while idx < len(rtoml_lines):
        line = rtoml_lines[idx]
        if re.match(rf"^[ \t]*{pin_key_re}[ \t]*=[ \t]*\{{[^\n]*\}}[ \t]*\n?$", line):
            idx += 1
            continue
        if re.match(rf"^[ \t]*{pin_key_re}[ \t]*\.[ \t]*[A-Za-z0-9_'-]+[ \t]*=", line):
            idx += 1
            continue
        if re.match(rf"^\[[ \t]*workspace[ \t]*\.[ \t]*dependencies[ \t]*\.[ \t]*{pin_key_re}[ \t]*\]", line):
            idx += 1
            while idx < len(rtoml_lines) and not rtoml_lines[idx].lstrip().startswith("["):
                idx += 1
            continue
        kept_lines.append(line)
        idx += 1
    pin_stripped_rtoml = "".join(kept_lines)
    assert "tag" not in tomllib.loads(pin_stripped_rtoml).get("workspace", {}).get("dependencies", {}).get(pin_name, {})
    ws_header = re.search(r"(?m)^\[workspace\.dependencies\][ \t]*\n", pin_stripped_rtoml)
    assert ws_header is not None, "root Cargo.toml must keep a [workspace.dependencies] header"
    inline_body = ", ".join(f"{k} = {v}" for k, v in pin_pairs)
    dotted_body = "\n".join(f"{pin_name}.{k} = {v}" for k, v in pin_pairs) + "\n"
    quoted_dotted_body = "\n".join(f'"{pin_name}".{k} = {v}' for k, v in pin_pairs) + "\n"
    subtable_body = "\n".join(f"{k} = {v}" for k, v in pin_pairs) + "\n"
    key_spelling_rtomls = {
        "quoted inline double": pin_stripped_rtoml[: ws_header.end()]
        + f'"{pin_name}" = {{ {inline_body} }}\n'
        + pin_stripped_rtoml[ws_header.end() :],
        "quoted inline single": pin_stripped_rtoml[: ws_header.end()]
        + f"'{pin_name}' = {{ {inline_body} }}\n"
        + pin_stripped_rtoml[ws_header.end() :],
        "dotted key": pin_stripped_rtoml[: ws_header.end()]
        + dotted_body
        + pin_stripped_rtoml[ws_header.end() :],
        "quoted dotted key": pin_stripped_rtoml[: ws_header.end()]
        + quoted_dotted_body
        + pin_stripped_rtoml[ws_header.end() :],
        "table header bare": pin_stripped_rtoml
        + f"\n[workspace.dependencies.{pin_name}]\n"
        + subtable_body,
        "quoted table header double": pin_stripped_rtoml
        + f'\n[workspace.dependencies."{pin_name}"]\n'
        + subtable_body,
        "quoted table header single": pin_stripped_rtoml
        + f"\n[workspace.dependencies.'{pin_name}']\n"
        + subtable_body,
    }
    for key_label, key_rtoml in key_spelling_rtomls.items():
        assert key_rtoml != pin_stripped_rtoml, f"{key_label} fixture must re-insert the git `tag` pin"
        assert tomllib.loads(key_rtoml)["workspace"]["dependencies"][pin_name].get("tag") == sole_tag_value, (
            f"{key_label} fixture must keep the git `tag` pin parseable"
        )
        rewritten = sub_single_root_tag(key_rtoml, f'rev = "{rev_hex}"')
        assert rewritten == key_rtoml.replace(pin_tag_token, f'rev = "{rev_hex}"', 1), (
            f"{key_label} spelling must rewrite the `tag` pin to the requested replacement"
        )
        assert "tag" not in tomllib.loads(rewritten)["workspace"]["dependencies"][pin_name], (
            f"{key_label} rewrite must remove the `tag` pin"
        )
        rtoml.write_text(rewritten, encoding="utf-8")
        assert check_repo(base) == [], f"{key_label} rewritten rev pin must pass check_repo: {check_repo(base)}"
    rtoml.write_text(orig_rtoml, encoding="utf-8")

    cargo_cfg = base / ".cargo" / "config.toml"
    cargo_cfg.parent.mkdir(parents=True, exist_ok=True)
    cargo_cfg.write_text('[source.crates-io]\nreplace-with = "vendored"\n', encoding="utf-8")
    assert any("disallowed Cargo config" in e for e in check_repo(base)), ".cargo/config.toml replace-with must fail"
    shutil.rmtree(cargo_cfg.parent)

    # Neg 9: actions/checkout `with:` allowlist (persist-credentials: false only; ref/repository/token/true/missing/escape forbidden)
    ci.write_text(
        orig_ci.replace(
            "          persist-credentials: false\n",
            "          persist-credentials: false\n          ref: main\n",
            1,
        ),
        encoding="utf-8",
    )
    assert any("disallowed `with.ref`" in e for e in check_repo(base)), "checkout with.ref must fail"
    ci.write_text(
        orig_ci.replace(
            "          persist-credentials: false\n",
            "          persist-credentials: false\n          repository: example/untrusted\n",
            1,
        ),
        encoding="utf-8",
    )
    assert any("disallowed `with.repository`" in e for e in check_repo(base)), "checkout with.repository must fail"
    ci.write_text(
        orig_ci.replace(
            "          persist-credentials: false\n",
            '          persist-credentials: false\n          token: "${{ secrets.GITHUB_TOKEN }}"\n',
            1,
        ),
        encoding="utf-8",
    )
    assert any("disallowed `with.token`" in e for e in check_repo(base)), "quoted checkout with.token must fail"
    ci.write_text(
        orig_ci.replace(
            "          persist-credentials: false\n",
            "          persist-credentials: false\n          token: ${{ secrets.GITHUB_TOKEN }}\n",
            1,
        ),
        encoding="utf-8",
    )
    assert check_repo(base) != [], "unquoted checkout with.token expression must fail closed"
    ci.write_text(
        orig_ci.replace("          persist-credentials: false\n", "          persist-credentials: true\n", 1),
        encoding="utf-8",
    )
    assert any("`with.persist-credentials` must be literal `false`" in e for e in check_repo(base)), (
        "checkout persist-credentials: true must fail"
    )
    ci.write_text(
        orig_ci.replace("        with:\n          persist-credentials: false\n", "", 1),
        encoding="utf-8",
    )
    assert any("missing required `with: persist-credentials: false`" in e for e in check_repo(base)), (
        "checkout without with: persist-credentials: false must fail"
    )
    # Neg 9b: `with:` placed before `uses: actions/checkout@...` and YAML Unicode-escaped `"r\u0065f"` / `"actions/check\u006fut"`
    reordered_checkout_ci = re.sub(
        r"      - uses: (actions/checkout@[0-9a-f]{40}[^\n]*)\n        with:\n          persist-credentials: false\n",
        lambda _m: (
            "      - with:\n"
            "          persist-credentials: false\n"
            '          "r\\u0065f": develop\n'
            '        uses: "actions/check\\u006fut@3d3c42e5aac5ba805825da76410c181273ba90b1"\n'
        ),
        orig_ci,
        count=1,
    )
    assert reordered_checkout_ci != orig_ci
    ci.write_text(reordered_checkout_ci, encoding="utf-8")
    assert any("disallowed `with.ref`" in e for e in check_repo(base)), (
        "reordered with-before-uses and YAML Unicode-escaped checkout/ref must fail"
    )
    ci.write_text(orig_ci, encoding="utf-8")

    # Positive control 5: klaw-spec#45 extended allowlist (schedule day/time/timezone,
    # groups update-types minor/patch, ignore dependency-name klaw-*/ksem-*) must pass
    extended_dep = (
        "version: 2\n"
        "updates:\n"
        '  - package-ecosystem: "cargo"\n'
        '    directory: "/"\n'
        '    target-branch: "develop"\n'
        "    schedule:\n"
        '      interval: "weekly"\n'
        '      day: "monday"\n'
        '      time: "09:00"\n'
        '      timezone: "Asia/Seoul"\n'
        "    open-pull-requests-limit: 3\n"
        "    commit-message:\n"
        '      prefix: "chore(deps)"\n'
        "    groups:\n"
        "      rustcrypto-digest:\n"
        "        patterns:\n"
        '          - "sha2"\n'
        '          - "md-5"\n'
        "      minor-and-patch:\n"
        "        patterns:\n"
        '          - "*"\n'
        "        update-types:\n"
        '          - "minor"\n'
        '          - "patch"\n'
        "    ignore:\n"
        '      - dependency-name: "klaw-*"\n'
        '  - package-ecosystem: "github-actions"\n'
        '    directory: "/"\n'
        '    target-branch: "develop"\n'
        "    schedule:\n"
        '      interval: "weekly"\n'
        '      day: "monday"\n'
        '      time: "09:00"\n'
        '      timezone: "Asia/Seoul"\n'
        "    open-pull-requests-limit: 3\n"
        "    commit-message:\n"
        '      prefix: "ci(deps)"\n'
        "    groups:\n"
        "      minor-and-patch:\n"
        "        patterns:\n"
        '          - "*"\n'
        "        update-types:\n"
        '          - "minor"\n'
        '          - "patch"\n'
    )
    dep.write_text(extended_dep, encoding="utf-8")
    assert check_repo(base) == [], f"extended allowlist dependabot must pass: {check_repo(base)}"
    dep.write_text(orig_dep, encoding="utf-8")

    # Neg 10: klaw-spec#45 allowlist violations must fail closed
    allowlist_neg = [
        (
            "update-types major",
            extended_dep.replace('- "minor"', '- "major"', 1),
            "update-types",
        ),
        (
            "timezone UTC",
            extended_dep.replace('timezone: "Asia/Seoul"', 'timezone: "UTC"', 1),
            "schedule.timezone",
        ),
        (
            "time not two-digit",
            extended_dep.replace('time: "09:00"', 'time: "9:00"', 1),
            "schedule.time",
        ),
        (
            "day uppercase",
            extended_dep.replace('day: "monday"', 'day: "Monday"', 1),
            "schedule.day",
        ),
        (
            "ignore bad dependency",
            extended_dep.replace('dependency-name: "klaw-*"', 'dependency-name: "other-*"', 1),
            "ignore.dependency-name",
        ),
        (
            "ignore extra key",
            extended_dep.replace(
                '      - dependency-name: "klaw-*"\n',
                '      - dependency-name: "klaw-*"\n        versions: ">=1"\n',
                1,
            ),
            "additional keys forbidden",
        ),
        (
            "ignore scalar",
            extended_dep.replace(
                '    ignore:\n      - dependency-name: "klaw-*"\n',
                '    ignore: "klaw-*"\n',
                1,
            ),
            "invalid value for `ignore`",
        ),
        (
            "unknown schedule key",
            extended_dep.replace(
                '      timezone: "Asia/Seoul"\n',
                '      timezone: "Asia/Seoul"\n      cron: "* * * * *"\n',
                1,
            ),
            "unsupported or duplicate schedule key `cron`",
        ),
        (
            "unknown group key",
            extended_dep.replace(
                "      minor-and-patch:\n",
                "      minor-and-patch:\n        exclude-patterns:\n          - \"foo\"\n",
                1,
            ),
            "unsupported groups entry",
        ),
        (
            "flow update-types",
            extended_dep.replace(
                "        update-types:\n          - \"minor\"\n          - \"patch\"\n",
                "        update-types: [\"minor\", \"patch\"]\n",
                1,
            ),
            "flow collection forbidden",
        ),
        (
            "duplicate group",
            extended_dep.replace(
                "      minor-and-patch:\n        patterns:\n          - \"*\"\n        update-types:\n          - \"minor\"\n          - \"patch\"\n",
                "      minor-and-patch:\n        patterns:\n          - \"*\"\n        update-types:\n          - \"minor\"\n          - \"patch\"\n      minor-and-patch:\n        patterns:\n          - \"sha2\"\n",
                1,
            ),
            "duplicate group",
        ),
    ]
    for label, bad_dep, needle in allowlist_neg:
        assert bad_dep != extended_dep, f"allowlist NEG `{label}` mutation must not be a no-op"
        dep.write_text(bad_dep, encoding="utf-8")
        errs = check_repo(base)
        assert any(needle in e for e in errs), f"allowlist NEG `{label}` expected `{needle}`, got {errs}"
    dep.write_text(orig_dep, encoding="utf-8")

    # Guard: production root Cargo.toml tag-pin rewrites must stay wired through sub_single_root_tag
    check_sh_src = (root / "scripts" / "check.sh").read_text(encoding="utf-8")
    for wiring in (
        r"rev_rtoml = sub_single_root_tag\(orig_rtoml,",
        r"branch_rtoml = sub_single_root_tag\(orig_rtoml,",
    ):
        assert re.search(rf"(?m)^[ \t]+{wiring}", check_sh_src), (
            f"production tag-pin rewrite must call sub_single_root_tag on a code line: missing `{wiring}`"
        )
    assert "re.subn(r'tag = \"" not in check_sh_src, (
        "raw re.subn(count=1) tag-pin rewrite must not return to production check.sh"
    )

print("supply-chain & manifest pin check: OK (5 POS + 35 NEG controls + tag-pin helper guards verified)")
PY

echo "CHECK OK"
