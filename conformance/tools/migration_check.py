"""Capture release formatter migrations and compare both versions on all three backends.

--migrate writes the selected sources and a portable snapshot of each changed input; --documents does the same for
the documentation's examples. --select REGEX limits both to the sources whose text matches REGEX, for a release whose
migration is one rewrite (v0.8's is the `Decimal.add` family, X-1180), so that sources the rewrite does not reach keep
their layout. The full release gate replays those snapshots, including package context, without git history.
Every subprocess has a deadline. A timeout, crash or missing execution fails the check.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))
import docset_check as docset
import lexer

FORTISC = ROOT / "compiler/target/release/fortisc"
MANIFEST = ROOT / "conformance/migrations/v0.8.json"
# v0.x packages that `fortisc migrate` moves to edition 1, on copies (LR 4.8; X-1246)
EDITION_CORPUS = ROOT / "conformance/migrations/v1.0"
SOURCE_ROOTS = ("conformance/programs", "conformance/packages", "conformance/doc-packages",
                "conformance/testing", "conformance/di/packages", "conformance/api",
                "conformance/lock", "conformance/build", "conformance/features",
                "tests/fixtures/pilot", "examples", "acceptance", "library", "benchmarks")
PRESERVED_FILES = {
    # This exported main is deliberately invalid in a consumer, even though its own package runs (D-821).
    "conformance/packages/caps.minter/src/lib.ft",
    # The Legacy/Modern pair exists to compare legacy and current conversion identities.
    "conformance/packages/exec.conversion.derive.identity/src/app.ft",
}

# These benchmarks were sized for native timing, not the definitional interpreter.
# The same declared workload is used on both versions and all backends. Native timing workloads
# are also compared separately; a bounded run is never reported as a full-size interpreter run.
BENCHMARK_WORKLOADS = {
    "fib": {"36": "12"}, "loops": {"500_000_000": "101"},
    "lists": {"20_000_000": "40"}, "maps": {"10_000_000": "101"},
    "objects": {"200_000_000": "101"}, "strings": {"2_000_000": "40", "2000000": "40"},
    "sort": {"4_000_000": "40", "2000000": "20", "3999999": "39"},
}


# The step-budget fixtures run tests that never end until the budget does; at the default budget of five million
# steps one interpreter run takes many minutes. Both versions, on every backend, run with this smaller allowance, as
# tests/cases/testing/step_budget.json runs them; the comparison is between versions, not against the default.
BUDGET_STEPS = "5000"


def step_allowance(target):
    """The test step allowance a target's runs are given: BUDGET_STEPS for the step-budget fixtures, else none."""
    return {"FORTIS_TEST_STEPS": BUDGET_STEPS} if re.match(r"conformance/testing/budget[a-z_]*\.ft$", target) else {}


def workload_source(path, source):
    replacements = BENCHMARK_WORKLOADS.get(Path(path).stem, {}) if path.startswith("benchmarks/fortis/") else {}
    for before, after in replacements.items():
        source = re.sub(r"\b" + before + r"\b", after, source)
    return source


def preserve(path, source):
    if path.startswith("conformance/fmt/") or path in PRESERVED_FILES:
        return True
    # B5's verified reproductions keep the exact programs that were verified, as v0.2's migration decided (d2097505)
    if re.match(r"conformance/programs/(?:exec_)?b5_", path):
        return True
    # a mutant's ID names its line and column, which compiler/crates/fortisc/tests/mutants.rs pins
    if path.startswith("conformance/testing/mutants/"):
        return True
    comments = "\n".join(line for line in source.splitlines() if line.lstrip().startswith("//"))
    return bool(re.search(r"(?i)(?:old(?:er)?[ -]form|legacy|retired|still accepted|stay accepted|backward.compatib|compatibility:)", comments))


def command(args, cwd=ROOT, env=None, seconds=120):
    return subprocess.run([str(a) for a in args], cwd=cwd, env=env, capture_output=True,
                          text=True, timeout=seconds, encoding="utf-8")


def pack_manifest(manifest):
    sources, cases = {}, []
    for case in manifest["cases"]:
        files = {}
        for path, pair in case["files"].items():
            key = hashlib.sha256(json.dumps(pair, sort_keys=True).encode()).hexdigest()
            sources[key] = pair
            files[path] = key
        cases.append(dict(case, files=files))
    return dict(manifest, schema=2, sources=sources, cases=cases)


def unpack_manifest(manifest):
    if manifest["schema"] == 1:
        return manifest
    sources = manifest["sources"]
    return {**{k: v for k, v in manifest.items() if k != "sources"}, "schema": 1,
            "cases": [dict(c, files={p: sources[key] for p, key in c["files"].items()}) for c in manifest["cases"]]}


def save_manifest(manifest):
    MANIFEST.parent.mkdir(parents=True, exist_ok=True)
    MANIFEST.write_text(json.dumps(pack_manifest(manifest), indent=1) + "\n", encoding="utf-8", newline="")


def runtime_record(record):
    """Keep semantic data. Source positions and replay paths change when source is rewritten."""
    evidence = {k: v for k, v in (record.get("evidence") or {}).items()
                if k not in {"file", "line", "column", "span", "source"}}
    if record.get("kind") == "test-result":
        return {**{k: record.get(k) for k in ("kind", "test", "case", "status")},
                "values": evidence}
    if record.get("kind") == "property-failure":
        return {**{k: v for k, v in record.items() if k not in {"evidence", "replay"}}, "evidence": evidence}
    if record.get("kind") == "test-summary":
        return {k: record.get(k) for k in ("kind", "passed", "failed", "skipped")}
    kept = {k: v for k, v in record.items() if k not in
            {"file", "line", "column", "span", "source", "replay", "duration_ms", "elapsed_ms", "backend"}}
    if isinstance(kept.get("origin"), dict):
        # a failure's origin line moves with the rewritten source; its function and module do not (D-57.3)
        kept["origin"] = {k: v for k, v in kept["origin"].items() if k != "line"}
    return kept


def observation(backend, code, out, err, tests):
    recs = []
    streams = []
    for index, stream in enumerate((out, err)):
        if index == 0 and not tests:
            streams.append(stream)
            continue
        plain = []
        for line in stream.splitlines(keepends=True):
            raw = line.removeprefix("record: ").removeprefix("failure-record: ")
            if raw.startswith("{"):
                rec = json.loads(raw)
                if rec.get("kind") in ("test-result", "test-summary", "property-failure", "runtime-failure", "runtime-defect", "defect", "log"):
                    recs.append(runtime_record(rec))
                    continue
            plain.append(line)
        streams.append("".join(plain))
    if any(word in out + err for word in ("observed: refused", "observed: unbuilt", "observed: unlowered", "observed: run-error")):
        raise ValueError("backend did not execute: " + (out + err)[-1500:])
    if code not in (0, 1, 2, 3):                 # a program's own statuses, on every backend (D-59.2)
        raise ValueError(f"unexpected process exit {code}: {(out + err)[-1500:]}")
    if tests and not any(r.get("kind") == "test-result" for r in recs):
        raise ValueError("test invocation produced no test results: " + (out + err)[-1500:])
    # Native tests run the generated executable directly too: no conformance wrapper can flatten
    # newlines, hide the real exit or discard a test's own output. Positions live only in records.
    return {"exit": code, "stdout": streams[0], "stderr": streams[1], "records": recs}


def source_modes(source):
    """(runs main, has tests). A module that declares an `application` head serves until a signal (Platform 2.3),
    so its `main` is not run here: serve.json and service_check.py judge what it answers. Its tests still run."""
    tokens = [t for t in lexer.lex(source) if t.kind not in ("NL", "NEWLINE", "EOF")]
    depth, main, tests, serves = 0, False, False, False
    for i, token in enumerate(tokens):
        if depth == 0 and token.text == "func" and i + 1 < len(tokens) and tokens[i + 1].text == "main":
            main = True
        if depth == 0 and token.text == "application" and i + 1 < len(tokens) and tokens[i + 1].kind == "UPPER":
            serves = True
        if token.text in ("test", "property") and i + 1 < len(tokens) and tokens[i + 1].kind == "STR":
            tests = True
        if token.text == "{":
            depth += 1
        elif token.text == "}":
            depth -= 1
    return main and not serves, tests


def package_of(path, files):
    for parent in Path(path).parents:
        if str(parent) == ".":
            break
        if (parent / "project.yaml").as_posix() in files and "src" in Path(path).relative_to(parent).parts:   # `/` paths (D-2200)
            return parent.as_posix()
    return None


def selected(source, select):
    """Whether a release's migration reaches `source`: every source when `select` is None, else those it matches."""
    return select is None or bool(select.search(source))


def capture(jobs, select=None):
    paths = command(["git", "ls-files", "-z"]).stdout.split("\0")
    files = {p: (ROOT / p).read_text(encoding="utf-8") for p in paths if p and
             any(p == d or p.startswith(d + "/") for d in SOURCE_ROOTS) and
             (ROOT / p).is_file() and not p.endswith(".png")}
    previous = unpack_manifest(json.loads(MANIFEST.read_text(encoding="utf-8"))) if MANIFEST.exists() else None
    if previous:
        for case in previous["cases"]:
            if "#" not in case["id"]:
                for p in case["changed"]:
                    files[p] = case["files"][p]["before"]
                    (ROOT / p).write_text(files[p], encoding="utf-8", newline="")
    sources = [p for p in files if p.endswith(".ft") and selected(files[p], select)]
    changes, skipped, refused = {}, [], []
    def one(path):
        if preserve(path, files[path]):
            return path, None, "compatibility"
        result = command([FORTISC, "fmt", ROOT / path])
        if result.returncode:
            return path, None, result.stderr or result.stdout
        return path, result.stdout, None
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        for i, (path, after, reason) in enumerate(pool.map(one, sources), 1):
            if reason == "compatibility":
                skipped.append(path)
            elif reason:
                refused.append({"path": path, "reason": reason.replace(str(ROOT), "<root>")})
            elif after != files[path]:
                changes[path] = {"before": files[path], "after": after}
            if i % 100 == 0:
                print(f"formatted {i}/{len(sources)}; changed {len(changes)}", flush=True)
    # Package members run together, with dependency sources kept in context.
    groups = {}
    for path in changes:
        package = package_of(path, files)
        target = package or path
        groups.setdefault(target, []).append(path)
    cases = []
    for target, changed in sorted(groups.items()):
        if target.endswith(".ft"):
            context = {target: changes[target]}
        else:
            # Sibling packages can be dependencies; keep their original manifests and sources too.
            parent = str(Path(target).parent) + "/"
            context = {p: changes.get(p, {"before": s, "after": s}) for p, s in files.items()
                       if p.startswith(parent) and not p.endswith(("results.json", "run-log.json"))}
        cases.append({"id": target, "target": target, "changed": changed, "files": context})
    for path, pair in changes.items():
        (ROOT / path).write_text(pair["after"], encoding="utf-8", newline="")
    if previous:
        cases.extend(c for c in previous["cases"] if "#" in c["id"])
    result = {"schema": 1, "base": previous["base"] if previous else command(["git", "rev-parse", "HEAD"]).stdout.strip(),
              "scanned": len(sources), "preserved": skipped, "refused": refused, "cases": cases}
    if select is not None:
        result["select"] = select.pattern
    save_manifest(result)
    print(f"migrated {len(changes)} files in {len(cases)} targets; preserved {len(skipped)}; refused {len(refused)}", flush=True)
    return result


def capture_documents(jobs, select=None):
    """Use the documentation harness's own package grouping and fence inventory."""
    pages = [p for p in docset.doc_pages() if not p.endswith(("/library.md", "/known-limitations.md"))]
    fixtures, problems = docset.collect(pages)
    if problems:
        raise ValueError(problems)
    manifest = unpack_manifest(json.loads(MANIFEST.read_text(encoding="utf-8")))
    old_pages = {page: (ROOT / page).read_text(encoding="utf-8") for page in pages}
    replacements, cases, refusals = {}, [], []
    with tempfile.TemporaryDirectory(prefix="fortis-migration-docs-") as temporary:
        directory = Path(temporary)
        contexts = {}
        targets = []
        for fx in fixtures:
            if fx["verdict"] == "illustrative" or not selected(fx.get("src", "") + "".join(fx.get("files", {}).values()), select):
                continue
            prefix = "documentation/" + docset.slug(fx["page"]) + "/"
            if "package" in fx:
                mapping = {prefix + name: source for name, source in fx["files"].items()}
                mapping[prefix + fx["package"] + "/project.yaml"] = fx["manifest"]
                target = prefix + fx["package"]
            else:
                target = prefix + "example_" + fx["id"].rsplit("#", 1)[1] + ".ft"
                mapping = {target: fx["src"]}
            contexts.setdefault(prefix, {}).update(mapping)
            targets.append((fx, prefix, target, mapping))
            for name, source in mapping.items():
                path = directory / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(source, encoding="utf-8", newline="")
        for fx, prefix, target, mapping in targets:
            changed = {}
            for name, source in mapping.items():
                if not name.endswith(".ft") or preserve(fx["page"], source):
                    continue
                result = command([FORTISC, "fmt", directory / name])
                if result.returncode:
                    refusals.append({"path": fx["id"], "reason": result.stderr.replace(str(directory), "<documents>")})
                    continue
                if result.stdout != source:
                    changed[name] = result.stdout
                    replacements.setdefault(fx["page"], []).append((source, result.stdout))
            if changed:
                context = contexts[prefix] if "package" in fx else mapping
                cases.append({"id": fx["id"], "target": target, "changed": [fx["id"]],
                              "files": {name: {"before": source, "after": changed.get(name, source)}
                                        for name, source in context.items()}})
    for page, pairs in replacements.items():
        text = old_pages[page]
        for before, after in pairs:
            if before not in text:
                raise ValueError(f"cannot locate exact fenced source in {page}")
            text = text.replace(before, after, 1)
        (ROOT / page).write_text(text, encoding="utf-8", newline="")
    manifest["cases"].extend(cases)
    manifest["document_refusals"] = refusals
    save_manifest(manifest)
    print(f"migrated {len(cases)} documentation examples in {len(replacements)} pages; refused {len(refusals)}")


def install_tree(root, case, version, full_workload=False):
    # .cargo: cargo in the root resolves against compiler/vendor, as in the tree, and leaves compiler/Cargo.lock alone
    # (D-2264)
    for name in ("checker", "interpreter", "reference", "compiler", ".cargo"):
        (root / name).symlink_to(ROOT / name, target_is_directory=True)
    if any(path.startswith("library/") for path in case["files"]):
        shutil.copytree(ROOT / "library", root / "library")
    else:
        (root / "library").symlink_to(ROOT / "library", target_is_directory=True)
    (root / "conformance").mkdir()
    (root / "conformance/tools").symlink_to(HERE, target_is_directory=True)
    (root / "conformance/generated").symlink_to(ROOT / "conformance/generated", target_is_directory=True)
    (root / "bin").mkdir()
    shutil.copy2(ROOT / "bin/fortis", root / "bin/fortis")
    for path, pair in case["files"].items():
        destination = root / path
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(pair[version] if full_workload else workload_source(path, pair[version]), encoding="utf-8", newline="")
    return root / case["target"]


def normalise_root(text, root):
    """Keep source identity while removing either spelling of an isolated run's root."""
    # either separator: a record names its file with `/` on every host (D-2200), a host's own path with its own
    text = text.replace(str(root), "<root>").replace(root.as_posix(), "<root>")
    try:
        relative = root.relative_to(ROOT)
    except ValueError:
        return text
    return text.replace(str(relative), "<root>").replace(relative.as_posix(), "<root>")


def observe_version(case, root, version, full_native):
    root.mkdir()
    target = install_tree(root, case, version, full_native)
    # the isolated roots share the runtime crates they would each compile alike (D-2263)
    env = dict(os.environ, FORTIS_ROOT=str(root), FORTIS_TELEMETRY="permit-all", FORTIS_RUNTIME_STORE=str(ROOT / "build/runtime-store"),
               **step_allowance(case["target"]))
    if case["target"].startswith("acceptance/"):
        env["FORTIS_DEV_ROOT"] = str(target / "data")
    checks = []
    for tool in ([sys.executable, "-I", root / "bin/fortis"], [FORTISC]):
        # The definitional checker takes about 30 s on the pilot locally and several times that on a loaded CI
        # runner, so a check gets the deadline a native build gets.
        checked = command([*tool, "check", "--format", "json", target], env=env, seconds=240)
        records = [json.loads(line) for line in checked.stdout.splitlines() if line.startswith("{")]
        if checked.returncode not in (0, 1):
            raise ValueError(f"checker exit {checked.returncode}: {checked.stderr[-1000:]}")
        checks.append({"exit": checked.returncode, "codes": sorted(set(r["code"] for r in records if r.get("severity") != "warning"))})
    if checks[0] != checks[1]:
        raise ValueError(f"checker disagreement: {checks}")
    result = {"checks": checks}
    if any(c["exit"] for c in checks):
        return result, "rejected"
    source = "\n".join(p[version] for name, p in case["files"].items() if name.endswith(".ft") and
                        (name == case["target"] or name.startswith(case["target"] + "/src/")))
    main, tests = source_modes(source)
    main = main and case.get("run_main", True)
    tests = tests and case.get("run_tests", True)
    test_target = root / case.get("test_target", case["target"])
    kind = "executed" if main or tests else "declarations"
    for backend in (("native",) if full_native else ("interpreter", "vm", "native")):
        runs = {}
        if main:
            if backend == "interpreter":
                args = [sys.executable, "-I", root / "bin/fortis", "run", "--format", "json", target]
            elif backend == "vm":
                args = [FORTISC, "vm", "--stdout", target]
            else:
                exe = root / "program"
                built = command([FORTISC, "build", "--format", "json", "--out", exe, target], env=env, seconds=240)
                if built.returncode or not exe.exists():
                    raise ValueError("native build refused: " + (built.stdout + built.stderr)[-1600:])
                args = [exe]
            # Package entry preparation loads the same graph as a package test invocation.
            seconds = 900 if backend == "interpreter" and not case["target"].endswith(".ft") else 180
            ran = command(args, env=env, cwd=root, seconds=seconds)
            runs["main"] = observation(backend, ran.returncode, normalise_root(ran.stdout, root),
                                       normalise_root(ran.stderr, root), False)
        if tests:
            if backend == "interpreter":
                args = [sys.executable, "-I", root / "bin/fortis", "test", "--format", "json", test_target]
            elif backend == "vm":
                args = [FORTISC, "test", "--format", "json", test_target]
            else:
                args = [FORTISC, "native", test_target, "--tests"]
                built = command(args, env=env, cwd=root, seconds=240)
                observation(backend, built.returncode, built.stdout, built.stderr, True)
                binaries = [p for p in (root / "build/native-prod/target/release").glob("fx_*")
                            if p.is_file() and os.access(p, os.X_OK)]
                if len(binaries) != 1:
                    raise ValueError(f"expected one native test executable, found {binaries}")
                args = [binaries[0]]
                env["FORTIS_TEST_SOURCE"] = str(test_target)
            ran = command(args, env=env, cwd=root, seconds=900 if backend == "interpreter" else 240)
            runs["tests"] = observation(backend, ran.returncode, normalise_root(ran.stdout, root),
                                        normalise_root(ran.stderr, root), True)
        result[backend] = runs
    return result, kind


def check_case(case, full_native=False):
    row = {"id": case["id"], "changed": case["changed"], "ok": False}
    if case["id"].startswith("benchmarks/fortis/"):
        row["workload"] = "full native workload" if full_native else BENCHMARK_WORKLOADS[Path(case["id"]).stem]
    try:
        with tempfile.TemporaryDirectory(prefix="fortis-migration-") as temp:
            # Isolated roots and native build directories make the two runs independent.
            with ThreadPoolExecutor(max_workers=2) as pool:
                futures = [pool.submit(observe_version, case, Path(temp) / version, version, full_native)
                           for version in ("before", "after")]
                (before, before_kind), (after, after_kind) = [f.result() for f in futures]
            row.update(before=before, after=after, kind=before_kind,
                       ok=before == after and before_kind == after_kind)
    except (subprocess.TimeoutExpired, ValueError, OSError) as error:
        row["error"] = str(error)
    return row


def edition_packages():
    """The packages of the v1.0 migration corpus, by name."""
    if not EDITION_CORPUS.is_dir():
        return []
    return sorted(p.name for p in EDITION_CORPUS.iterdir() if (p / "project.yaml").is_file())


def check_edition(name):
    """`fortisc migrate` on a copy of one corpus package, checking, testing and building it before and after on every
    backend (LR 4.8; X-1246). A package that states no edition must migrate to edition 1 and then have nothing left to
    do; a package that states edition 1 must have nothing to do."""
    row = {"id": f"edition:{name}", "changed": [], "ok": False}
    try:
        with tempfile.TemporaryDirectory(prefix="fortis-migration-edition-") as temp:
            copy = Path(temp) / f"edition_corpus_{name}"
            shutil.copytree(EDITION_CORPUS / name, copy)
            stated = any(line.startswith("edition:") for line in (copy / "project.yaml").read_text(encoding="utf-8").splitlines())
            done = command([FORTISC, "migrate", copy, "--backends", "interpreter,vm,native"], seconds=3600)
            lines = done.stdout.replace(str(copy), name).splitlines()
            row.update(kind="nothing to do" if stated else "migrated", lines=lines)
            if stated:
                ok = done.returncode == 0 and lines == [f"{name}: edition 1 is the latest; nothing to do"]
            else:
                again = command([FORTISC, "migrate", copy], seconds=600)
                ok = (done.returncode == 0 and lines[-1:] == [f"{name}: migrated to edition 1"]
                      and "edition: 1" in (copy / "project.yaml").read_text(encoding="utf-8").splitlines()
                      and again.returncode == 0 and again.stdout.endswith("edition 1 is the latest; nothing to do\n"))
                row["changed"] = [line.strip().split(":", 1)[0] for line in lines if line.startswith("  ") and ": " in line
                                  and not line.strip().startswith(("before:", "after:"))]
            row["ok"] = ok
            if not ok:
                row["error"] = (done.stdout + done.stderr)[-1500:].replace(str(copy), name)
    except (subprocess.TimeoutExpired, OSError) as error:
        row["error"] = str(error)
    return row


def ordered_cases(cases):
    # Start large packages while other workers run the small fixtures, rather than leaving a whole
    # interpreter suite at the end of the gate. Dependencies shared by siblings are not extra work.
    return sorted(cases, key=lambda c: sum(len(pair["before"]) for path, pair in c["files"].items()
                                          if path == c["target"] or path.startswith(c["target"] + "/src/")),
                  reverse=True)


def default_workers(cores):
    # Each comparison runs its two versions concurrently.
    return min(4, max(1, (cores or 2) // 2))


def execution_parts(cases):
    """Split package test modules, retaining the complete package in every part."""
    parts = []
    for case in cases:
        modules = sorted(path for path, pair in case["files"].items()
                         if path.startswith(case["target"] + "/src/") and path.endswith(".ft")
                         and any(source_modes(pair[version])[1] for version in ("before", "after")))
        if len(modules) <= 1:
            parts.append(case)
            continue
        parts.append(dict(case, id=case["id"] + "#main", run_tests=False))
        parts.extend(dict(case, id=case["id"] + "#tests:" + path,
                          run_main=False, test_target=path) for path in modules)
    return parts


def shard_cases(cases, part, count):
    """Assign every execution part once, independently of manifest ordering."""
    if not 1 <= part <= count:
        raise ValueError("shard must be I/N with 1 <= I <= N")
    def weight(case):
        target = case.get("test_target", case["target"])
        return 1000 + sum(len(pair["before"]) for path, pair in case["files"].items()
                          if path == target or path.startswith(target + "/src/"))
    bins, loads = [[] for _ in range(count)], [0] * count
    for case in sorted(execution_parts(cases), key=lambda c: (-weight(c), c["id"])):
        slot = min(range(count), key=lambda i: (loads[i], i))
        bins[slot].append(case)
        loads[slot] += weight(case)
    return bins[part - 1]


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--migrate", action="store_true")
    parser.add_argument("--documents", action="store_true")
    parser.add_argument("--select", type=re.compile, help="migrate only the sources and examples whose text matches this regular expression")
    parser.add_argument("--jobs", type=int, default=default_workers(os.cpu_count()))
    parser.add_argument("--json")
    parser.add_argument("--shard", help="I/N: compare one partition of the complete snapshot")
    parser.add_argument("--only")
    parser.add_argument("--full-native-benchmarks", action="store_true")
    args = parser.parse_args(argv)
    if args.documents:
        capture_documents(args.jobs, args.select)
        return 0
    if args.migrate:
        capture(args.jobs, args.select)
        return 0
    manifest = unpack_manifest(json.loads(MANIFEST.read_text(encoding="utf-8")))
    cases = [c for c in manifest["cases"] if not args.only or args.only in c["id"]]
    editions = [] if args.full_native_benchmarks else [n for n in edition_packages() if not args.only or args.only in f"edition:{n}"]
    if args.full_native_benchmarks:
        cases = [c for c in cases if c["id"].startswith("benchmarks/fortis/")]
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    snapshot = len(execution_parts(cases)) + len(editions)
    if args.shard:
        try:
            part, count = map(int, args.shard.split("/"))
            cases = shard_cases(cases, part, count)
        except ValueError as error:
            parser.error(str(error))
        editions = [n for i, n in enumerate(editions) if i % count == part - 1]
        report = args.json or f"build/migration-{part}of{count}.json"
    else:
        cases = ordered_cases(cases)
        report = args.json or "build/migration.json"
    rows = []
    total = len(cases) + len(editions)
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        futures = [pool.submit(check_edition, name) for name in editions]
        futures += [pool.submit(check_case, case, args.full_native_benchmarks) for case in cases]
        for future in as_completed(futures):
            row = future.result()
            rows.append(row)
            print(f"{len(rows)}/{total} {'PASS' if row['ok'] else 'FAIL'} {row['id']}: {row.get('error', row.get('kind', ''))}", flush=True)
            path = ROOT / report
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps({"ok": all(r["ok"] for r in rows), "complete": len(rows) == total, "rows": rows}, indent=1) + "\n", encoding="utf-8", newline="")
    # The gate keeps only the tail of a step's output, so repeat every failure last, where the tail shows it.
    for row in rows:
        if not row["ok"]:
            why = row.get("error") or f"before {row.get('before')!r:.300} after {row.get('after')!r:.300}"
            print(f"FAIL {row['id']}: {why}", flush=True)
    if not rows and args.shard and snapshot:
        # A snapshot of fewer parts than shards leaves some shards none: every part is still compared, once, in the
        # shard shard_cases gives it, so an empty shard is not a run that compared nothing (D-2189)
        print(f"shard {args.shard}: no parts here; the snapshot's {snapshot} parts are compared in the other shards")
        return 0
    return 0 if rows and all(r["ok"] for r in rows) else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    raise SystemExit(main())
