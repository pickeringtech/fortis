"""`fortis doc`'s pages of the ledger, the showcase of checked documentation (P16, X-1411, for review): they build, and they
hold what the package's model holds.

  python3 -I conformance/tools/docpages_check.py [--json]

It runs `bin/fortis doc examples/apps/ledger --out build/docpages/ledger --format json`, which checks the package with the
production checker, reads its documentation model (`fortisc doc --model`) and renders it with docpages.py, then checks:

- the command exits 0 and prints no `E-DOC` record: every reference in the ledger's comments resolves, every failure claim
  holds and every `fortis` block parses (LR 3.7), and one `doc-summary` record that counts a page for each module and one
  for the package;
- every module has its page, and a module in `src/errors.ft` is the package's Errors page;
- every entry of the model has its section on its module's page, with its summary card where the model gives one, and its
  attached examples under it; every entry has its row in `agent.md`;
- every link and asset of every page resolves, its anchor included (site.py's link check);
- `model.jsonl` is the model `fortisc doc --model` prints.

`--json` writes the result to build/docpages.json.
"""
from __future__ import annotations

import html
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import docpages  # noqa: E402
import hostcmd  # noqa: E402

PACKAGE = "examples/apps/ledger"
OUT = os.path.join("build", "docpages", "ledger")
FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))


def run(command):
    return subprocess.run(command, cwd=ROOT, capture_output=True, text=True, encoding="utf-8", timeout=900)


def judge(package=PACKAGE, out_dir=OUT):
    """[(check, ok, detail)] for the pages of PACKAGE, written to OUT_DIR (both from the repository's root)."""
    checks = []
    out = os.path.join(ROOT, out_dir)
    r = run([sys.executable, "-I", os.path.join(ROOT, "bin", "fortis"), "doc", package, "--out", out_dir, "--format", "json"])
    lines = [json.loads(l) for l in r.stdout.splitlines() if l.strip().startswith("{")]
    records = [l for l in lines if "code" in l]
    summary = [l for l in lines if l.get("kind") == "doc-summary"]
    checks.append(("fortis doc exits 0", r.returncode == 0, f"exit {r.returncode}: {r.stderr[-600:]}"))
    checks.append(("no E-DOC record at the baseline level", not records, "; ".join(f"{x['file']}:{x['line']}: {x['code']} {x['message']}" for x in records[:5])))
    if r.returncode != 0 or not os.path.isfile(os.path.join(out, "model.jsonl")):
        return checks
    with open(os.path.join(out, "model.jsonl"), encoding="utf-8") as f:
        model = docpages.read_model(f.read().split("\n"))
    m = run([FORTISC, "doc", "--model", package])
    checks.append(("model.jsonl is what fortisc doc --model prints", m.returncode == 0 and [l for l in m.stdout.split("\n") if l.strip()] == model.lines,
                   f"exit {m.returncode}"))
    checks.append(("one doc-summary record, a page for each module and the package",
                   len(summary) == 1 and summary[0].get("pages") == len(model.modules) + 1 and summary[0].get("warnings") == 0, json.dumps(summary)))
    with open(os.path.join(out, "agent.md"), encoding="utf-8") as f:
        agent = f.read()
    missing, cards, examples, rows = [], [], [], []
    for module in model.modules:
        path = os.path.join(out, module["page"])
        if not os.path.isfile(path):
            missing.append(module["page"])
            continue
        with open(path, encoding="utf-8") as f:
            page = f.read()
        if docpages.is_errors(module) and "<h1>Errors</h1>" not in page:
            missing.append(f"{module['page']} (the Errors page)")
        if f"## `{module['qualified']}`" not in agent:
            rows.append(module["qualified"])
        for e in model.by_module[module["module"]]:
            section = page.split(f'<section class="entry" id="{html.escape(e["anchor"])}">', 1)
            if len(section) != 2:
                missing.append(f"{module['page']}#{e['anchor']}")
                continue
            if e["card"] is not None and '<caption class="sr-only">Summary card</caption>' not in section[1].split("</section>", 1)[0]:
                cards.append(e["declaration"])
            for x in e["examples"]:
                if f"<span>Example: {html.escape(x['title'])}</span>" not in section[1]:
                    examples.append(f"{e['declaration']}: {x['title']}")
            if f"| `{docpages.cell(' '.join(e['aspects'] + [docpages.qualified_head(e)]))}` |" not in agent:
                rows.append(e["declaration"])
    checks.append(("every module has its page, and every entry its section", not missing, ", ".join(missing[:8])))
    checks.append(("every entry with a card shows it", not cards, ", ".join(cards[:8])))
    checks.append(("every attached example is shown under its entry", not examples, ", ".join(examples[:8])))
    checks.append(("agent.md has every module and every entry", not rows, ", ".join(rows[:8])))
    checks.append(("the package's attached examples are its entries' examples", sum(len(e["examples"]) for e in model.entries) > 0,
                   f"{sum(len(e['examples']) for e in model.entries)} examples"))
    problems, n = docpages.check(out)
    checks.append((f"every link of the pages resolves ({n} links)", not problems, "; ".join(f"{p}: {h}: {w}" for p, h, w in problems[:8])))
    return checks


def main(argv):
    if not os.path.isfile(FORTISC):
        print(f"docpages: build the production compiler first ({os.path.relpath(FORTISC, ROOT)})")
        return 3
    checks = judge()
    for name, ok, detail in checks:
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {detail}"))
    ok = all(c[1] for c in checks)
    if "--json" in argv:
        with open(os.path.join(ROOT, "build", "docpages.json"), "w", encoding="utf-8", newline="") as f:
            json.dump({"package": PACKAGE, "out": OUT.replace(os.sep, "/"), "checks": [{"check": n, "ok": o, "detail": "" if o else d} for n, o, d in checks]}, f, indent=1)
    print(f"docpages check: {'OK' if ok else 'FAILED'} ({OUT.replace(os.sep, '/')}/index.html)")
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
