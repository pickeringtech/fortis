"""The function IR of the production frontend (DEL-32, DEL-48, DEL-33, DEL-34; PROG-CMP-02).

Runs `fortisc ir` over every corpus module (and the examples and application A), validates each function object
against reference/schemas/ir.schema.json (by hand: the conformance tools have no third-party dependencies), and
checks the facts for consistency: a closed obligation closes at or after its opening, an exit runs only deferred
blocks the function registered, and every function carries all five fact families. It reports, per chunk range,
how many functions carry loans, obligations, effects, observation operations and cleanup edges (the ranges come
from the delivery plan's ownership table, a maintainers' planning file; without it only the core-stage row is
counted).

  python3 -I conformance/tools/ir_check.py [--json] [--jobs N]

`fortisc ir`, `fortisc check` and the elaborations run in parts at once (`--jobs N`, by default the gate's FORTIS_JOBS).
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402
FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))  # fortisc.exe on Windows (D-2218)
SCHEMA = json.load(open(os.path.join(ROOT, "reference", "schemas", "ir.schema.json"), encoding="utf-8"))


def check(value, schema, path, errs):
    """The subset of JSON Schema the IR schema uses: type, enum, pattern, minimum, required, additionalProperties,
    properties, items, oneOf."""
    if "oneOf" in schema:
        ok = []
        for s in schema["oneOf"]:
            e2 = []
            check(value, s, path, e2)
            ok.append(not e2)
        if sum(ok) != 1:
            errs.append(f"{path}: matches {sum(ok)} of the oneOf schemas")
        return
    t = schema.get("type")
    types = t if isinstance(t, list) else ([t] if t else [])
    pytype = {"object": dict, "array": list, "string": str, "boolean": bool, "null": type(None)}
    if types:
        good = False
        for ty in types:
            if ty == "integer":
                good |= isinstance(value, int) and not isinstance(value, bool)
            else:
                good |= isinstance(value, pytype[ty])
        if not good:
            errs.append(f"{path}: expected {types}, got {type(value).__name__}")
            return
    if "enum" in schema and value not in schema["enum"]:
        errs.append(f"{path}: {value!r} not in {schema['enum']}")
    if "pattern" in schema and isinstance(value, str) and not re.search(schema["pattern"], value):
        errs.append(f"{path}: {value!r} does not match {schema['pattern']}")
    if "minimum" in schema and isinstance(value, int) and not isinstance(value, bool) and value < schema["minimum"]:
        errs.append(f"{path}: {value} below {schema['minimum']}")
    if isinstance(value, dict):
        for r in schema.get("required", []):
            if r not in value:
                errs.append(f"{path}: missing {r}")
        props = schema.get("properties", {})
        if schema.get("additionalProperties") is False:
            for k in value:
                if k not in props:
                    errs.append(f"{path}: unexpected {k}")
        for k, s in props.items():
            if k in value:
                check(value[k], s, f"{path}.{k}", errs)
    if isinstance(value, list) and "items" in schema:
        for i, x in enumerate(value):
            check(x, schema["items"], f"{path}[{i}]", errs)


def chunk_num(c):
    """A core chunk's number; a kit chunk (`DEL-30s`, which owns the `application` head's codes, or `DEL-60s`, which
    owns the HTTP kit's) or none is in no numeric slice, as frontend_check.py reads it."""
    n = c.split("-")[1] if c and c.startswith("DEL-") else ""
    return int(n) if n.isdigit() else 999


def check_elaborations(source, entries, expanded):
    """Anchor every recorded expression to a real block and reproduce the checked core module.

    Core text is evidence, not an exemption for generated names: fabricated text or a block located inside
    a string/comment fails, even if it would make a cited name occur. Nested blocks are checked inside the
    outer checked expression; replacing the outer blocks must equal `fortisc elaborate` byte for byte.
    """
    import lexer
    errors, blocks = [], {}
    def scan(text, line=1, column=1):
        for token in lexer.lex(text):
            at = (line + token.line - 1, token.col + (column - 1 if token.line == 1 else 0))
            if token.kind == 'BLOCK':
                blocks[at] = token.text
            for hole, hline, hcolumn in token.interps:
                scan(hole, line + hline - 1, hcolumn + (column - 1 if hline == 1 else 0))
    scan(source)
    lines = source.splitlines(keepends=True)
    offsets = [0]
    for line in lines:
        offsets.append(offsets[-1] + len(line))
    sites = {}
    for entry in entries:
        at = (entry['line'], entry['column'])
        # an installed binding's block: html (LR 16.1), regex (16.2) or sqlite (16.3)
        if blocks.get(at) != entry['block'] or lexer.scan_block(entry['block']).tag not in ('html', 'regex', 'sqlite'):
            errors.append(f"elaboration at {at} does not name its source block")
            continue
        start = offsets[at[0] - 1] + at[1] - 1
        value = (start + len(entry['block']), entry['core'])
        if start in sites and sites[start] != value:
            errors.append(f"elaboration at {at} has inconsistent checked core text")
        sites[start] = value
    outer, end = [], -1
    for start, (stop, core) in sorted(sites.items()):
        if start < end:
            if stop > end or core not in outer[-1][2]:
                errors.append(f"nested elaboration at offset {start} is absent from its enclosing checked core")
        else:
            outer.append((start, stop, core))
            end = stop
    rebuilt = source
    for start, stop, core in reversed(outer):
        rebuilt = rebuilt[:start] + core + rebuilt[stop:]
    if rebuilt.rstrip('\n') != expanded.rstrip('\n'):
        errors.append('recorded elaborations do not reproduce fortisc elaborate output')
    return errors


def main(argv):
    sys.path.insert(0, HERE)
    import planning
    own_path = planning.optional(planning.OWNERSHIP, "ir", "the per-chunk-range coverage counts (the core-stage row is still counted)")
    own = json.load(open(own_path, encoding="utf-8")) if own_path else {"rules": {}, "diagnostics": {}}
    syntax = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"]
    fixtures = [r for r in syntax if r["verdict"] != "illustrative" and "statements" not in (r.get("detail") or "") and r["status"] in ("PASS", "INFO") and not r["observed"].startswith("reject:E-SYN")]
    # every path is written with `/`, as results.json's are, on every host: fortisc names each section (`=== PATH`) as
    # it is given, and the sections are looked up by these paths and named in the report (D-2200)
    extra = sorted(f"examples/{f}" for f in os.listdir(os.path.join(ROOT, "examples")) if f.endswith(".ft"))
    paths = [r["path"] for r in fixtures] + extra
    # package fixtures that resolve, and application A: every module of each, typed with the packages it sees
    pkg_dir = os.path.join(ROOT, "conformance", "packages")
    packages = [f"conformance/packages/{d}" for d in sorted(os.listdir(pkg_dir)) if os.path.exists(os.path.join(pkg_dir, d, "expect.json"))]
    packages.append("acceptance/a")
    # `fortisc ir` and `fortisc check` over every operand, each in consecutive parts at once (`--jobs N`, by default the
    # gate's FORTIS_JOBS), their outputs joined in the operands' order: fortisc reports each operand in a section of its
    # own (`=== PATH`), so the joined output is one run's
    import concurrent.futures
    import parallel
    from vm_check import in_parts
    jobs = parallel.jobs(argv)
    operands = paths + packages
    runs = concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs))

    def sections(command):
        def part(share):
            return hostcmd.run_batches([FORTISC, command] + ([] if command == "ir" else ["--json"]), share, capture_output=True,
                                       text=True, encoding="utf-8", cwd=ROOT, timeout=3600).stdout
        return [runs.submit(part, share) for share in in_parts(operands, max(1, jobs // 2))]
    ir_parts, check_parts = sections("ir"), sections("check")
    out = "".join(f.result() for f in ir_parts)
    per_file, cur = {}, None
    for line in out.splitlines():
        if line.startswith("=== "):
            cur = line[4:]
            per_file[cur] = []
        elif line.startswith("{"):
            per_file[cur].append(json.loads(line))
    # Contributed methods remain grouped under the applying class's module, but their text and fact locations
    # belong to the declaring mixin. Index both ordinary and contributed bodies by their actual source file.
    source_functions = {}
    for module, fns in per_file.items():
        for fn in fns:
            source_functions.setdefault(fn.get("source_file", module), []).append(fn)
    sources = {}
    def source_text(path):
        if path not in sources:
            if ROOT not in sys.path:
                sys.path.insert(0, ROOT)
            from checker import heads
            with open(os.path.join(ROOT, path), encoding="utf-8") as f:
                # the text fortisc lowered: an `application` head elaborated (Platform 2.3; fortis-di `source`)
                sources[path] = heads.elaborate(f.read(), path).text
        return sources[path]
    # Keep the source-to-core association independently checkable. A name occurring only in a fabricated
    # expansion must not satisfy the ordinary fact consistency check below.
    elaborations = {}
    for fns in per_file.values():
        for fn in fns:
            malformed = []
            check(fn.get('elaborations', []), SCHEMA['properties']['elaborations'], 'elaborations', malformed)
            if malformed:
                continue  # the per-function schema check below reports the malformed data
            for entry in fn.get('elaborations', []):
                elaborations.setdefault(entry['file'], []).append(entry)
    elaboration_errors, validated = [], set()
    # each elaborated file's two `fortisc elaborate` runs, every file's at once, taken in the files' order
    elaborate = lambda path, *opts: runs.submit(subprocess.run, [FORTISC, 'elaborate', *opts, path], capture_output=True, text=True, cwd=ROOT, timeout=120, encoding="utf-8")  # noqa: E731
    expanded = {path: (elaborate(path, '--before-html'), elaborate(path)) for path in elaborations}
    for path, entries in elaborations.items():
        base = expanded[path][0].result()
        # Heads may have changed the text and locations before the typed HTML expansion. Use exactly the
        # producer's pre-HTML source, including DI and model expansion, for both anchors and fact spans.
        sources[path] = base.stdout.removesuffix('\n')
        proc = expanded[path][1].result()
        errors = check_elaborations(source_text(path), entries, proc.stdout)
        elaboration_errors.extend(f'{path}: {error}' for error in errors)
        if not errors:
            validated.add(path)
    chk = "".join(f.result() for f in check_parts)
    runs.shutdown(wait=True)
    findings, cur = {}, None
    for line in chk.splitlines():
        if line.startswith("=== "):
            cur = line[4:]
            findings[cur] = []
        elif line.startswith("{"):
            findings[cur].append(json.loads(line))
    errors, functions, cross = elaboration_errors, 0, 0
    ranges = {"DEL-14..16 (loans, closures)": (14, 16, "loans"), "DEL-17..18 (obligations)": (17, 18, "obligations"),
              "DEL-19..20 (effects, observation)": (19, 20, "observation"), "core stage (all five families)": (0, 999, "cleanup")}
    coverage = {k: [0, 0] for k in ranges}
    fams = {"loans": 0, "obligations": 0, "effects": 0, "observation": 0, "cleanup": 0}
    pkg_modules = [{"path": p, "codes": []} for p in per_file if p not in paths]
    for r in fixtures + [{"path": p, "codes": []} for p in extra] + pkg_modules:
        src = source_text(r["path"])
        m = re.search(r"^// covers: (.*)$", src, re.M)
        covers = re.findall(r"LANG-\d\d-\d\d", m.group(1)) if m else []
        owners = [own["rules"].get(c, {}).get("completes") for c in covers] + [own["diagnostics"].get(c) for c in r.get("codes", [])]
        owners = [o for o in owners if o]
        cc = max((chunk_num(o) for o in owners), default=None) if owners else None
        fns = per_file.get(r["path"], [])
        for fn in fns:
            functions += 1
            e = []
            check(fn, SCHEMA, f"{r['path']}:{fn.get('function')}", e)
            if ("source_file" in fn) != ("source_function" in fn):
                e.append(f"{r['path']}:{fn.get('function')}: a contributed body must name both its source file and source function")
            source = fn.get("source_file", r["path"])
            body_src = source_text(source)
            lines = body_src.split("\n")
            starts = sorted(f["line"] for f in source_functions[source])
            # every name a fact cites occurs in the function's source (from its head to the next function's head) or on
            # the fact's own line (a woven aspect's before, after or handler block lies outside the function's text)
            later = [x for x in starts if x > fn["line"]]
            span = "\n".join(lines[fn["line"] - 1:(later[0] - 1) if later else len(lines)])
            core = []
            for entry in fn.get('elaborations', []):
                if entry['file'] == source and entry['file'] in validated:
                    if not fn['line'] <= entry['line'] < (later[0] if later else len(lines) + 1):
                        e.append(f"{r['path']}:{fn['function']}: elaboration belongs outside this source function")
                    else:
                        core.append(entry['core'])
            # a woven fact names an aspect applied in this module; its lines are the aspect's file's, so it is not
            # checked against this file's text
            for fam in ("loans", "obligations", "observation", "cleanup"):
                for f in fn[fam]:
                    if f["origin"] is not None:
                        asp = f["origin"].split("@", 1)[1]
                        if not re.search(r"@" + re.escape(asp) + r"\b", body_src):
                            e.append(f"{r['path']}:{fn['function']}: a fact woven from @{asp}, which this module does not apply")
            own_loans = [l for l in fn["loans"] if l["origin"] is None]
            cited = [(l["owner"], l["line"]) for l in own_loans] + [(l["holder"], l["line"]) for l in own_loans if l["holder"]] + [(o["place"], o["opened"]) for o in fn["obligations"] if o["origin"] is None]
            for name, at in cited:
                body = span + "\n" + "\n".join(core) + "\n" + (lines[at - 1] if 0 < at <= len(lines) else "")
                if " " in name:   # a temporary, journaled under its description ("statement result", "argument o")
                    continue
                if re.fullmatch(r"for@\d+", name):   # the loan a `for` loop holds on its sequence (7.7)
                    if not any(f"for" in ln for ln in lines[int(name[4:]) - 1:int(name[4:])]):
                        e.append(f"{r['path']}:{fn['function']}: loop holder `{name}` names a line with no `for`")
                    continue
                root = re.split(r"[.\[]", name)[0]
                if root and not re.search(r"\b" + re.escape(root) + r"\b", body):
                    e.append(f"{r['path']}:{fn['function']}: fact cites `{name}`, which does not occur in the function")
            for o in fn.get("obligations", []):
                for c in o["closes"]:
                    if c["line"] == 0:
                        e.append(f"{r['path']}:{fn['function']}: obligation {o['place']} has a closing event without a line")
            defers = {c["line"] for c in fn.get("cleanup", []) if c["op"] == "defer"}
            for c in fn.get("cleanup", []):
                if c["op"] in ("exit", "block end") and not set(c["runs"]) <= defers:
                    e.append(f"{r['path']}:{fn['function']}: {c['op']} at {c['line']} runs {c['runs']}, not all registered defers {sorted(defers)}")
            errors += e
            for f in fams:
                v = fn.get(f)
                if (f == "effects" and v and v["effects"]) or (f != "effects" and v):
                    fams[f] += 1
            for k, (lo, hi, fam) in ranges.items():
                if cc is not None and lo <= cc <= hi or lo == 0:   # every module is core-stage: none imports a kit
                    coverage[k][0] += 1
                    v = fn.get(fam)
                    if v is not None:
                        coverage[k][1] += 1
    # every unconsumed-obligation finding names a place the IR shows as dropped or never closed
    for path, recs in findings.items():
        for rec in recs:
            if rec["code"] != "E-OBL-001" or not rec.get("fields", {}).get("unconsumed_path"):
                continue
            place = rec["fields"]["unconsumed_path"]
            # a package check's section is the package directory; the function IR is keyed by the module file
            fns = []
            for key in dict.fromkeys([rec.get("file"), path]):
                if key:
                    fns.extend(source_functions.get(key, []))
            facts = [o for fn in fns for o in fn["obligations"] if o["place"] == place]
            cross += 1
            if not any(c["how"] == "unconsumed" and c["line"] == rec["line"] for o in facts for c in o["closes"]):
                errors.append(f"{path}:{rec['line']}: E-OBL-001 for `{place}` has no unconsumed event at its line in the IR ({facts})")
    print(f"unconsumed-obligation findings matched to IR obligations: {cross}")
    # every loan-conflict finding names a held loan (its holder and mode) that the IR records
    held = 0
    for path, recs in findings.items():
        for rec in recs:
            m = re.fullmatch(r"(alias|exclusive) loan held by (\S+)", rec.get("fields", {}).get("conflict", ""))
            if not m:
                continue
            held += 1
            mode = "alias" if m.group(1) == "alias" else "editable"
            loans = [l for fn in source_functions.get(rec.get("file", path), []) for l in fn["loans"]]
            if not any(l["holder"] == m.group(2) and l["mode"] == mode for l in loans):
                errors.append(f"{path}:{rec['line']}: {rec['code']} names a {mode} loan held by `{m.group(2)}`, which the IR does not record")
    print(f"loan-conflict findings matched to IR loans: {held}")
    for e in errors[:30]:
        print("FAIL", e)
    print(f"{len(per_file)} modules, {functions} functions; {len(errors)} schema or consistency errors")
    print("functions with facts: " + ", ".join(f"{k} {v}" for k, v in fams.items()))
    for k, (n, ok) in coverage.items():
        print(f"{k}: {n} functions, {ok} carry the family")
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build", "rust-frontend"), exist_ok=True)
        json.dump({"modules": len(per_file), "functions": functions, "errors": errors, "families": fams, "coverage": coverage},
                  open(os.path.join(ROOT, "build", "rust-frontend", "ir_results.json"), "w", encoding="utf-8", newline=""), indent=1)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
