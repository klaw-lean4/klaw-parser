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
AUTOMERGE_RE = re.compile(r"auto[-_\s]?merge", re.IGNORECASE)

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

def unquote_scalar(val: str) -> str:
    t = val.strip()
    if len(t) >= 2 and ((t[0] == '"' and t[-1] == '"') or (t[0] == "'" and t[-1] == "'")):
        return t[1:-1].strip()
    return t

def has_unquoted_brace(line: str) -> bool:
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
        if ch in ("{", "}"):
            return True
    return False

def check_workflow_text(name: str, txt: str) -> list[str]:
    errs: list[str] = []
    uses_n = 0
    saw_top_perm = False
    top_contents_read = False
    perm_block = None  # (indent, is_top)
    pending_uses = None  # (indent, lineno)
    block_scalar_indent = None

    def check_uses_target(lineno: int, raw_target: str) -> None:
        nonlocal uses_n
        uses_n += 1
        target = unquote_scalar(raw_target)
        if not target or target[0] in ("|", ">"):
            errs.append(f"{name}:{lineno}: invalid or block-scalar uses target `{raw_target}`")
            return
        if "@" not in target:
            errs.append(f"{name}:{lineno}: uses without @ref: {target}")
            return
        _, ref = target.rsplit("@", 1)
        if not HEX40.match(ref) or ref == "0" * 40:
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
            if leading > u_indent and not trimmed.startswith("-") and ":" not in trimmed:
                check_uses_target(lineno, trimmed)
                continue
            errs.append(f"{name}:{u_line}: dangling `uses:` without pinned target")

        if perm_block is not None and leading <= perm_block[0]:
            perm_block = None

        if perm_block is not None:
            if ":" not in trimmed:
                errs.append(f"{name}:{lineno}: malformed permissions entry `{trimmed}`")
                continue
            pk, pv = trimmed.split(":", 1)
            pk, pv = unquote_scalar(pk), unquote_scalar(pv)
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

        is_perm_flow = cand.startswith("permissions:") and cand.split(":", 1)[1].strip().startswith("{")
        if has_unquoted_brace(cand) and not is_perm_flow:
            errs.append(f"{name}:{lineno}: YAML flow mapping forbidden: `{cand}`")
            continue

        if ":" in cand:
            k_raw, v_raw = cand.split(":", 1)
            key = unquote_scalar(k_raw)
            val = v_raw.strip()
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
                        if ":" not in part:
                            errs.append(f"{name}:{lineno}: invalid permissions flow item `{part}`")
                            continue
                        pk, pv = part.split(":", 1)
                        pk, pv = unquote_scalar(pk), unquote_scalar(pv)
                        if is_top and pk == "contents" and pv == "read":
                            top_contents_read = True
                        elif not (pk == "contents" and pv in ("read", "none")):
                            errs.append(f"{name}:{lineno}: permission `{pk}: {pv}` exceeds contents: read")
                else:
                    errs.append(f"{name}:{lineno}: scalar permissions `{val}` forbidden")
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
    version_ok = False
    in_updates = False
    in_sched = None
    in_groups = None
    cur_group = None
    in_patterns = None
    for lineno, raw in enumerate(dtxt.splitlines(), 1):
        leading = len(raw) - len(raw.lstrip(" \t"))
        if "\t" in raw[:leading]:
            errs.append(f"dependabot.yml:{lineno}: tab indentation forbidden")
            continue
        trimmed = strip_yaml_comment(raw).strip()
        if not trimmed:
            continue
        if has_unquoted_brace(trimmed):
            errs.append(f"dependabot.yml:{lineno}: flow mapping forbidden")
            continue
        if leading == 0:
            in_updates = False
            if ":" not in trimmed:
                errs.append(f"dependabot.yml:{lineno}: malformed top-level line")
                continue
            k, v = [unquote_scalar(x) for x in trimmed.split(":", 1)]
            if k == "version" and v == "2":
                version_ok = True
            elif k == "updates" and v == "":
                in_updates = True
            else:
                errs.append(f"dependabot.yml:{lineno}: unexpected top-level `{trimmed}`")
            continue
        if not in_updates:
            continue
        if in_patterns is not None and leading <= in_patterns:
            in_patterns = None
        if cur_group is not None and leading <= cur_group[1]:
            cur_group = None
        if in_groups is not None and leading <= in_groups:
            in_groups = None
        if in_sched is not None and leading <= in_sched:
            in_sched = None

        if trimmed.startswith("- "):
            item = trimmed[2:].strip()
            if in_patterns is not None and leading > in_patterns and cur_group is not None and entries:
                entries[-1]["groups"].setdefault(cur_group[0], set()).add(unquote_scalar(item))
                continue
            if ":" in item:
                k, v = [unquote_scalar(x) for x in item.split(":", 1)]
                if k == "package-ecosystem":
                    entries.append({"eco": v, "dir": "", "target": "", "interval": "", "groups": {}})
                    in_sched = in_groups = cur_group = in_patterns = None
                    continue
            errs.append(f"dependabot.yml:{lineno}: invalid list item `{trimmed}`")
            continue

        if not entries or ":" not in trimmed:
            errs.append(f"dependabot.yml:{lineno}: unexpected entry `{trimmed}`")
            continue
        k, v_raw = trimmed.split(":", 1)
        k, v = unquote_scalar(k), unquote_scalar(v_raw)
        cur = entries[-1]
        if in_sched is not None and leading > in_sched:
            if k == "interval":
                cur["interval"] = v
            continue
        if in_groups is not None and leading > in_groups:
            if cur_group is None and v == "":
                cur_group = (k, leading)
                cur["groups"].setdefault(k, set())
            elif cur_group is not None and k == "patterns" and v == "":
                in_patterns = leading
            continue
        if k == "directory":
            cur["dir"] = v
        elif k == "target-branch":
            cur["target"] = v
        elif k == "schedule" and v == "":
            in_sched = leading
        elif k == "groups" and v == "":
            in_groups = leading

    if not version_ok:
        errs.append("dependabot.yml: missing version: 2")
    by_eco: dict[str, list[dict]] = {}
    for ent in entries:
        by_eco.setdefault(ent["eco"], []).append(ent)
    for req_eco in ("cargo", "github-actions"):
        matched = by_eco.get(req_eco, [])
        if len(matched) != 1:
            errs.append(f"dependabot.yml: expected exactly 1 `{req_eco}` entry, found {len(matched)}")
            continue
        ent = matched[0]
        if ent["dir"] != "/" or ent["target"] != "develop" or ent["interval"] != "weekly":
            errs.append(f"dependabot.yml: `{req_eco}` must use directory=/ target-branch=develop interval=weekly")
        if req_eco == "cargo":
            pats = ent["groups"].get("rustcrypto-digest", set())
            if not ({"sha2", "md-5"} <= pats):
                errs.append("dependabot.yml: cargo missing rustcrypto-digest group (sha2, md-5)")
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
    ws = root_toml.get("workspace", {})
    if ws.get("resolver") != "2":
        errs.append("root Cargo.toml: workspace.resolver != 2")
    ws_deps = ws.get("dependencies", {})
    if not ws_deps:
        errs.append("root Cargo.toml: missing [workspace.dependencies]")
    profiles = root_toml.get("profile", {})
    rel_prof = profiles.get("release", {})
    if rel_prof.get("overflow-checks") is not True or rel_prof.get("debug-assertions") is not True:
        errs.append("root Cargo.toml: [profile.release] must enable overflow-checks and debug-assertions")
    for pname, pcfg in profiles.items():
        if isinstance(pcfg, dict):
            for k in ("overflow-checks", "debug-assertions"):
                if k in pcfg and pcfg[k] is not True:
                    errs.append(f"root Cargo.toml: [profile.{pname}] sets {k} != true")

    crates_dir = base / "crates"
    members = sorted(p for p in crates_dir.iterdir() if p.is_dir()) if crates_dir.is_dir() else []
    if not members:
        errs.append("no crates/* members found")
    dep_features: dict[str, set[tuple[bool, tuple[str, ...]]]] = {}

    def record_dep_table(mdir_name: str, tbl: dict) -> None:
        for dname, dval in tbl.items():
            if isinstance(dval, dict) and "path" in dval:
                continue
            pkg_name = dval.get("package", dname) if isinstance(dval, dict) else dname
            if isinstance(dval, dict) and dval.get("workspace") is True:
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
            elif isinstance(dval, dict):
                df = bool(dval.get("default-features", True))
                feats = set(dval.get("features", []))
            else:
                df = True
                feats = set()
            dep_features.setdefault(pkg_name, set()).add((df, tuple(sorted(feats))))

    for mdir in members:
        if (mdir / "Cargo.lock").exists():
            errs.append(f"dead member Cargo.lock: {mdir.name}/Cargo.lock")
        mtoml = tomllib.loads((mdir / "Cargo.toml").read_text(encoding="utf-8"))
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
            record_dep_table(mdir.name, mtoml.get(sec, {}))
        for tcfg in mtoml.get("target", {}).values():
            if isinstance(tcfg, dict):
                for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
                    record_dep_table(mdir.name, tcfg.get(sec, {}))

    for dname, sigs in dep_features.items():
        if len(sigs) > 1:
            errs.append(f"divergent feature set across workspace members for {dname}: {sorted(sigs)}")
    return errs

# Positive control: live workspace root must pass with zero errors
live_errs = check_repo(root)
if live_errs:
    for e in live_errs:
        print(f"SUPPLY-CHAIN FAIL: {e}", file=sys.stderr)
    sys.exit(1)

# Negative controls (INV-10): each violation class must fail closed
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

    # Positive drift control: Dependabot bumping an action SHA to a new valid 40-char SHA must keep passing
    bumped_ci, nb = re.subn(r"@[0-9a-f]{40}\b", "@" + ("a1b2c3d4" * 5), orig_ci, count=1)
    assert nb == 1 and bumped_ci != orig_ci, "expected at least one 40-char SHA in ci.yml"
    ci.write_text(bumped_ci, encoding="utf-8")
    assert check_repo(base) == [], f"Dependabot SHA bump must still pass: {check_repo(base)}"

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
    ci.write_text(orig_ci, encoding="utf-8")

    # Neg 4: dependabot auto_merge / non-develop target-branch
    dep = base / ".github" / "dependabot.yml"
    orig_dep = dep.read_text(encoding="utf-8")
    dep.write_text(orig_dep + "\n  # AUTO_MERGE: true\n", encoding="utf-8")
    assert any("auto-merge" in e for e in check_repo(base)), "auto_merge variant must fail"
    dep.write_text(orig_dep.replace('target-branch: "develop"', 'target-branch: "main"', 1), encoding="utf-8")
    assert any("target-branch=develop" in e for e in check_repo(base)), "target-branch main must fail"
    dep.write_text(orig_dep, encoding="utf-8")

    # Neg 5: dead member Cargo.lock
    dead_lock = base / "crates" / "klaw-knp" / "Cargo.lock"
    dead_lock.write_text("version = 3\n", encoding="utf-8")
    assert any("dead member Cargo.lock" in e for e in check_repo(base)), "dead Cargo.lock must fail"
    dead_lock.unlink()

    # Neg 6: divergent serde_json features (direct or target.<cfg>.dependencies)
    kb_toml = base / "crates" / "klaw-kb" / "Cargo.toml"
    orig_kb = kb_toml.read_text(encoding="utf-8")
    kb_toml.write_text(
        orig_kb + '\n[target.\'cfg(unix)\'.dependencies]\nserde_json = "1"\n',
        encoding="utf-8",
    )
    assert any("divergent feature set" in e for e in check_repo(base)), "target cfg feature divergence must fail"
    kb_toml.write_text(orig_kb, encoding="utf-8")

    # Neg 7: release overflow-checks disabled
    rtoml = base / "Cargo.toml"
    orig_rtoml = rtoml.read_text(encoding="utf-8")
    rtoml.write_text(orig_rtoml.replace("overflow-checks = true", "overflow-checks = false"), encoding="utf-8")
    assert any("overflow-checks" in e for e in check_repo(base)), "overflow-checks=false must fail"
    rtoml.write_text(orig_rtoml, encoding="utf-8")

print("supply-chain & manifest pin check: OK (live POS + 8 NEG controls verified)")
PY

echo "CHECK OK"
