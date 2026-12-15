"""DEL-43 criterion 5 (frontend part): the PLAT-01 rules, type checking independent of the build configuration, the
three notions apart, and `check` with network and subprocesses blocked.

`python3 -I conformance/tools/features_check.py [--json] [--targets]`

`--targets` runs only the `check --target` checks (3, and 4's records under every target), which is what
matrix_check.py's `features-check:check --target` scenarios name (D-2190).

1. **PLAT-01-01**: the published compatibility set (`library/fortis/compatibility.yaml`) validates (schema, set
   version, every package a standard name at the set's version); a manifest naming a standard package at another
   version, or one outside the set, is refused (E-NAM-031); at the set's version it is accepted.
2. **PLAT-01-02**: every standard-library module parses with the core grammar and uses only the core's reserved
   declaration heads (LR 16); a package cannot add grammar, tokens or effects: a new head, a new token and an effect
   declaration are each a syntax error (E-SYN).
3. **PLAT-01-03 and PROG-ARC-03**: for every target and every standard module, `check --target` reports E-NAM-030
   exactly when the target's feature set lacks the module's (build_check.py covers the native side).
4. **PROG-VM-04**: every corpus module type-checks to the same records under every target (apart from E-NAM-030
   for a module the target lacks), and under the debug and release builds of the checker (frontend_check.py
   `--binary`: in a gate run, the frontend step's own comparison, D-2268).
5. **PROG-ARC-06**: a feature-set error (E-NAM-030, field `feature_set`), an effect error (E-EFF-001) and an
   authority error (E-EFF-010) are distinct codes; the typed IR keeps each function's effects and authorities in
   separate fields, and the build manifest also names the target's feature set (build_check.py).
6. **PROG-FND-02**: `fortisc check` over the corpus inside a new network namespace, under a seccomp filter that
   refuses process creation and network sockets, gives exactly the records it gives unrestricted; the same filter
   stops a process that tries to start a subprocess or open a network socket.

The independent checks run at once (`--jobs N`, by default the gate's FORTIS_JOBS, else every core;
conformance/tools/parallel.py): 4's debug build comparison and 6's two corpus checks start first, as children of their
own, while 3's and 4's target checks run; every check is reported in the order above.
"""
import ctypes
import json
import os
import re
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
HEADS = {"application", "explore", "context", "provide", "inject", "model", "view", "component", "observation"}

MODULES = {"fortis.prelude": "core", "fortis.text": "core", "fortis.collections": "core", "fortis.numeric": "core", "fortis.time": "core", "fortis.money": "core",
           "fortis.codec": "alloc", "fortis.regex": "alloc", "fortis.host": "host", "fortis.runtime": "host", "fortis.runtime.executor": "async", "fortis.di": "host", "fortis.data": "host",
           "fortis.telemetry": "host", "fortis.security": "host", "fortis.config": "host", "fortis.packages": "host", "fortis.http": "web", "fortis.mail": "web", "fortis.web": "web",
           "fortis.web.spa": "browser", "fortis.web.pwa": "browser", "fortis.desktop": "desktop"}
TARGETS = {"x86_64-unknown-linux-gnu": {"core", "alloc", "host", "async", "web"}, "aarch64-apple-darwin": {"core", "alloc", "host", "async", "web"},
           "x86_64-pc-windows-msvc": {"core", "alloc", "host", "async", "web"}, "wasm32-wasip1": {"core", "alloc"}, "thumbv7em-none-eabihf": {"core"},
           "wasm32-unknown-unknown": {"core", "alloc", "browser"}}


def records(args, cwd=ROOT, **kw):
    r = subprocess.run([FORTISC] + args, capture_output=True, text=True, encoding="utf-8", cwd=cwd, timeout=3600, **kw)
    return r.returncode, [json.loads(l) for l in r.stdout.splitlines() if l.startswith("{")], r


# ---- the sandbox of PROG-FND-02: a new user and network namespace, and a seccomp filter --------------------------
libc = ctypes.CDLL(None, use_errno=True)
AUDIT_ARCH_X86_64, CLONE_THREAD = 0xC000003E, 0x00010000
ALLOW, ERRNO = 0x7FFF0000, 0x00050000
NR = {"socket": 41, "clone": 56, "fork": 57, "vfork": 58, "clone3": 435}


def bpf(code, jt, jf, k):
    return struct.pack("HBBI", code, jt, jf, k)


def filter_program():
    """Refuse fork, vfork, clone without CLONE_THREAD (EPERM), clone3 (ENOSYS: threads fall back to clone) and any
    socket that is not a Unix socket (EACCES); allow everything else."""
    LD, JEQ, JSET, RET = 0x20, 0x15, 0x45, 0x06
    prog = [
        bpf(LD, 0, 0, 4),                          # 0  architecture
        bpf(JEQ, 1, 0, AUDIT_ARCH_X86_64),         # 1
        bpf(RET, 0, 0, ERRNO | 1),                 # 2  another architecture: refused
        bpf(LD, 0, 0, 0),                          # 3  system call number
        bpf(JEQ, 0, 1, NR["fork"]),                # 4
        bpf(RET, 0, 0, ERRNO | 1),                 # 5  fork: EPERM
        bpf(JEQ, 0, 1, NR["vfork"]),               # 6
        bpf(RET, 0, 0, ERRNO | 1),                 # 7  vfork: EPERM
        bpf(JEQ, 0, 1, NR["clone3"]),              # 8
        bpf(RET, 0, 0, ERRNO | 38),                # 9  clone3: ENOSYS (a thread falls back to clone)
        bpf(JEQ, 0, 4, NR["clone"]),               # 10 clone: to 11, else to 15
        bpf(LD, 0, 0, 16),                         # 11 its flags
        bpf(JSET, 0, 1, CLONE_THREAD),             # 12
        bpf(RET, 0, 0, ALLOW),                     # 13 a thread
        bpf(RET, 0, 0, ERRNO | 1),                 # 14 a process: EPERM
        bpf(JEQ, 0, 4, NR["socket"]),              # 15 socket: to 16, else to 20
        bpf(LD, 0, 0, 16),                         # 16 its domain
        bpf(JEQ, 0, 1, 1),                         # 17 AF_UNIX
        bpf(RET, 0, 0, ALLOW),                     # 18 a Unix socket
        bpf(RET, 0, 0, ERRNO | 13),                # 19 a network socket: EACCES
        bpf(RET, 0, 0, ALLOW),                     # 20 anything else
    ]
    return prog


def sandbox():
    """preexec_fn: enter new namespaces (no network), then install the filter."""
    if libc.unshare(0x10000000 | 0x40000000) != 0:      # CLONE_NEWUSER | CLONE_NEWNET
        os._exit(97)
    prog = filter_program()
    buf = ctypes.create_string_buffer(b"".join(prog))
    class SockFprog(ctypes.Structure):
        _fields_ = [("len", ctypes.c_ushort), ("filter", ctypes.c_void_p)]
    fprog = SockFprog(len(prog), ctypes.cast(buf, ctypes.c_void_p))
    if libc.prctl(38, 1, 0, 0, 0) != 0:                    # PR_SET_NO_NEW_PRIVS
        os._exit(98)
    if libc.prctl(22, 2, ctypes.byref(fprog), 0, 0) != 0:  # PR_SET_SECCOMP, SECCOMP_MODE_FILTER
        os._exit(99)


TARGETS_RESULT = os.path.join(ROOT, "build", "features-targets.json")
DEBUG_FORTISC = "compiler/target/debug/fortisc"


def builds_line(environ=None):
    """frontend_check.py's line comparing the release and debug builds of the checker over the corpus, as the frontend step
    of this gate run printed it: the line, or why there is none to trust (which is no pass). None when this is no gate run
    with that step: the comparison is then run here (D-2268)."""
    import gate_results
    kept, why = gate_results.read("frontend-builds", "frontend", environ)
    if kept is None:
        return why
    return kept["line"] if kept.get("binary") == DEBUG_FORTISC else f"the frontend step compared {kept.get('binary')}, not the debug build"


def head():
    """The checkout's commit, or None outside a git checkout."""
    r = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8")
    return r.stdout.strip() or None if r.returncode == 0 else None


def write_targets(rows):
    """build/features-targets.json: the `check --target` checks' rows (3 and 4), their verdict and the line a `--targets`
    run ends with, with the gate run (FORTIS_GATE_RUN, gate.py) and the commit they belong to; written whole, under
    a temporary name first, so a reader never sees half of it."""
    ok = all(r["ok"] for r in rows)
    data = {"gate_run": os.environ.get("FORTIS_GATE_RUN") or None, "commit": head(), "ok": ok,
            "summary": "features check: " + ("OK" if ok else "FAILED"), "checks": rows}
    os.makedirs(os.path.dirname(TARGETS_RESULT), exist_ok=True)
    part = f"{TARGETS_RESULT}.{os.getpid()}.part"
    with open(part, "w", encoding="utf-8", newline="") as out:
        json.dump(data, out, indent=1)
    os.replace(part, TARGETS_RESULT)


def corpus_files():
    """4's and 6's corpus: every module of the programs, the corpus and the examples, relative to the checkout."""
    return sorted(os.path.join(d, f) for d in ("conformance/programs", "conformance/corpus", "examples") for f in os.listdir(os.path.join(ROOT, d)) if f.endswith(".ft"))


def finished(proc, out, err):
    """A child started with its output in files, once it ends: as subprocess.run gives it."""
    proc.wait()
    texts = []
    for f in (out, err):
        f.seek(0)
        texts.append(f.read())
        f.close()
    return subprocess.CompletedProcess(proc.args, proc.returncode, texts[0], texts[1])


def main(argv):
    rows, problems = [], 0

    def expect(name, ok, detail=""):
        nonlocal problems
        rows.append({"check": name, "ok": bool(ok), "detail": str(detail)[:700]})
        problems += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {str(detail)[:400]}"))

    import parallel
    work = tempfile.mkdtemp(prefix="fortis-features-")
    targets_only = "--targets" in argv
    # the checks run at once where they are independent, up to `--jobs N` (by default the gate's FORTIS_JOBS) at a time
    jobs = parallel.jobs(argv)
    rerun = None
    if not targets_only:
        # the debug checker comes from the build (the gate's cargo-build-debug step, CI's build job), as for the
        # frontend step; building it here rebuilt it from nothing where the build had come from another job (D-2190)
        if not os.path.exists(os.path.join(ROOT, "compiler", "target", "debug", "fortisc" + (".exe" if os.name == "nt" else ""))):
            subprocess.run(["cargo", "build", "-q", "-p", "fortisc"], cwd=os.path.join(ROOT, "compiler"), capture_output=True, timeout=3600)
        # 4's debug build comparison (frontend_check --binary), unless the frontend step of this gate run has made it, runs
        # beside the checks below; their children take a few of the step's cores from it while they run
        builds = builds_line()
        env = dict(os.environ, FORTIS_JOBS=str(max(1, jobs - min(jobs // 2, 6))))
        # 6's two checks of the corpus, unrestricted and in the sandbox, also start now, while this process has no thread
        # of its own (the sandbox's preexec_fn runs Python in the child between fork and exec); every one of these
        # children writes its output to files in `work`, read in its check's place
        if builds is None:
            out = open(os.path.join(work, "rerun.out"), "w+", encoding="utf-8")
            err = open(os.path.join(work, "rerun.err"), "w+", encoding="utf-8")
            rerun = (subprocess.Popen([sys.executable, "-I", os.path.join(HERE, "frontend_check.py"), "--binary", DEBUG_FORTISC, "--builds-only"],
                                      stdout=out, stderr=err, cwd=ROOT, env=env), out, err)
        sandboxed = {}
        for name, box in (("plain", False), ("boxed", True)):
            out = open(os.path.join(work, f"{name}.out"), "w+", encoding="utf-8")
            err = open(os.path.join(work, f"{name}.err"), "w+", encoding="utf-8")
            proc = subprocess.Popen([FORTISC, "check", "--format", "json"] + corpus_files(), stdout=out, stderr=err, cwd=ROOT,
                                    preexec_fn=sandbox if box else None)
            sandboxed[name] = (proc, out, err)
        side = (min(jobs // 2, 6) or 1) if rerun else jobs
    else:
        side = jobs
    if not targets_only:
        # 1. PLAT-01-01
        text = open(os.path.join(ROOT, "library", "fortis", "compatibility.yaml"), encoding="utf-8").read()
        # only the `packages:` block: the file also pins telemetry wire contracts (`otlp`), which are not packages
        block = re.search(r"^packages:\n((?:  .*\n)+)", text, re.M)
        pkgs = dict(re.findall(r"^  ([a-z.]+): \"([^\"]+)\"$", block.group(1), re.M)) if block else {}
        setv = re.search(r'^set: "([^"]+)"', text, re.M)
        expect("the compatibility set validates: schema, set version, every package a standard name at the set's version",
               "schema: fortis.compatibility/v1" in text and setv and pkgs and all((p == "fortis" or p.startswith("fortis.")) and v == setv.group(1) for p, v in pkgs.items()), pkgs)
        code, recs, _ = records(["check", "--format", "json", "conformance/features/mixed.version"])
        expect("a standard package at a version outside the set is refused (E-NAM-031)", code == 1 and [r["code"] for r in recs] == ["E-NAM-031"] and "2.0" in recs[0]["message"])

        def manifest_case(name, deps):
            d = os.path.join(work, name)
            os.makedirs(os.path.join(d, "src"), exist_ok=True)
            open(os.path.join(d, "project.yaml"), "w", encoding="utf-8", newline="").write(f"schema: fortis.project/v1\nname: {name}\nversion: 1.0.0\nexports: [app]\ndependencies:\n{deps}")
            open(os.path.join(d, "src", "app.ft"), "w", encoding="utf-8", newline="").write("export pure func answer() Int => 42\n")
            return records(["check", "--format", "json", d])
        code, recs, _ = manifest_case("not.in.set", '  fortis: "1.0"\n  fortis.unknown: "1.0"\n')
        expect("a standard package that is not in the set is refused (E-NAM-031)", code == 1 and [r["code"] for r in recs] == ["E-NAM-031"])
        code, recs, _ = manifest_case("in.set", '  fortis: "1.0"\n  fortis.http: "1.0"\n')
        expect("standard packages at the set's version are accepted", code == 0 and not recs, recs)
        # 2. PLAT-01-02
        lib = [os.path.join(dp, f) for dp, _, fs in os.walk(os.path.join(ROOT, "library")) for f in fs if f.endswith(".ft")]
        out = subprocess.run([FORTISC, "syntax"] + lib, capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout
        bad = [l for l in out.splitlines() if "\tok\t" not in l]
        used_heads = {h for f in lib for h in re.findall(r"^\s*(?:export\s+)?([a-z]+)\s+[A-Z]\w*\s*\{", open(f, encoding="utf-8").read(), re.M)} - {"class", "enum", "interface", "mixin", "error", "contract", "aspect", "type"}
        expect(f"every standard-library module ({len(lib)}) parses with the core grammar and uses only reserved heads", not bad and used_heads <= HEADS, bad[:3] or used_heads)
        for name, src in (("a new declaration head", "widget Panel {\n  size: Int\n}\n"), ("a new token", "export pure func f(a: Int) Int => a @@ 1\n"), ("an effect declaration", "effect telemetry\n")):
            p = os.path.join(work, "ext.ft")
            open(p, "w", encoding="utf-8", newline="").write(src)
            code, recs, _ = records(["check", "--format", "json", p])
            expect(f"a package cannot add grammar: {name} is a syntax error", code == 1 and recs and recs[0]["code"].startswith("E-SYN"), recs)
    # 3. PLAT-01-03: each module's one-line importer in a directory of its own, so that every (module, target) check
    # runs at once
    wrong = []
    importer = {}
    for i, module in enumerate(MODULES):
        importer[module] = os.path.join(work, f"imp-{i}", "imp.ft")
        os.makedirs(os.path.dirname(importer[module]), exist_ok=True)
        open(importer[module], "w", encoding="utf-8", newline="").write(f"import {module}\n")
    pairs = [(module, target) for module in MODULES for target in TARGETS]
    lacks = lambda pair: any(r["code"] == "E-NAM-030" for r in records(["check", "--format", "json", "--target", pair[1], importer[pair[0]]])[1])  # noqa: E731
    for (module, target), got in zip(pairs, parallel.run_all(lacks, pairs, side)):
        if got != (MODULES[module] not in TARGETS[target]):
            wrong.append((module, target, got))
    expect(f"check --target reports E-NAM-030 exactly when the target lacks the module ({len(MODULES)} modules x {len(TARGETS)} targets)", not wrong, wrong[:5])
    # 4. PROG-VM-04: the corpus checked with no target and under each, at once
    corpus = corpus_files()
    under = [None] + list(TARGETS)
    checked = parallel.run_all(lambda t: records(["check", "--format", "json"] + (["--target", t] if t else []) + corpus)[1], under, side)
    base = checked[0]
    differs = []
    for target, recs in zip(TARGETS, checked[1:]):
        if [r for r in recs if r["code"] != "E-NAM-030"] != base:
            differs.append(target)
    expect(f"{len(corpus)} corpus modules type-check to the same records under every target ({len(TARGETS)})", not differs, differs)
    # 3's and 4's verdicts for matrix_check.py's `features-check:` scenarios, which a gate run reads from here instead of
    # running the same checks again (`--targets` gives exactly these rows)
    write_targets(rows[-2:])
    if not targets_only:
        dbg_out = finished(*rerun).stdout if rerun else builds
        line = next((l for l in dbg_out.splitlines() if l.startswith("builds:")), "")
        expect("the debug and release builds of the checker give identical records (frontend_check --binary)", ", 0 differ" in line, line or dbg_out[-300:])
        # 5. PROG-ARC-06
        arc = os.path.join(work, "arc.ft")
        open(arc, "w", encoding="utf-8", newline="").write("import fortis.host { Console }\n\npure func a(console: Console) Void {\n  console.print(\"x\")\n}\n\nfunc b(console: Console) Void {\n  console.print(\"y\")\n}\n")
        _, recs_t, _ = records(["check", "--format", "json", "--target", "thumbv7em-none-eabihf", arc])
        eff = os.path.join(work, "eff.ft")
        open(eff, "w", encoding="utf-8", newline="").write("import fortis.host { Host }\n\nfunc helper() Void {\n  let caps = Host.capabilities()\n  caps.console.print(\"z\")\n}\n")
        _, recs_e, _ = records(["check", "--format", "json", eff])
        _, recs_p, _ = records(["check", "--format", "json", arc])
        codes = {r["code"]: r for r in recs_t + recs_e + recs_p}
        expect("feature set, effect and authority errors are distinct codes (E-NAM-030, E-EFF-001, E-EFF-010)",
               {"E-NAM-030", "E-EFF-001", "E-EFF-010"} <= set(codes) and "feature_set" in codes["E-NAM-030"]["fields"] and codes["E-NAM-030"]["class"] != codes["E-EFF-001"]["class"], sorted(codes))
        mir = subprocess.run([FORTISC, "mir", "--json", "examples/04_collections.ft"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.splitlines()
        fns = json.loads(mir[0])["functions"] if mir else []
        expect("the typed IR keeps each function's effects and authorities in separate fields", fns and all({"effects", "authorities"} <= set(f.get("effects", {})) for f in fns), len(fns))
        # 6. PROG-FND-02
        plain, boxed = (finished(*sandboxed[name]) for name in ("plain", "boxed"))
        expect(f"check over {len(corpus)} modules with network and subprocesses blocked gives exactly its unrestricted records ({len(plain.stdout.splitlines())})",
               boxed.returncode == plain.returncode and boxed.stdout == plain.stdout and plain.stdout, (boxed.returncode, boxed.stderr[-300:]))
        locked = subprocess.run([FORTISC, "check", "--format", "json", "conformance/lock/lock.ok"], capture_output=True, text=True, cwd=ROOT, preexec_fn=sandbox, encoding="utf-8")
        expect("check of a locked package works in the sandbox (no toolchain subprocess)", locked.returncode in (0, 1) and "Rust toolchain" not in locked.stdout, locked.stdout[-300:] + locked.stderr[-200:])
        spawn = subprocess.run([sys.executable, "-I", "-c", "import subprocess; subprocess.run(['true'])"], capture_output=True, text=True, preexec_fn=sandbox, encoding="utf-8")
        sock = subprocess.run([sys.executable, "-I", "-c", "import socket; socket.socket(socket.AF_INET, socket.SOCK_STREAM)"], capture_output=True, text=True, preexec_fn=sandbox, encoding="utf-8")
        unix = subprocess.run([sys.executable, "-I", "-c", "import socket, threading; socket.socket(socket.AF_UNIX); t = threading.Thread(target=lambda: None); t.start(); t.join()"], capture_output=True, text=True, preexec_fn=sandbox, encoding="utf-8")
        expect("the sandbox stops a subprocess and a network socket, and allows threads and Unix sockets",
               spawn.returncode != 0 and sock.returncode != 0 and unix.returncode == 0, (spawn.stderr[-150:], sock.stderr[-150:], unix.stderr[-150:]))
    if "--json" in argv and not targets_only:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rules": ["PLAT-01-01", "PLAT-01-02", "PLAT-01-03", "PROG-ARC-03", "PROG-VM-04", "PROG-ARC-06", "PROG-FND-02"], "checks": rows}, open(os.path.join(ROOT, "build", "features.json"), "w", encoding="utf-8", newline=""), indent=1)
    print(f"\n{len(rows)} checks, {sum(r['ok'] for r in rows)} pass")
    print("features check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
