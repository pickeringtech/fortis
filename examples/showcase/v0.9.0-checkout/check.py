"""The v0.9 checkout showcase: both versions check, the package's `main` runs on every backend, and every tool output
the guide shows is the tool's own, byte for byte.

  python3 -I examples/showcase/v0.9.0-checkout/check.py [--backends interpreter,vm,native] [--update]

It checks, from the showcase directory (the guide's commands run there):

1. `checkout/` (the package) and `before/` (its previous version) check clean on both checkers;
2. `main` prints `checkout.stdout` and exits 0 on each backend: `fortis run`, `fortis run --vm`, and the executable
   `fortis build` makes;
3. each command of `transcript.txt` prints exactly the text recorded under it (`--format text`, the terminal's form
   without colour): `fortis diff`, `fortis review --explain`, `fortis trace` on both versions, `fortis view --spec`
   and `fortis view --why`;
4. the git form, `fortis review BASE`, gives the same guarantee records as `fortis review before checkout`, from a
   temporary repository whose one commit holds the previous version;
5. `fortis mcp checkout` answers `explain` for `place` with the row `fortis effects` gives, and `check` with no
   records;
6. docs/guide/scale.md shows each file of `checkout/` once, exactly, and each section of the transcript as a `text`
   block, exactly; docs/agent/records.md shows the first two records `fortis trace checkout/` prints.

The package's tests run on every backend in the gate's showcase step (showcase_check.py), as every showcase
package's do. `--update` rewrites transcript.txt from the tools instead of comparing; read the difference before
committing it. Work files go under build/showcase/checkout/; every child runs under a deadline.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FORTIS = str(ROOT / "bin/fortis")
sys.path.insert(0, str(ROOT / "conformance/tools"))
import hostcmd  # noqa: E402  # how this host starts the toolchain and bounds a child (D-1789, D-1794)
FORTIS_COMMAND = hostcmd.command(FORTIS)
FORTISC = str(ROOT / "compiler/target/release/fortisc")
GUIDE = ROOT / "docs/guide/scale.md"
WORK = ROOT / "build/showcase/checkout"
BACKENDS = ("interpreter", "vm", "native")


def run(command, cwd=HERE, timeout=600, stdin=None):
    """A child under a deadline: (status, stdout, stderr); a deadline passed is status 124."""
    try:
        p = subprocess.run(command, cwd=cwd, input=stdin, capture_output=True, text=True, timeout=timeout, encoding="utf-8")
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired as e:
        return 124, e.stdout or "", f"deadline of {timeout} s passed"


def transcript_sections(text):
    """[(command, output)] from transcript.txt: each section is a `$ fortis ...` line and the lines after it, up to
    the blank line before the next `$`."""
    sections = []
    for chunk in re.split(r"\n(?=\$ )", text.strip("\n") + "\n"):
        first, _, rest = chunk.partition("\n")
        sections.append((first[2:], rest.rstrip("\n") + "\n"))
    return sections


def tool_output(command):
    """What the command prints on a terminal, without colour: its words after `fortis`, with `--format text`."""
    words = command.split()
    status, out, err = run([*FORTIS_COMMAND, *words[1:], "--format", "text"])
    return status, out, err


def guide_blocks(text):
    """A Markdown page's fenced blocks: (language, text)."""
    blocks, lang, lines, fence = [], None, [], None
    for line in text.split("\n"):
        if fence is None:
            m = re.match(r"^(`{3,})(\w*)\s*$", line)
            if m:
                fence, lang, lines = m.group(1), m.group(2), []
        elif line == fence:
            blocks.append((lang, "\n".join(lines) + "\n"))
            fence = None
        else:
            lines.append(line)
    return blocks


def judge(backends, update):
    problems = []

    def expect(ok, what, detail=""):
        print(f"{'PASS' if ok else 'FAIL'} {what}" + ("" if ok else f": {str(detail)[-600:]}"))
        if not ok:
            problems.append(what)

    WORK.mkdir(parents=True, exist_ok=True)
    # 1. both versions check clean on both checkers
    for version in ("checkout", "before"):
        for name, command in (("fortis", [*FORTIS_COMMAND, "check", version, "--format", "json"]),
                              ("fortisc", [FORTISC, "check", "--format", "json", version])):
            status, out, err = run(command)
            expect(status == 0 and not out.strip(), f"{name} check {version}: no records", out + err)
    # 2. main on every backend
    expected = (HERE / "checkout.stdout").read_text(encoding="utf-8")
    for backend in backends:
        if backend == "interpreter":
            status, out, err = run([*FORTIS_COMMAND, "run", "checkout"])
        elif backend == "vm":
            status, out, err = run([*FORTIS_COMMAND, "run", "--vm", "checkout"])
        else:
            executable = WORK / hostcmd.executable("checkout")  # by the host's executable name: Windows runs no name without .exe (D-2218)
            status, out, err = run([*FORTIS_COMMAND, "build", "checkout", "--out", str(executable)], timeout=1500)
            if status == 0:
                status, out, err = run([str(executable)])
        expect(status == 0 and out == expected, f"main on the {backend} prints checkout.stdout and exits 0", f"exit {status}: {out}{err}")
    # 3. the transcript
    recorded = (HERE / "transcript.txt").read_text(encoding="utf-8")
    sections = transcript_sections(recorded)
    fresh = []
    for command, output in sections:
        status, out, err = tool_output(command)
        fresh.append(f"$ {command}\n{out}")
        expect(status == 0 and (update or out == output), f"`{command}` prints what transcript.txt records",
               f"exit {status}: {err}{out}")
    if update:
        (HERE / "transcript.txt").write_text("\n".join(fresh), encoding="utf-8", newline="")
        print("transcript.txt rewritten from the tools")
        sections = transcript_sections((HERE / "transcript.txt").read_text(encoding="utf-8"))
    # 4. the git form: the same records as the two directories
    status, out, err = run([*FORTIS_COMMAND, "review", "before", "checkout", "--format", "json"])
    directories = [json.loads(line) for line in out.splitlines()] if status == 0 else []
    repository = WORK / "git"
    shutil.rmtree(repository, ignore_errors=True)
    shutil.copytree(HERE / "before", repository / "checkout")
    git = ["git", "-c", "user.name=showcase", "-c", "user.email=showcase@localhost", "-c", "commit.gpgsign=false"]
    for command in (["git", "init", "-q", "."], ["git", "add", "-A"], git + ["commit", "-qm", "the previous version"]):
        run(command, cwd=repository, timeout=60)
    shutil.rmtree(repository / "checkout")
    shutil.copytree(HERE / "checkout", repository / "checkout")
    status, out, err = run([*FORTIS_COMMAND, "review", "HEAD", "--format", "json"], cwd=repository / "checkout")
    based = [json.loads(line) for line in out.splitlines()] if status == 0 else []

    expect(directories and comparable(based) == comparable(directories),
           "`fortis review HEAD` in a repository holding the previous version gives the records of `fortis review before checkout`",
           f"exit {status}: {err}")
    shutil.rmtree(repository, ignore_errors=True)
    # 5. an MCP session over the package
    requests = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "showcase", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "check", "arguments": {}}},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "explain", "arguments": {"function": "place"}}},
    ]
    status, out, err = run([*hostcmd.deadline("120"), *FORTIS_COMMAND, "mcp", "checkout"], stdin="".join(json.dumps(r) + "\n" for r in requests), timeout=150)
    replies = {r.get("id"): r for r in (json.loads(line) for line in out.splitlines() if line.strip())}
    check = replies.get(2, {}).get("result", {}).get("structuredContent", {})
    explained = replies.get(3, {}).get("result", {}).get("structuredContent", {})
    _, effects, _ = run([*FORTIS_COMMAND, "effects", "checkout", "--format", "json"])
    rows = [r for r in (json.loads(line) for line in effects.splitlines() if line.strip()) if r.get("name") == "place"]
    expect(status == 0 and check.get("records") == [] and re.fullmatch(r"[0-9a-f]{64}", check.get("snapshot", "")),
           "`fortis mcp checkout`: `check` gives no records, with a snapshot", out[-400:] + err)
    expect(rows and explained.get("rows") == rows and explained.get("snapshot") == check.get("snapshot"),
           "`fortis mcp checkout`: `explain` of `place` gives the effect report's row, at the same snapshot", (explained, rows))
    # 6. the guide shows the package and the transcript exactly, and the records page the trace's first records
    for what, ok in guide_problems(GUIDE.read_text(encoding="utf-8"), sections, HERE / "checkout"):
        expect(ok, what)
    _, trace, _ = run([*FORTIS_COMMAND, "trace", "checkout/", "--format", "json"])
    records_page = (ROOT / "docs/agent/records.md").read_text(encoding="utf-8")
    expect("\n".join(trace.splitlines()[:2]) + "\n" in "".join(text for lang, text in guide_blocks(records_page) if lang == "json"),
           "docs/agent/records.md shows the first two records of `fortis trace checkout/` exactly")
    return problems


def comparable(records):
    """Guarantee records less their places' directories: the git form reads BASE into a temporary directory."""
    return [json.dumps({k: v for k, v in r.items() if k not in ("file", "old", "new")}, sort_keys=True) for r in records]


def guide_problems(page, sections, package):
    """[(what, ok)]: the page shows each file of the package once, exactly (a `fortis` block's `// file:` line, the
    manifest's `# file:` line, the spec's `<!-- file: -->` line), no file the package lacks, and each transcript
    section, its `$ command` line and output, as a `text` block."""
    blocks = guide_blocks(page)
    shown = {}
    for lang, text in blocks:
        first, _, rest = text.partition("\n")
        second, _, body = rest.partition("\n")
        if lang == "fortis" and second.startswith("// file: showcase.checkout/"):
            shown.setdefault(second[len("// file: showcase.checkout/"):], []).append(body)
        elif lang == "yaml" and first == "# file: showcase.checkout/project.yaml":
            shown.setdefault("project.yaml", []).append(rest)
        elif lang == "markdown" and first == "<!-- file: showcase.checkout/specs/checkout.md -->":
            shown.setdefault("specs/checkout.md", []).append(rest)
    files = sorted(p.relative_to(package).as_posix() for p in package.rglob("*") if p.is_file())
    out = []
    for f in files:
        copies = shown.get(f, [])
        out.append((f"the guide shows checkout/{f} once, exactly",
                    len(copies) == 1 and copies[0] == (package / f).read_text(encoding="utf-8")))
    out.append(("the guide shows no file the package lacks", not set(shown) - set(files)))
    texts = [text for lang, text in blocks if lang == "console"]
    for command, output in sections:
        out.append((f"the guide shows `{command}` and its output exactly", f"$ {command}\n{output}" in texts))
    return out


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    parser = argparse.ArgumentParser()
    parser.add_argument("--backends", default=",".join(BACKENDS))
    parser.add_argument("--update", action="store_true", help="rewrite transcript.txt from the tools")
    args = parser.parse_args()
    found = judge([b for b in args.backends.split(",") if b], args.update)
    print(f"checkout showcase: {'PASS' if not found else 'FAIL'} ({len(found)} problems)")
    sys.exit(1 if found else 0)
