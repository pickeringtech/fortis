"""DEL-44 (DW-09, PROG-SEC-02): the toolchain's build, test and agent contexts run with least privilege, and every
external effect a program has is authorised explicitly.

`python3 -I conformance/tools/privilege_check.py [--json]`

Each context runs under the restrictions its declaration (the delivery plan's privileges table, a maintainers'
planning file; without it the declaration check is skipped) states, and must still do
its job:

- **check, fmt, view, diff, trace and doc --model** (and the agent skill, which uses only these and `test`): a new
  network namespace and a seccomp filter refusing process creation and network sockets (features_check.py's sandbox);
  the repository and the temporary directory are unchanged afterwards (they never write). `diff` and `trace` read the
  two versions of a package, or its spec files, and nothing else (X-1219); `doc --model` prints a package's
  documentation model and writes nothing (X-1411).
- **test** (a program's tests and runs on the VM): the same sandbox; a program's file writes land only in its
  development root (`FORTIS_DEV_ROOT`), and a program that escapes the root, reaches the network, starts a program
  or uses raw SQL gets a failure, not the effect.
- **build**: no network (a new network namespace), a scrubbed environment, and a `PATH` holding only cargo (offline,
  for the runtime's own path crates), rustc, the C linker driver and the linker rustc selects (ld.lld); the build succeeds, and without rustc on that
  `PATH` it fails with `E-INT-003` rather than finding another way.
- **agent**: the fortis-code skill names only `fortis view`, `fortis check`, `fortis fmt`, `fortis test`,
  `fortis diff`, `fortis trace`, `fortis metrics` and `fortis doc --model`, and is installed as project-scope links (no
  user-level configuration is changed). `fortis metrics` runs in the sandbox of check and view and writes nothing: the
  skill names its `--definitions`, its kinds on standard output and its `--check`, never `--out` (X-1412). `fortis
  review` and `fortis mcp` start a child process (`fortisc diff`; `fortisc view`, D-1727), which this context refuses,
  so the skill does not name them (X-1219); nor does it name `fortis doc` without `--model`, which starts `fortisc doc`
  as a child and writes the pages (X-1411).
- **agents** (X-1416): `fortis agents`, alone and with `--check`, runs in the sandbox of check and view, does its job
  (the part on standard output; `--check` exits 0 on a current part and 1 on a stale one) and writes nothing. The skill
  names it bare, with a directory, with `--section` or with `--check`, never `--write`: the part it writes is in the file
  that instructs the agent, so a person runs that (PROG-SEC-02).
- **generator**: `fortis agents --write` (X-1416), in the same sandbox, writes the package's `AGENTS.md` and nothing
  else, and keeps every byte outside the part's markers; the declaration lists it.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
from features_check import libc, sandbox  # noqa: E402

FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")


def no_network():
    """preexec_fn: a new user and network namespace, and nothing else (the build context may start rustc and cc)."""
    if libc.unshare(0x10000000 | 0x40000000) != 0:      # CLONE_NEWUSER | CLONE_NEWNET
        os._exit(97)


def snapshot():
    snap = {}
    for root, dirs, files in os.walk(ROOT):
        dirs[:] = [d for d in dirs if d not in (".git", "build", "target")]
        for f in files:
            p = os.path.join(root, f)
            try:
                st = os.stat(p)
            except OSError:
                continue
            snap[p] = (st.st_size, st.st_mtime_ns)
    return snap, sorted(os.listdir(tempfile.gettempdir()))


def main(argv):
    rows, problems = [], 0

    def expect(name, ok, detail=""):
        nonlocal problems
        rows.append({"check": name, "ok": bool(ok), "detail": str(detail)[:500]})
        problems += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {str(detail)[:300]}"))

    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import planning
    decl_path = planning.optional(planning.PRIVILEGES, "privilege", "checking the declarations (every context declared; no generator context)")
    if decl_path:
        decl = json.load(open(decl_path, encoding="utf-8"))
        expect("every context has a privilege declaration", {c["context"] for c in decl["contexts"]} >= {"check", "fmt", "view", "test", "build", "agent", "generator"})
    # agents (X-1416): a copy of the web starter whose part is stale, made before the snapshot, for --check to find
    stale = tempfile.mkdtemp(prefix="fortis-agents-stale-")
    shutil.copytree(os.path.join(ROOT, "reference", "templates", "web"), os.path.join(stale, "web"))
    stale = os.path.join(stale, "web")
    with open(os.path.join(stale, "AGENTS.md"), "r+", encoding="utf-8", newline="") as f:
        text = f.read()
        f.seek(0)
        f.write(text.replace("- **Routes:** 2,", "- **Routes:** 3,"))
        f.truncate()
    # check, fmt, view: sandboxed, and they never write
    before = snapshot()
    r = subprocess.run([FORTISC, "check", "--format", "json", "examples/apps/orders"], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
    clean = r.returncode == 0 and not r.stdout.strip()
    r = subprocess.run([FORTISC, "check", "--format", "json", "examples/10_rejected.ft"], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
    expect("`fortisc check` does its job with no network and no subprocess (a clean package, and a rejected example's records)", clean and r.returncode != 0 and any(json.loads(l).get("code", "").startswith("E-") for l in r.stdout.splitlines() if l.startswith("{")), r.stdout[-200:])
    showcase = "examples/showcase/v0.9.0-checkout"
    for args in (["fmt", "examples/04_collections.ft"], ["view", "--decls", "examples/apps/orders/src"],
                 ["diff", "--format", "json", f"{showcase}/before", f"{showcase}/checkout"],
                 ["trace", "--format", "json", f"{showcase}/checkout/"], ["doc", "--model", f"{showcase}/checkout"]):
        r = subprocess.run([FORTISC] + args, capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
        expect(f"`fortisc {args[0]}` does its job with no network and no subprocess", r.returncode == 0 and r.stdout, (r.returncode, r.stderr[-200:]))
    # the reference toolchain's `fortis metrics`, which the skill names (X-1412): the definition, a kind on standard
    # output and the query check of the shop's golden files, each read-only
    for args in (["--definitions", "reference/templates/web", "--format", "json"], ["reference/templates/web", "--grafana"],
                 ["examples/showcase/v0.5.0-shop", "--check", "tests/cases/telemetry/kit/shop", "--format", "json"]):
        r = subprocess.run([sys.executable, "-I", os.path.join(ROOT, "bin", "fortis"), "metrics"] + args, capture_output=True, text=True, cwd=ROOT,
                           preexec_fn=sandbox, timeout=600, encoding="utf-8")
        done = r.returncode == 0 and (bool(r.stdout) if "--check" not in args else not r.stdout.strip())
        expect(f"`fortis metrics {args[1] if args[0] != '--definitions' else args[0]}` does its job with no network and no subprocess", done,
               (r.returncode, r.stdout[-200:], r.stderr[-200:]))
    # the briefing (X-1416): printed, one section, and checked, current and stale
    web = os.path.join("reference", "templates", "web")
    runs = {}
    for args in (["agents", web], ["agents", web, "--section", "routes"], ["agents", "--check", web], ["agents", "--check", stale]):
        r = subprocess.run([FORTISC] + args, capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
        runs[" ".join(a for a in args if a != web)] = r
    done = (runs["agents"].returncode == 0 and runs["agents"].stdout.startswith("<!-- BEGIN fortis agents v1")
            and runs["agents --section routes"].returncode == 0 and runs["agents --section routes"].stdout.startswith("### Routes")
            and runs["agents --check"].returncode == 0 and runs[f"agents --check {stale}"].returncode == 1)
    expect("`fortisc agents` prints the part and one section, and `--check` passes a current part and fails a stale one, with no network and no subprocess",
           done, {k: (r.returncode, r.stderr[-200:]) for k, r in runs.items()})
    after = snapshot()
    expect("check, fmt, view, diff, trace, metrics, doc --model and agents wrote nothing (repository and temporary directory unchanged)", before == after)
    # generator: `fortis agents --write` on the stale copy changes its AGENTS.md alone, and only between the markers
    def files(top):
        return {os.path.relpath(os.path.join(d, f), top): open(os.path.join(d, f), "rb").read() for d, _, fs in os.walk(top) for f in fs}
    held = files(stale)
    r = subprocess.run([FORTISC, "agents", "--write", stale], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
    now = files(stale)
    changed = sorted(k for k in set(held) | set(now) if held.get(k) != now.get(k))

    def outside(data):
        lines = data.decode("utf-8").split("\n")
        begin = next(i for i, l in enumerate(lines) if l.strip().startswith("<!-- BEGIN fortis agents"))
        end = next(i for i, l in enumerate(lines) if l.strip() == "<!-- END fortis agents -->")
        return lines[:begin] + lines[end + 1:]
    kept = changed == ["AGENTS.md"] and outside(held["AGENTS.md"]) == outside(now["AGENTS.md"])
    again = subprocess.run([FORTISC, "agents", "--check", stale], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
    expect("`fortisc agents --write` writes the package's AGENTS.md and nothing else, keeping every byte outside the markers, with no network and no subprocess",
           r.returncode == 0 and kept and again.returncode == 0, (r.returncode, changed, r.stderr[-200:]))
    shutil.rmtree(os.path.dirname(stale), ignore_errors=True)
    # test: sandboxed; writes only in the development root; process and network effects refused
    root = tempfile.mkdtemp(prefix="fortis-priv-")
    try:
        before = snapshot()[0]
        r = subprocess.run([FORTISC, "vm", "conformance/programs/exec_host_filesystem.ft"], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox,
                           env={**os.environ, "FORTIS_DEV_ROOT": root}, timeout=600, encoding="utf-8")
        wrote = sorted(os.listdir(root))
        expect("a program run on the VM writes only into its development root", r.returncode == 0 and "observed: " in r.stdout and wrote and snapshot()[0] == before, (wrote, r.stdout[-200:]))
        r = subprocess.run([FORTISC, "vm", "conformance/programs/exec_host_violations.ft"], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox,
                           env={**os.environ, "FORTIS_DEV_ROOT": root}, timeout=600, encoding="utf-8")
        obs = next((l for l in r.stdout.splitlines() if l.startswith("observed: ")), "")
        want = "observed: fs.outside_root|fs.outside_root|fs.closed|network.unreachable|clock.future|process.denied|sql.unavailable|path.invalid"
        expect("in the test context, an effect outside the program's authorisation reaches it as a failure, not the effect (escaping the root, the network, a process, raw SQL)",
               obs == want and not os.path.exists(os.path.join(os.path.dirname(root), "outside.txt")), obs)
        r = subprocess.run([FORTISC, "test", "--format", "json", "examples/apps/orders"], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, timeout=600, encoding="utf-8")
        expect("`fortisc test` runs a package's tests with no network and no subprocess", r.returncode == 0 and '"test-summary"' in r.stdout, r.stdout[-200:])
    finally:
        shutil.rmtree(root, ignore_errors=True)
    # build: no network, scrubbed environment, PATH of rustc and cc only
    bindir = tempfile.mkdtemp(prefix="fortis-path-")
    out = tempfile.mkdtemp(prefix="fortis-out-")
    try:
        for tool in ("cargo", "rustc", "cc", "ld.lld"):
            os.symlink(shutil.which(tool, path="/usr/bin") or f"/usr/bin/{tool}", os.path.join(bindir, tool))
        env = {"PATH": bindir, "HOME": os.environ.get("HOME", out), "LANG": "C.UTF-8"}
        r = subprocess.run([FORTISC, "build", "--format", "json", "--out", os.path.join(out, "plain"), "conformance/build/plain.ft"], capture_output=True, text=True, cwd=ROOT, env=env, preexec_fn=no_network, timeout=1800, encoding="utf-8")
        expect("`fortisc build` builds with no network, a scrubbed environment and only cargo, rustc, cc and ld.lld on PATH", r.returncode == 0 and os.path.exists(os.path.join(out, "plain")), (r.stdout + r.stderr)[-300:])
        os.remove(os.path.join(bindir, "rustc"))
        shutil.rmtree(os.path.join(ROOT, "build", "native-build", "fb_imports"), ignore_errors=True)
        r = subprocess.run([FORTISC, "build", "--format", "json", "--out", os.path.join(out, "imports"), "conformance/build/imports.ft"], capture_output=True, text=True, cwd=ROOT, env=env, preexec_fn=no_network, timeout=1800, encoding="utf-8")
        codes = sorted({json.loads(l)["code"] for l in r.stdout.splitlines() if l.startswith("{") and '"code"' in l})
        expect("without rustc on that PATH the build fails with E-INT-003 rather than finding another way", r.returncode != 0 and codes == ["E-INT-003"] and not os.path.exists(os.path.join(out, "imports")), (codes, (r.stdout + r.stderr)[-200:]))
    finally:
        shutil.rmtree(bindir, ignore_errors=True)
        shutil.rmtree(out, ignore_errors=True)
    # agent: the skill's commands, and project-scope installation
    skill = open(os.path.join(ROOT, "skills", "fortis-code", "SKILL.md"), encoding="utf-8").read()
    commands = sorted(set(re.findall(r"`fortis (\w+)", skill)))
    # `fortis doc` only with `--model`, which execs fortisc and writes nothing: the pages are a person's command (X-1411)
    pages = re.findall(r"`fortis doc(?! --model)[^`]*`", skill)
    expect("the agent skill uses only fortis view, check, fmt, test, diff, trace, metrics, doc --model and agents",
           set(commands) <= {"view", "check", "fmt", "test", "diff", "trace", "metrics", "doc", "agents"} and not pages, (commands, pages))
    # `fortis agents` bare, with a directory, `--section` or `--check`: the write form is the person's (X-1416)
    writes = [span for span in re.findall(r"`[^`]*`", skill) if "fortis agents" in span and "--write" in span]
    expect("the agent skill names fortis agents only to print, show a section and check, never --write", not writes, writes)
    expect("the agent skill never asks fortis metrics to write files", "--out" not in skill, "--out")
    links = [os.path.join(ROOT, d, "skills", "fortis-code") for d in (".claude", ".agents", ".grok")]
    expect("the skill is installed as project-scope links only", all(os.path.islink(l) and os.path.realpath(l) == os.path.join(ROOT, "skills", "fortis-code") for l in links if os.path.lexists(l)) and any(os.path.lexists(l) for l in links))
    if decl_path:
        gen = next(c for c in decl["contexts"] if c["context"] == "generator")
        expect("generator context: declared, with `fortis agents --write` (X-1416)", gen.get("present") is True and "fortis agents --write" in gen.get("commands", []), gen)
        agent = next(c for c in decl["contexts"] if c["context"] == "agent")
        expect("agent context: declares `fortis agents` (X-1416)", "fortis agents" in agent.get("commands", []), agent.get("commands"))
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rule": "PROG-SEC-02", "checks": rows}, open(os.path.join(ROOT, "build", "privilege.json"), "w", encoding="utf-8", newline=""), indent=1)
    print(f"\n{len(rows)} checks, {sum(r['ok'] for r in rows)} pass")
    print("privilege check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


def private_temporary(run):
    """Run with a temporary directory of this check's own, as TMPDIR for its commands too (D-2555): the check compares
    that directory's listing before and after, and the system's shared one changes whenever another process on the
    machine writes there. fortisc's temporary files follow TMPDIR, so a write there is still seen."""
    private = tempfile.mkdtemp(prefix="fortis-privcheck-")
    saved = os.environ.get("TMPDIR"), tempfile.tempdir
    os.environ["TMPDIR"], tempfile.tempdir = private, private
    try:
        return run()
    finally:
        if saved[0] is None:
            os.environ.pop("TMPDIR", None)
        else:
            os.environ["TMPDIR"] = saved[0]
        tempfile.tempdir = saved[1]
        shutil.rmtree(private, ignore_errors=True)


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(private_temporary(lambda: main(sys.argv[1:])))
