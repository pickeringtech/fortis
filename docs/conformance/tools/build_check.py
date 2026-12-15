"""DEL-43 criteria 4 and 5 (native part): offline, reproducible native builds with a manifest, and target feature
sets enforced before native compilation.

`python3 -I conformance/tools/build_check.py [--json] [--no-clones] [--shard J/2]`

`--shard 1/2` runs check 1 alone, with compilers the clones build themselves, so it needs no built toolchain; `--shard
2/2` runs every other check, as `--no-clones` does. The two together are the whole check, for CI's shards.

Every build runs with the network blocked (`unshare -rn`).

1. **Reproducible from clean clones** (PROG-NFR-22): the committed tree is cloned twice into different directories
   (a tree that is not a git checkout, such as a plain download, is copied twice, less its build output);
   each clone builds its own compiler (paths remapped) and then `examples/apps/orders` against one `fortis.lock`
   written by the first clone's compiler. Both clones must verify the lockfile (so their compilers are identical)
   and produce byte-identical executables; their manifests may differ only in the fields the manifest itself
   lists as nondeterministic, and the ELF sections that differ are disclosed (none are expected). The full tier
   runs the clones; `--no-clones` (the quick tier) leaves them out but still builds one package copied to two
   directories, which must give byte-identical executables that hold neither directory (D-302).
2. **No build scripts, vendored crates** (PROG-CMP-06): a package that ships a build script is refused before Cargo
   runs (E-NAM-032, and no crate is generated); the crate graph of a build holds only the toolchain's path crates.
   The HTTP stack (v0.3 R14; PROG-CMP-06 as X-930 reads it): compiler/vendor is as crates.io publishes it
   (vendor_tree.py); a program that imports no `fortis.http` is compiled against a runtime of the toolchain's crates
   alone, which ran no build script, and its executable holds no symbol or source path of a vendored crate; a program
   that imports `fortis.http` builds offline from an empty Cargo home, its generated crate names the `http`
   feature, its crate graph adds exactly the vendored crates the Unix hosts build, and building its runtime afresh
   runs exactly four build scripts, those of ring, libc, httparse and rustls.
3. **Compile and link apart; no rewrites** (PROG-NFR-07): a build reports compile and link time separately (the link
   timed by `fortisc` acting as the linker); building an unchanged program rewrites no generated file (their
   modification times are unchanged) and links nothing.
4. **Changes exposed** (PROG-NFR-15): rebuilding after a change that adds an allocation reports the code-size delta
   and the function whose allocation changed.
5. **Feature sets** (PROG-ARC-03, PLAT-01-03): a module the target lacks fails `check --target` and `build --target`
   with E-NAM-030 before any native step; the same program builds for the host.
6. **Kits** (PLAT-01-04, PLAT-01-05): a program importing standard modules it never uses compiles to the same
   executable as one that imports nothing, and runs identically on the VM.
7. **Trust and the three notions** (PROG-ARC-05, PROG-ARC-06): the manifest lists, per function, the trusted
   operations it reaches, and keeps the target's feature set, each function's effects and its authorities in
   separate fields.
8. **Emit only** (R17, X-541): `build --emit-only` writes a file's or a package's generated crate where the build
   would compile it, prints where it wrote it (an `emit` record when the output is JSON), and builds nothing: no
   executable, no manifest. A full build afterwards compiles that very crate and rewrites none of it.
"""
import hashlib
import json
import os
import re
import shutil
import shlex
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
BUILD = os.path.join(ROOT, "conformance", "build")
sys.path.insert(0, HERE)
import vendor_tree  # noqa: E402


def runtime_dir(http, data=False):
    """Where `fortisc build` prebuilds the runtime (compiler/crates/fortisc/src/build.rs, runtime_dir_for)."""
    return os.path.join(ROOT, "build", "native-runtime" + ("-http" if http else "") + ("-data" if data else ""))


def runtime_contents(directory):
    """The crates a prebuilt runtime holds and the packages whose build scripts its build ran, each sorted, from the
    release/fortis-runtime.json that fortisc writes from cargo's artifact messages: cargo 1.100 changed the directory
    layout this read before, and says tools must not rely on it (D-2182). Empty lists when there is none."""
    path = os.path.join(directory, "release", "fortis-runtime.json")
    if not os.path.exists(path):
        return {"rlibs": [], "build_scripts": []}
    record = json.load(open(path, encoding="utf-8"))
    return {"rlibs": sorted(record.get("crates", [])), "build_scripts": sorted(record.get("build_scripts", []))}


def cargo_libraries(messages, crate):
    """The rlibs of `crate` and every other library file named by cargo's artifact messages (`--message-format json`),
    wherever cargo keeps them (D-2182)."""
    mine, others = [], []
    for line in messages.splitlines():
        try:
            m = json.loads(line)
        except ValueError:
            continue
        if not isinstance(m, dict) or m.get("reason") != "compiler-artifact":
            continue
        for f in m.get("filenames", []):
            if f.endswith((".rlib", ".rmeta", ".so", ".dylib", ".dll")):
                if m.get("target", {}).get("name") != crate:
                    others.append(f)
                elif f.endswith(".rlib"):
                    mine.append(f)
    return sorted(mine), others


def gathered(files, directory):
    """`directory`, holding a hard link to (or a copy of) each of `files`, so that rustc reads them through one
    `-L dependency=`."""
    os.makedirs(directory, exist_ok=True)
    for f in files:
        to = os.path.join(directory, os.path.basename(f))
        if not os.path.exists(to):
            try:
                os.link(f, to)
            except OSError:
                shutil.copy2(f, to)
    return directory


def vendored_traces(data, crates):
    """The vendored crates (crate names) whose symbols an executable's bytes hold, by their mangled crate root (`_ZN5tokio`
    in the legacy scheme, `Cs…_5tokio` in v0), with ring's C symbols (`ring_core_`) and any source path under
    compiler/vendor (a panic location); empty for an executable that links none of them."""
    found = []
    for name in sorted(crates):
        ident = name.replace("-", "_").encode()
        if re.search(rb"(?:_ZN|C(?:s[0-9A-Za-z]*_)?)" + str(len(ident)).encode() + re.escape(ident), data):
            found.append(name)
    if b"ring_core_" in data:
        found.append("ring (C symbols)")
    if b"sqlite3_open" in data:
        found.append("SQLite (C symbols)")
    if b"compiler/vendor/" in data:
        found.append("a compiler/vendor source path")
    return found


def host_triple():
    out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, encoding="utf-8").stdout
    return next((l.split(":", 1)[1].strip() for l in out.splitlines() if l.startswith("host:")), "x86_64-unknown-linux-gnu")


def sysroot_crates():
    """The crate names of the Rust standard library's own rlibs (`libc` and `cfg_if` among them): every executable
    links std's copies, so a symbol search cannot tell those vendored crates apart, and the runtime's rlibs say
    instead that the vendored copies are absent."""
    sysroot = subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True, encoding="utf-8").stdout.strip()
    d = os.path.join(sysroot, "lib", "rustlib", host_triple(), "lib")
    return {re.sub(r"-[0-9a-f]+$", "", f[3:-5]) for f in os.listdir(d) if f.startswith("lib") and f.endswith(".rlib")} if os.path.isdir(d) else set()


def generated_graph(crate_dir):
    """The packages of a generated crate's graph on this host: (path crates' names, [(name, version)] of the rest, the
    rest's library crate names as rustc names them: `webpki` for rustls-webpki, `pin_project_lite`)."""
    r = subprocess.run(["cargo", "metadata", "--offline", "--format-version", "1", "--filter-platform", host_triple()],
                       capture_output=True, text=True, cwd=crate_dir, encoding="utf-8")
    if r.returncode != 0:
        return None, r.stderr[-300:], set()
    ps = json.loads(r.stdout)["packages"]
    libs = {t["name"].replace("-", "_") for p in ps if p["source"] is not None for t in p["targets"] if "lib" in t["kind"] or "rlib" in t["kind"]}
    return sorted(p["name"] for p in ps if p["source"] is None), sorted((p["name"], p["version"]) for p in ps if p["source"] is not None), libs


def offline():
    try:
        return ["unshare", "-rn"] if subprocess.run(["unshare", "-rn", "true"], capture_output=True).returncode == 0 else []
    except FileNotFoundError:
        return []


NET = offline()


def run(args, cwd=ROOT, env=None, timeout=3600):
    r = subprocess.run(NET + args, capture_output=True, text=True, cwd=cwd, timeout=timeout, env=env, encoding="utf-8")
    return r.returncode, r.stdout, r.stderr


def sha(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def manifest(path):
    return json.load(open(path + ".build.json", encoding="utf-8"))


def clean_clone(c, in_git, commit, jobs):
    """One clean clone at `commit` (a git checkout's clone, or a plain download's copy less its build output) and its
    compiler, built offline with its paths remapped: (cargo's exit status, seconds, its error tail, its messages)."""
    if in_git:
        subprocess.run(["git", "clone", "-q", "--no-hardlinks", ROOT, c], check=True)
        subprocess.run(["git", "checkout", "-q", commit], cwd=c, check=True)
    else:
        sys.path.insert(0, HERE)
        import hygiene_check
        for rel in hygiene_check.walked_files():
            os.makedirs(os.path.dirname(os.path.join(c, rel)), exist_ok=True)
            shutil.copy2(os.path.join(ROOT, rel), os.path.join(c, rel), follow_symlinks=False)
    env = dict({k:v for k,v in os.environ.items() if not k.startswith(("LIBSQLITE3_", "SQLITE_MAX_"))}, RUSTFLAGS=f"--remap-path-prefix={c}=/fortis --remap-path-prefix={os.path.expanduser('~')}/.cargo=/cargo", CARGO_TARGET_DIR=os.path.join(c, "compiler", "target"))
    env["CC_SHELL_ESCAPED_FLAGS"] = "1"
    env["CFLAGS"] = env.get("CFLAGS", "") + " " + shlex.quote(f"-ffile-prefix-map={c}=/fortis")
    if jobs:
        env["CARGO_BUILD_JOBS"] = str(jobs)        # each build's share of the step's cores, which the two builds split
    t0 = time.time()
    code, so, se = run(["cargo", "build", "--release", "--offline", "-q", "--message-format", "json-render-diagnostics", "-p", "fortisc"], cwd=os.path.join(c, "compiler"), env=env, timeout=7200)
    return code, time.time() - t0, se[-300:], so


def clean_clones(clones):
    """Both clones of 1 and their compilers, at once: [clean_clone(c) for each]. Under the gate (FORTIS_JOBS) each
    build takes half the step's share of the cores; run by hand, Cargo's own default."""
    import parallel
    in_git = subprocess.run(["git", "rev-parse", "--is-inside-work-tree"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() == "true"
    commit = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() if in_git else "(not a git checkout)"
    share = os.environ.get(parallel.ENV, "")
    jobs = max(1, int(share) // len(clones)) if share.isdigit() else None
    return parallel.run_all(lambda c: clean_clone(c, in_git, commit, jobs), clones, len(clones))


def main(argv):
    rows, problems = [], 0

    def expect(name, ok, detail=""):
        nonlocal problems
        rows.append({"check": name, "ok": bool(ok), "detail": detail if isinstance(detail, (dict, list)) else str(detail)[:800]})
        problems += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + ("" if ok else f": {str(detail)[:500]}"))

    def checkout_checks(work, out):
        """Checks 2 to 8, which build in this checkout."""
        # 2. build scripts
        gen_dir = os.path.join(ROOT, "build", "native-build", "fb_with_build_script")
        shutil.rmtree(gen_dir, ignore_errors=True)
        code, so, se = run([FORTISC, "build", "--format", "json", os.path.join(BUILD, "with.build.script")])
        recs = [json.loads(l) for l in so.splitlines() if l.startswith("{") and '"code"' in l]
        expect("a package that ships a build script is refused before Cargo runs (E-NAM-032; no crate generated)",
               code == 1 and recs and all(r["code"] == "E-NAM-032" for r in recs) and not os.path.exists(gen_dir), recs)
        code, so, se = run([FORTISC, "check", "--format", "json", os.path.join(BUILD, "with.build.script")])
        expect("check accepts it: a build script is a native-build concern", code == 0, so + se)
        # 3. compile and link apart, no rewrites
        orders = os.path.join(out, "orders")
        gen = os.path.join(ROOT, "build", "native-build", "fb_orders")
        shutil.rmtree(gen, ignore_errors=True)     # a fresh crate: the first build compiles and links
        code, so, se = run([FORTISC, "build", "--format", "text", "--out", orders, "examples/apps/orders"])
        m1 = manifest(orders) if code == 0 else {}
        t = m1.get("timings", {})
        expect("a build reports compile and link time separately", code == 0 and float(t.get("compile_ms", 0)) > 0 and float(t.get("link_ms", 0)) > 0, (so + se)[-400:] or t)
        mtimes = {f: os.stat(os.path.join(gen, f)).st_mtime_ns for f in ("Cargo.toml", "src/main.rs")} if code == 0 else {}
        time.sleep(1.1)
        code, so, se = run([FORTISC, "build", "--format", "text", "--out", orders, "examples/apps/orders"])
        m2 = manifest(orders) if code == 0 else {}
        after = {f: os.stat(os.path.join(gen, f)).st_mtime_ns for f in ("Cargo.toml", "src/main.rs")} if code == 0 else {}
        expect("an unchanged program rewrites no generated file and links nothing",
               code == 0 and m2.get("rewritten") == [] and after == mtimes and float(m2.get("timings", {}).get("link_ms", 1)) == 0 and m2["binary"]["sha256"] == m1["binary"]["sha256"], m2.get("timings"))
        # 7. trust and the three notions
        trust = {t["operation"]: t for t in m1.get("trust", [])}
        main_ops = {a["operation"] for a in trust.get("shop.orders.main::function main", {}).get("assumptions", [])}
        expect("the manifest lists each function's trusted operations, transitively (main reaches FileSystem.readText and Console.print)",
               {"FileSystem.readText", "Console.print"} <= main_ops and all("assumptions" in t for t in trust.values()), sorted(main_ops))
        fns = m1.get("functions", {})
        expect("feature set, effects and authorities are separate fields of the manifest",
               m1.get("target", {}).get("feature_set") and fns and all(set(v) == {"effects", "authorities"} for v in fns.values()), m1.get("target"))
        crate_graph = subprocess.run(["cargo", "metadata", "--offline", "--format-version", "1"], capture_output=True, text=True, cwd=gen, encoding="utf-8")
        pkgs = sorted(p["name"] for p in json.loads(crate_graph.stdout)["packages"]) if crate_graph.returncode == 0 else []
        expect("the crate graph holds only the generated crate and the toolchain's vendored support crates, none with a build script",
               pkgs == ["fb_orders", "fortis-diag", "fortis-native", "fortis-pin-project", "fortis-runtime"], pkgs)
        # 2, the HTTP stack (v0.3 R14; PROG-CMP-06 as X-930 reads it)
        for name, ok, detail in vendor_tree.check():
            expect(f"compiler/vendor: {name}", ok, detail)
        kept = sorted(vendor_tree.external_graph(vendor_tree.cargo_metadata(host_triple(), ("fortis-native/http",)))[0])
        plain_rt = runtime_contents(runtime_dir(http=False))
        expect("a program that imports no fortis.http is compiled against a runtime of the toolchain's crates alone, whose build ran no build script",
               plain_rt["rlibs"] and all(n.startswith("fortis_") for n in plain_rt["rlibs"]) and plain_rt["build_scripts"] == [], plain_rt)
        std_own = sysroot_crates()
        traces = vendored_traces(open(orders, "rb").read(), {n for n, _ in kept if n.replace("-", "_") not in std_own}) if os.path.exists(orders) else ["no executable"]
        expect("its executable holds no symbol or source path of a vendored crate (PLAT-01-05; std's own libc and cfg-if aside)", not traces, traces)
        http_rt, gen_http = runtime_dir(http=True), os.path.join(ROOT, "build", "native-build", "fb_http")
        shutil.rmtree(http_rt, ignore_errors=True)      # built afresh, so the build scripts observed are the ones it ran
        shutil.rmtree(gen_http, ignore_errors=True)
        home = os.path.join(work, "empty-cargo-home")
        os.makedirs(home)
        http_exe = os.path.join(out, "http")
        code, so, se = run([FORTISC, "build", "--format", "text", "--out", http_exe, os.path.join(BUILD, "http.ft")], env=dict(os.environ, CARGO_HOME=home))
        expect("a program that imports fortis.http builds offline from an empty Cargo home: Tokio, hyper and rustls build from compiler/vendor alone",
               code == 0 and os.path.exists(http_exe), (so + se)[-500:])
        deps_line = lambda d: next((l for l in open(os.path.join(d, "Cargo.toml"), encoding="utf-8") if l.startswith("fortis-native")), "") if os.path.exists(os.path.join(d, "Cargo.toml")) else ""  # noqa: E731
        expect("its generated crate names the runtime's `http` feature, and a program without fortis.http names no feature",
               'features = ["http"]' in deps_line(gen_http) and "features" not in deps_line(gen), [deps_line(gen_http), deps_line(gen)])
        path_crates, external, libs = generated_graph(gen_http) if os.path.isdir(gen_http) else (None, "no generated crate", set())
        expect(f"its crate graph is the toolchain's path crates and exactly the {len(kept)} vendored crates the Unix hosts build",
               path_crates == ["fb_http", "fortis-diag", "fortis-native", "fortis-pin-project", "fortis-runtime"] and external == kept,
               {"path": path_crates, "unexpected": sorted(set(external) - set(kept)) if isinstance(external, list) else external,
                "missing": sorted(set(kept) - set(external)) if isinstance(external, list) else []})
        http_built = runtime_contents(http_rt)
        expect(f"building its runtime ran exactly {len(vendor_tree.HTTP_BUILD_SCRIPTS)} build scripts, those of {', '.join(vendor_tree.HTTP_BUILD_SCRIPTS)} (X-930), and it holds every vendored crate",
               http_built["build_scripts"] == list(vendor_tree.HTTP_BUILD_SCRIPTS) and len(libs) == len(kept) and libs <= set(http_built["rlibs"]),
               {"build_scripts": http_built["build_scripts"], "libraries": len(libs), "missing_rlibs": sorted(libs - set(http_built["rlibs"]))})
        # All four feature sets pass through fortisc build. These data programs open and commit.
        for http in (False, True):
            target = runtime_dir(http, data=True)
            stem = "http_data" if http else "data"
            generated = os.path.join(ROOT, "build", "native-build", "fb_" + stem)
            shutil.rmtree(target, ignore_errors=True)  # observe the scripts in a fresh runtime build
            shutil.rmtree(generated, ignore_errors=True)
            features = ["fortis-native/data"] + (["fortis-native/http"] if http else [])
            exe = os.path.join(out, stem)
            code, so, se = run([FORTISC, "build", "--format", "text", "--out", exe,
                               os.path.join(BUILD, stem + ".ft")], env=dict(os.environ, CARGO_HOME=home))
            expected_features = 'features = ["http", "data"]' if http else 'features = ["data"]'
            expect(stem + " program selects its own generated runtime feature set",
                   code == 0 and expected_features in deps_line(generated), so + se)
            ran, stdout, stderr = run([exe]) if code == 0 else (-1, "", "not built")
            expect(stem + " program opens a database and commits a transaction", ran == 0, stdout + stderr)
            binary = open(exe, "rb").read() if code == 0 and os.path.exists(exe) else b""
            expect(stem + " executable retains live SQLite", b"sqlite3_open" in binary)
            built_rt = runtime_contents(target)
            scripts = sorted(vendor_tree.DATA_BUILD_SCRIPTS + (vendor_tree.HTTP_BUILD_SCRIPTS if http else ()))
            graph, _ = vendor_tree.external_graph(vendor_tree.cargo_metadata(host_triple(), tuple(features)))
            expected_libs = {n.replace("-", "_") for n, _ in graph}
            if "rustls-webpki" in {n for n, _ in graph}:
                expected_libs.discard("rustls_webpki")
                expected_libs.add("webpki")
            expect(f"{'http+data' if http else 'data'} runtime builds offline from an empty Cargo home with exactly its reviewed scripts",
                   code == 0 and built_rt["build_scripts"] == scripts and expected_libs <= set(built_rt["rlibs"]),
                   {"scripts":built_rt["build_scripts"], "expected":scripts, "stderr":se[-500:]})
            expect(f"{'http+data' if http else 'data'} graph contains bundled SQLite and no system-library probing crates",
                   ("libsqlite3-sys", "0.39.1") in graph and not ({"pkg-config", "vcpkg"} & {n for n,_ in graph}), sorted(graph))
        dependency_exe = os.path.join(out, "data_dependency")
        code, so, se = run([FORTISC, "build", "--out", dependency_exe, os.path.join(BUILD, "data.dependency")])
        dependency_gen = os.path.join(ROOT, "build", "native-build", "fb_data_dependency")
        expect("an import in a dependency package selects the data runtime",
               code == 0 and 'features = ["data"]' in deps_line(dependency_gen), so + se)
        ran, stdout, stderr = run([dependency_exe]) if code == 0 else (-1, "", "not built")
        expect("a dependency's SQLite call executes", ran == 0 and stdout.strip() == "true", stdout + stderr)
        # 1, in one checkout: where a package lies does not reach its executable (D-302). Two copies build to the
        # same bytes, and neither executable holds the directory it was built from.
        places = [os.path.join(work, "here", "orders"), os.path.join(work, "a-second-place", "deeper", "orders")]
        copies = []
        for i, place in enumerate(places):
            shutil.copytree(os.path.join(ROOT, "examples", "apps", "orders"), place)
            exe = os.path.join(out, f"orders-{i}")
            code, so, se = run([FORTISC, "build", "--format", "text", "--out", exe, place])
            copies.append(open(exe, "rb").read() if code == 0 else (so + se)[-300:])
        ok = all(isinstance(b, bytes) for b in copies)
        expect("a package built from two directories gives byte-identical executables, and neither holds its directory (D-302)",
               ok and copies[0] == copies[1] and not any(work.encode() in b for b in copies), copies if not ok else "the executables differ or hold the directory")
        # 4. changes exposed
        grow_dir = os.path.join(work, "grow")
        os.makedirs(grow_dir)
        prog = open(os.path.join(BUILD, "plain.ft"), encoding="utf-8").read()
        open(os.path.join(grow_dir, "app.ft"), "w", encoding="utf-8", newline="").write(prog)
        grow = os.path.join(out, "grow")
        c1, _, e1 = run([FORTISC, "build", "--format", "text", "--out", grow, "app.ft"], cwd=grow_dir)
        changed = prog.replace("  discard total\n", "  let label = \"total ${total}\"\n  discard label.scalarCount()\n")
        open(os.path.join(grow_dir, "app.ft"), "w", encoding="utf-8", newline="").write(changed)
        c2, s2, e2 = run([FORTISC, "build", "--format", "text", "--out", grow, "app.ft"], cwd=grow_dir)
        ch = manifest(grow).get("changes", {}) if c2 == 0 else {}
        alloc = [a for a in ch.get("allocation", []) if a["function"].endswith("function main")]
        expect("a change that adds an allocation is reported with its code-size delta and the function whose allocation changed",
               c1 == 0 and c2 == 0 and ch.get("code_size", {}).get("bytes", 0) != 0 and alloc and alloc[0]["after"]["allocates"] and not alloc[0]["before"]["allocates"], (s2 + e2)[-300:] or ch)
        # 5. feature sets
        host = os.path.join(BUILD, "host.ft")
        for target in ("wasm32-wasip1", "thumbv7em-none-eabihf"):
            code, so, _ = run([FORTISC, "check", "--format", "json", "--target", target, host])
            crec = [json.loads(l) for l in so.splitlines() if l.startswith("{")]
            gen_host = os.path.join(ROOT, "build", "native-build", "fb_host")
            shutil.rmtree(gen_host, ignore_errors=True)
            bcode, bso, _ = run([FORTISC, "build", "--format", "json", "--target", target, host])
            brec = [json.loads(l) for l in bso.splitlines() if l.startswith("{") and '"code"' in l]
            expect(f"`fortis.host` is absent on {target}: check and build refuse it with E-NAM-030 before any native step",
                   code == 1 and [r["code"] for r in crec] == ["E-NAM-030"] and bcode == 1 and [r["code"] for r in brec] == ["E-NAM-030"] and not os.path.exists(gen_host), crec + brec)
        code, so, se = run([FORTISC, "build", "--format", "text", "--out", os.path.join(out, "host"), host])
        expect("the same program builds for the host target", code == 0, so + se)
        # 6. kits: unused imports are not linked and do no work
        bins = []
        for name in ("plain.ft", "imports.ft"):
            d = os.path.join(work, name.split(".")[0])
            os.makedirs(d)
            shutil.copy(os.path.join(BUILD, name), os.path.join(d, "app.ft"))
            exe = os.path.join(d, "app")
            code, so, se = run([FORTISC, "build", "--format", "text", "--out", exe, "app.ft"], cwd=d)
            bins.append(sha(exe) if code == 0 else (so + se))
        expect("a program importing modules it never uses builds to the same executable as one importing nothing (PLAT-01-05)", bins[0] == bins[1], bins)
        vm = [run([FORTISC, "vm", os.path.join(BUILD, n)])[1].replace(n, "") for n in ("plain.ft", "imports.ft")]
        expect("importing standard modules performs no runtime work: the VM observes the same run (PLAT-01-04)", vm[0] == vm[1] and "observed: " in vm[0], vm)
        # 8. `--emit-only` (R17, X-541): the generated crate is written where the build would compile it, and nothing
        # is built: no runtime prebuild, no rustc, no executable, no manifest
        emit_exe = os.path.join(out, "emit-orders")
        code, so, se = run([FORTISC, "build", "--format", "json", "--out", emit_exe, "examples/apps/orders", "--emit-only"])
        recs = [json.loads(l) for l in so.splitlines() if l.startswith("{")]
        emitted = [r for r in recs if r.get("kind") == "emit"]
        ok_crate = (code == 0 and len(emitted) == 1 and emitted[0]["crate"] == gen
                    and os.path.exists(os.path.join(gen, "Cargo.toml"))
                    and os.path.getsize(os.path.join(gen, "src", "main.rs")) > 0
                    and not os.path.exists(emit_exe) and not os.path.exists(emit_exe + ".build.json"))
        expect("`--emit-only` writes a package's generated crate, reports it with an `emit` record, and builds nothing",
               ok_crate, recs or (so + se)[-300:])
        code, so, se = run([FORTISC, "build", "--format", "text", "--out", emit_exe, "examples/apps/orders"])
        m3 = manifest(emit_exe) if code == 0 else {}
        expect("the emitted crate is the crate the build compiles: the full build rewrites none of it and links it",
               code == 0 and m3.get("rewritten") == [] and os.path.exists(emit_exe), m3.get("rewritten", (so + se)[-300:]))
        hello = os.path.join(work, "emit-hello.ft")
        shutil.copy(os.path.join(ROOT, "examples", "01_hello.ft"), hello)
        hello_crate = os.path.join(ROOT, "build", "native-build", "fb_emit_hello")
        shutil.rmtree(hello_crate, ignore_errors=True)
        hello_exe = os.path.join(out, "emit-hello")
        code, so, se = run([FORTISC, "build", "--format", "text", "--out", hello_exe, hello, "--emit-only"])
        expect("`--emit-only` writes a file's generated crate and says so in text too, and builds nothing",
               code == 0 and "emitted the crate for" in so and hello_crate in so
               and os.path.getsize(os.path.join(hello_crate, "src", "main.rs")) > 0
               and not os.path.exists(hello_exe) and not os.path.exists(hello_exe + ".build.json"), (so + se)[-300:])

    expect("network blocked for every build", bool(NET) and subprocess.run(NET + ["sh", "-c", "exec 3<>/dev/tcp/1.1.1.1/80"], capture_output=True).returncode != 0)
    if "--shard" in argv and argv[argv.index("--shard") + 1] not in ("1/2", "2/2"):
        print("build check: --shard takes 1/2 or 2/2")
        return 2
    part = int(argv[argv.index("--shard") + 1][0]) if "--shard" in argv else None
    with_clones = "--no-clones" not in argv and part != 2
    work = tempfile.mkdtemp(prefix="fortis-build-")
    # 1's two clean clones and their compilers are made at once, beside checks 2 to 8 (which build in this checkout),
    # and read in 1's place
    clone_builds = None
    if with_clones:
        import concurrent.futures
        builder = concurrent.futures.ThreadPoolExecutor(max_workers=1)
        clone_builds = builder.submit(clean_clones, [os.path.join(work, "clone-a"), os.path.join(work, "the-second-clone")])
        builder.shutdown(wait=False)
    try:
        out = os.path.join(work, "bin")
        os.makedirs(out)
        if part != 1:
            checkout_checks(work, out)
        # 1. reproducible from clean clones
        if with_clones:
            # a git checkout is cloned at its commit; a plain download (no git) is copied, less its build output
            in_git = subprocess.run(["git", "rev-parse", "--is-inside-work-tree"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() == "true"
            commit = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() if in_git else "(not a git checkout)"
            dirty = subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip() if in_git else ""
            clones = [os.path.join(work, "clone-a"), os.path.join(work, "the-second-clone")]
            built = clone_builds.result()
            fortisc = [os.path.join(c, "compiler", "target", "release", "fortisc") for c in clones]
            expect("each clean clone builds its compiler offline, and the two compilers are identical", all(b[0] == 0 for b in built) and sha(fortisc[0]) == sha(fortisc[1]),
                   [(b[0], round(b[1]), b[2]) for b in built])
            # R1 has no Fortis-level data dispatch yet. Link a host probe against each independently built
            # runtime so this also compares executable bytes with live SQLite C, not just dead-stripped compilers.
            probe = 'fn main() { let path = std::env::args().nth(1).unwrap(); let database = fortis_runtime::data::Database::open(path).unwrap(); let db = database.connect().unwrap(); db.execute("CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT", &[]).unwrap(); db.execute("INSERT INTO items VALUES (1)", &[]).unwrap(); println!("{}", db.query("SELECT id FROM items", &[]).unwrap()[0]); }'
            probes = []
            for c in clones:
                source = os.path.join(c, "build", "data-probe.rs")
                os.makedirs(os.path.dirname(source), exist_ok=True)
                with open(source, "w", encoding="utf-8", newline="") as f:
                    f.write(probe)
                # the clone's own compiler build, as cargo's messages name its libraries (D-2182)
                libs, others = cargo_libraries(built[clones.index(c)][3], "fortis_runtime")
                deps = gathered(others, os.path.join(c, "build", "data-probe-deps"))
                exe = os.path.join(c, "build", "data-probe")
                code, so, se = run(["rustc", "--edition", "2021", "-O", "--remap-path-prefix", f"{c}=/fortis", "--extern", f"fortis_runtime={libs[0] if libs else 'missing'}", "-L", f"dependency={deps}", "--crate-name", "data_probe", source, "-o", exe], cwd=c)
                ran, output, err = run([exe, os.path.join(c,"build","probe.db")], cwd=c) if code == 0 else (code,so,se)
                probes.append((code == 0 and ran == 0 and output.strip() == '{"id":1}', sha(exe) if code == 0 else None, err[-300:]))
            expect("two clean clones link byte-identical data probes with live bundled SQLite and round-trip a row",
                   all(p[0] for p in probes) and probes[0][1] == probes[1][1], probes)
            # one lockfile, written by the first clone's compiler, used by both
            code, so, se = run([fortisc[0], "lock", os.path.join(clones[0], "examples", "apps", "orders")], cwd=clones[0])
            lock = open(os.path.join(clones[0], "examples", "apps", "orders", "fortis.lock"), encoding="utf-8").read() if code == 0 else ""
            shutil.copy(os.path.join(clones[0], "examples", "apps", "orders", "fortis.lock"), os.path.join(clones[1], "examples", "apps", "orders", "fortis.lock")) if code == 0 else None
            exes, mans, outs = [], [], []
            for c, f in zip(clones, fortisc):
                exe = os.path.join(c, "build", "orders")
                code, so, se = run([f, "build", "--format", "text", "--out", exe, "examples/apps/orders"], cwd=c)
                outs.append((code, so + se))
                exes.append(exe)
                mans.append(manifest(exe) if code == 0 else {})
            ok_build = all(o[0] == 0 for o in outs)
            expect("both clones build examples/apps/orders offline from the one lockfile (verified, toolchain included)", ok_build and "compiler" in lock, [o[1][-300:] for o in outs])
            same = ok_build and sha(exes[0]) == sha(exes[1])
            secs = [json.loads(subprocess.run([fortisc[0], "sections", e], capture_output=True, text=True, encoding="utf-8").stdout or "{}") for e in exes] if ok_build else [{}, {}]
            differing = sorted(k for k in set(secs[0]) | set(secs[1]) if secs[0].get(k) != secs[1].get(k))
            nondet = set(mans[0].get("nondeterministic", []))
            strip = lambda m: {k: v for k, v in m.items() if k not in nondet and k != "program"}  # noqa: E731
            expect(f"the two executables are byte-identical ({len(secs[0])} ELF sections compared; differing sections disclosed: {differing or 'none'})", same and not differing, differing)
            expect(f"the manifests agree except their disclosed nondeterministic fields {sorted(nondet)}", ok_build and strip(mans[0]) == strip(mans[1]),
                   sorted(k for k in strip(mans[0]) if strip(mans[0]).get(k) != strip(mans[1]).get(k)))
            rows.append({"check": "clean-clone record", "ok": True, "detail": {"commit": commit, "uncommitted_tracked_changes": bool(dirty), "compiler_build_seconds": [round(b[1], 3) for b in built],
                                                                               "compiler_sha256": [sha(f) for f in fortisc if os.path.exists(f)],
                                                                               "compiler_bytes": [os.path.getsize(f) for f in fortisc if os.path.exists(f)],
                                                                               "binary_sha256": sha(exes[0]) if same else None, "sections": len(secs[0]), "differing_sections": differing}})
    finally:
        shutil.rmtree(work, ignore_errors=True)
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rules": ["PROG-NFR-22", "PROG-CMP-06", "PROG-NFR-07", "PROG-NFR-15", "PROG-ARC-03", "PROG-ARC-05", "PROG-ARC-06", "PLAT-01-03", "PLAT-01-04", "PLAT-01-05"],
                   "network_blocked": bool(NET), "checks": rows}, open(os.path.join(ROOT, "build", "build.json"), "w", encoding="utf-8", newline=""), indent=1)
    n = sum(1 for r in rows if r["check"] != "clean-clone record")
    # the gate keeps only the tail of a step's output, so every failure is repeated last, where the tail shows it
    # (D-2193: Linux ARM64's one failing check of 40 was cut off)
    for r in rows:
        if not r["ok"]:
            print(f"FAIL {r['check']}: {str(r.get('detail', ''))[:600]}")
    print(f"\n{n} checks, {sum(r['ok'] for r in rows if r['check'] != 'clean-clone record')} pass")
    print("build check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
