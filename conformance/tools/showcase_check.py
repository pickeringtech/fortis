"""Run each pinned release showcase, including its tests, on all three backends.

Ordinary examples are inspected by ir/view/fmt checks; this release fixture also needs behavioural evidence.
Reuse docset's two-checker, output and test judgements, without its quick-tier backend reduction or known list.
A .stdout file pins each program's output. The v0.1 guide must contain exactly the same complete program.
A showcase package (a directory with `project.yaml`, from v0.3.0's service) is checked by both checkers, its tests
run on every backend, and service_check.py serves the v0.3.0 service on every backend (the release check's v0.3
items 2 to 5; X-910). A package's own check.py (v0.7.0's quotes, v0.8.0's ledger) runs its main on every backend and
compares what it prints with the package's pinned .stdout. v1.0.0's prices check.py also migrates a copy of its v0.x
form with `fortis migrate` and requires the edition 1 package byte for byte, and requires the native fan-out to
overlap.

Every program and package is judged on its own, so they are judged at once (`--jobs N`, or the gate's FORTIS_JOBS;
conformance/tools/parallel.py), each row printed and reported in order.
"""
from __future__ import annotations

import json
import os
import re
import shutil
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import docset_check as docset  # noqa: E402
import service_check as service  # noqa: E402
import data_service_check as data_service  # noqa: E402
import otlp_check as otlp  # noqa: E402
import hostcmd  # noqa: E402
import parallel  # noqa: E402

ROOT = HERE.parent.parent


def guide_copies(package: Path, page: Path, name: str) -> list:
    """The differences between a showcase package and the guide page that shows it whole: each `.ft` file is one
    `fortis` block, its marker and `// file: NAME/PATH` lines followed by the file's text, and the manifest one `yaml`
    block after `# file: NAME/project.yaml`. Returns the problems, none when the page shows the package exactly."""
    blocks = docset.fences(page.read_text(encoding="utf-8"))
    shown = {}
    for b in blocks:
        lines = b["lines"]
        if b["lang"] == "fortis" and len(lines) > 1 and lines[1].startswith(f"// file: {name}/"):
            shown.setdefault(lines[1][len(f"// file: {name}/"):], []).append("\n".join(lines[2:]) + "\n")
        elif b["lang"] == "yaml" and lines and lines[0] == f"# file: {name}/project.yaml":
            shown.setdefault("project.yaml", []).append("\n".join(lines[1:]) + "\n")
    files = sorted(p.relative_to(package).as_posix() for p in package.rglob("*.ft")) + ["project.yaml"]
    problems = [f"{f} is shown {len(shown.get(f, []))} times" for f in files if len(shown.get(f, [])) != 1]
    problems += [f"{f} differs from the package's" for f in files
                 if len(shown.get(f, [])) == 1 and shown[f][0] != (package / f).read_text(encoding="utf-8")]
    problems += [f"{f} is shown but is not in the package" for f in sorted(set(shown) - set(files))]
    return problems


def judge_package(package: Path) -> dict:
    """A showcase package (from v0.3.0, a service with `project.yaml`, `src/` and `tests/`): both checkers find no
    error and agree on warnings, its tests pass on every backend, and service_check.py serves it on every backend."""
    relative = package.relative_to(ROOT).as_posix()
    checks = []
    found = {}
    for tool, cmd in (("reference", [sys.executable, "-I", docset.FORTIS, "check", relative, "--format", "json"]),
                      ("fortisc", [docset.FORTISC, "check", "--format", "json", relative])):
        code, out, err = docset.run(cmd)
        recs, _ = docset.records(out)
        errors = [r for r in recs if r.get("severity") != "warning"]
        found[tool] = sorted((r.get("code"), r.get("file"), r.get("line")) for r in recs if r.get("severity") == "warning")
        checks.append(("checker", f"the {tool} checker reports no errors", code == 0 and not errors, f"exit {code}: {(out + err)[-300:]}"))
    checks.append(("checker", "the checkers agree on warnings", found["reference"] == found["fortisc"], str(found)))
    for b in docset.BACKENDS:
        ok, detail, _ = docset.run_tests(b, relative, package.name)
        checks.append((b, "every test passes", ok, detail))
    if package.name == service.SERVICE.name:
        shown = guide_copies(package, ROOT / "docs/guide/web-service.md", "showcase.orders")
        checks.append(("docs", "the web-service guide shows every file of the package exactly", not shown, "; ".join(shown)))
        served = json.loads((package / "checks.json").read_text(encoding="utf-8"))
        for b in service.BACKENDS:
            got = service.judge(b, served)
            checks.append((b, "the service answers as the release check requires", not got, "; ".join(got[:5])))
    if package.name == "v0.7.0-quotes":
        expected = (package / "quotes.stdout").read_text(encoding="utf-8")
        for b in service.BACKENDS:
            code, out, err = docset.run([*hostcmd.deadline("25m"), sys.executable, "-I", str(package / "check.py"), "--backend", b], timeout=1510)
            checks.append((b, "quotes fan-out, deadline and request count match the pinned transcript",
                           code == 0 and out == expected, f"exit {code}: {out} {err}"))
    if package.parent.name == "v0.9.0-checkout":
        # both versions, main on every backend, and every output the guide shows (its check.py; X-1220)
        code, out, err = docset.run([*hostcmd.deadline("25m"), sys.executable, "-I", str(package.parent / "check.py")], timeout=1510)
        checks.append(("docs", "the checkout showcase's check.py passes: both versions, main on every backend, the guide's outputs",
                       code == 0, f"exit {code}: {(out + err)[-1500:]}"))
    if package.parent.name == "v1.0.0-prices":
        # the migration from before/, main on every backend, and the native overlap (its check.py; X-1261)
        code, out, err = docset.run([*hostcmd.deadline("40m"), sys.executable, "-I", str(package.parent / "check.py")], timeout=2410)
        checks.append(("docs", "the prices showcase's check.py passes: migrate gives prices/, main on every backend, the native overlap",
                       code == 0, f"exit {code}: {(out + err)[-1500:]}"))
    if package.name == "v0.8.0-ledger":
        expected = (package / "ledger.stdout").read_text(encoding="utf-8")
        for b in docset.BACKENDS:
            code, out, err = docset.run([*hostcmd.deadline("25m"), sys.executable, "-I", str(package / "check.py"), "--backend", b], timeout=1510)
            checks.append((b, "the ledger prints its pinned balances and projection", code == 0 and out == expected,
                           f"exit {code}: {out} {err}"))
    if package.name == "v0.5.0-shop":
        for b in service.BACKENDS:
            got = shop_tracing(package, b)
            checks.append((b, "sign-in exports server/database spans without passwords or session cookies", not got, "; ".join(got)))
    if package.name in ("v0.4.0-shop", "v0.5.0-shop"):
        if package.name == "v0.4.0-shop":
            shown = guide_copies(package, ROOT / "docs/guide/web-apps.md", "showcase.shop")
            checks.append(("docs", "the web-apps guide shows every source file of the shop exactly", not shown, "; ".join(shown)))
        # The stock/restart harness is JSON-specific. The shop's browser flow is exercised by the
        # ordinary package tests above on all three backends, including in the quick tier.
        migration = (package / "migrations/0001_orders_by_owner.sql").read_text(encoding="utf-8")
        test_source = (package / "tests/browser.ft").read_text(encoding="utf-8")
        checks.append(("docs", "the isolated test applies the committed migration's exact bytes",
                       json.dumps(migration, ensure_ascii=False) in test_source, "migration differs from the test's SQL literal"))
    if package.name == data_service.SERVICE.name:
        served = json.loads((package / "checks.json").read_text(encoding="utf-8"))
        for b in data_service.BACKENDS:
            got = data_service.judge(b, served)
            checks.append((b, "the persistent service meets the data release check", not got, "; ".join(got[:5])))
    return docset.finish({"id": relative, "page": relative, "line": 1, "verdict": "accept", "backends": {}}, checks)


def showcase_packages(root: Path) -> list[Path]:
    """Service packages, the two-package console showcase, the v0.9 checkout package and the v1.0 prices package,
    once each."""
    return sorted([p.parent for p in root.glob("*/project.yaml")] +
                  [p.parent.parent for p in root.glob("v0.6.0-orders/orders/project.yaml")] +
                  [p.parent for p in root.glob("v0.9.0-checkout/checkout/project.yaml")] +
                  [p.parent for p in root.glob("v1.0.0-prices/prices/project.yaml")])


def judge_orders(example: Path) -> dict:
    """Exercise a fresh copy: lock parity, both checks/views, and three real runs and test suites.

    Compiler pins identify a build, so regenerate only the copy's lock for this toolchain (X-1090).
    The committed lock remains the example of the writing command, never rewritten by the gate.
    """
    relative = example.relative_to(ROOT).as_posix()
    checks = []
    expected = (example / "orders.stdout").read_text(encoding="utf-8")
    view = (example / "architecture.txt").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="fortis-orders-") as temporary:
        work = Path(temporary)
        shutil.copytree(example, work / "example")
        package = str(work / "example/orders")
        lock = Path(package) / "fortis.lock"
        committed = lock.read_text(encoding="utf-8").splitlines()
        pins = []
        for tool in (docset.FORTIS, docset.FORTISC):
            for flags in ([], ["--check"]):
                code, out, err = docset.run([*hostcmd.command(tool), "lock", package, *flags])
                checks.append(("lock", f"{Path(tool).name} lock {flags}", code == 0, out + err))
            pins.append(lock.read_bytes())
            code, out, err = docset.run([*hostcmd.command(tool), "check", package, "--format", "json"])
            checks.append(("checker", f"{Path(tool).name} accepts orders", code == 0, out + err))
            code, out, err = docset.run([*hostcmd.command(tool), "view", "--architecture", package])
            checks.append(("view", f"{Path(tool).name} architecture matches", code == 0 and out == view, out + err))
        checks.append(("lock", "both writers produce identical bytes", pins[0] == pins[1], "lockfile bytes differ"))
        tool_pins = ("compiler:", "stdlib:", "rust:")
        checks.append(("lock", "committed dependency pins still match",
                       [line for line in committed if not line.startswith(tool_pins)] ==
                       [line for line in pins[0].decode().splitlines() if not line.startswith(tool_pins)],
                       "dependency pins differ from the committed lockfile"))
        for backend in docset.BACKENDS:
            for target in (package, str(work / "example/pricing@1.0.0")):
                ok, detail, _ = docset.run_tests(backend, target, "orders")
                checks.append((backend, f"{Path(target).name} tests pass", ok, detail))
            if backend == "interpreter":
                command = [*hostcmd.command(docset.FORTIS), "run", package]
            elif backend == "vm":
                command = [docset.FORTISC, "vm", package, "--stdout"]
            else:
                executable = str(work / hostcmd.executable("orders-bin"))  # by the host's executable name: Windows runs no name without .exe (D-2218)
                code, out, err = docset.run([*hostcmd.command(docset.FORTIS), "build", package, "--out", executable])
                checks.append((backend, "native build succeeds", code == 0, out + err))
                if code:
                    continue
                command = [executable]
            code, out, err = docset.run(command, cwd=work, env={"FORTIS_DEV_ROOT": str(work)})
            checks.append((backend, "main exits 0 with pinned stdout", code == 0 and out == expected,
                           f"exit {code}; stdout {out!r}; stderr {err}"))
    return docset.finish({"id": relative, "page": relative, "line": 1, "verdict": "accept", "backends": {}}, checks)


def shop_trace_problems(spans, raw, private):
    """Require a successful sign-in SERVER and its database CLIENT descendant, and scan exact export bytes."""
    problems = []
    servers = [s for s in spans if s.get("kind") == 2 and s.get("name") == "POST /login"
               and any(a.get("key") == "http.response.status_code" and a.get("value") == {"intValue": "303"}
                       for a in s.get("attributes", []))]
    by_id = {s.get("spanId"): s for s in spans}
    database_child = False
    for child in spans:
        if child.get("kind") != 3 or not any(a.get("key") == "db.system.name" for a in child.get("attributes", [])):
            continue
        parent, seen = child, set()
        while parent.get("parentSpanId") in by_id and parent.get("parentSpanId") not in seen:
            seen.add(parent["parentSpanId"])
            parent = by_id[parent["parentSpanId"]]
            if parent in servers and parent.get("traceId") == child.get("traceId"):
                database_child = True
    if not servers:
        problems.append("no successful sign-in SERVER span")
    if not database_child:
        problems.append("sign-in has no database CLIENT descendant")
    for label, value in private.items():
        if not value:
            problems.append(f"missing privacy canary: {label}")
        elif value.encode() in raw:
            problems.append(f"export contains {label}")  # never print the value
    return problems


def shop_tracing(package, backend):
    """Serve the real entry point; reuse the OTLP receiver and existing service lifecycle, all on loopback."""
    work = ROOT / "build/showcase/production"
    work.mkdir(parents=True, exist_ok=True)
    if backend == "interpreter":
        command = [*hostcmd.command(ROOT / "bin/fortis"), "run", str(package), "--format", "json"]
    elif backend == "vm":
        command = [str(otlp.FORTISC), "vm", str(package), "--stdout"]
    else:
        executable = work / hostcmd.executable("shop")  # by the host's executable name: Windows runs no name without .exe (D-2218)
        code, output = otlp.run_command([*hostcmd.command(ROOT / "bin/fortis"), "build", str(package), "--out", str(executable)],
                                        os.environ.copy(), work / "build.log", 300)
        if code:
            return [f"native build exit {code}: {output[-800:]}"]
        command = [str(executable)]
    receiver = otlp.Receiver()
    served = None
    problems = []
    password = "SHOP_PRIVATE_PASSWORD_7f82"
    try:
        endpoint = f"http://127.0.0.1:{receiver.server.server_port}"
        variables = {"APP__SESSION_KEY": "SHOP_PRIVATE_KEY_0123456789abcdef0123456789abcdef",
                     "FORTIS_STAGE": "production", "FORTIS_TELEMETRY": "", "OTEL_SDK_DISABLED": "false",
                     "OTEL_SERVICE_NAME": "shop-showcase", "OTEL_TRACES_SAMPLER": "always_on",
                     "OTEL_TRACES_SAMPLER_ARG": "1", "OTEL_EXPORTER_OTLP_ENDPOINT": endpoint,
                     "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT": endpoint + "/v1/traces",
                     "OTEL_EXPORTER_OTLP_PROTOCOL": "http/json", "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL": "http/json",
                     "OTEL_EXPORTER_OTLP_HEADERS": "x-private=OTLP_PRIVATE_SECRET",
                     "OTEL_EXPORTER_OTLP_TRACES_HEADERS": "x-private=OTLP_PRIVATE_SECRET",
                     "OTEL_EXPORTER_OTLP_TIMEOUT": "1000"}
        files = {"migrations/" + f.name: f for f in (package / "migrations").glob("*.sql")}
        served, bound = service.started([*hostcmd.deadline("--foreground", "120s"), *command], variables, files)
        hostcmd.watch(served.proc, 120)                   # Windows: Python's deadline in place of `timeout`'s
        if not bound:
            out, err = served.output()
            return [f"shop did not bind: alive={served.proc.poll() is None}; output bytes={len(out) + len(err)}; last lines={(out + err)[-800:]}"]
        page = service.Exchange("GET", "/signup").send(served.port)
        csrf_match = re.search(r'name="_csrf" value="([^"]+)"', page.text)
        if page.status != 200 or not csrf_match:
            return ["signup page has no CSRF token"]
        csrf = csrf_match.group(1)
        headers = {"Content-Type": "application/x-www-form-urlencoded", "Cookie": "__Host-fortis-csrf=" + csrf,
                   "Origin": f"https://127.0.0.1:{served.port}", "X-Forwarded-Proto": "https"}
        created = service.Exchange("POST", "/signup", f"email=trace%40example.com&name=Trace&password={password}&_csrf={csrf}", headers).send(served.port)
        if created.status != 303:
            return [f"signup status {created.status}"]
        # Extract both cookies from the original header bytes, which preserve repeated Set-Cookie fields.
        cookies = re.findall(r"(?im)^set-cookie: (__Host-fortis-(?:session|csrf)=[^;\n]+)", created.raw)
        session = next((c.split("=", 1)[1] for c in cookies if c.startswith("__Host-fortis-session=")), "")
        login = service.Exchange("GET", "/login", headers={"Cookie": "; ".join(cookies)}).send(served.port)
        csrf_match = re.search(r'name="_csrf" value="([^"]+)"', login.text)
        if not session or not csrf_match:
            return ["signup/login did not supply session and CSRF canaries"]
        csrf = csrf_match.group(1)
        headers["Cookie"] = f"__Host-fortis-session={session}; __Host-fortis-csrf={csrf}"
        signed_in = service.Exchange("POST", "/login", f"email=trace%40example.com&password={password}&_csrf={csrf}", headers).send(served.port)
        rotated = re.search(r"(?im)^set-cookie: __Host-fortis-session=([^;\n]+)", signed_in.raw)
        if signed_in.status != 303 or not rotated:
            return [f"sign-in did not rotate a session: status {signed_in.status}"]
        if served.stop(15) != 0:
            problems.append(f"shop did not exit cleanly: {served.code}")
        raw = b"".join(receiver.raw)
        problems += list(receiver.errors)
        problems += otlp.span_problems(receiver.spans())
        problems += shop_trace_problems(receiver.spans(), raw, {"password": password, "session cookie": session,
                                        "rotated session cookie": rotated.group(1), "exporter header": "OTLP_PRIVATE_SECRET",
                                        "session key": variables["APP__SESSION_KEY"]})
        out, err = served.output()
        (work / f"{backend}.log").write_text(out + err, encoding="utf-8", newline="")
        if any(value in out + err for value in (password, session, rotated.group(1), "OTLP_PRIVATE_SECRET")):
            problems.append("runtime output contains a privacy canary")
    except (OSError, RuntimeError) as exc:
        problems.append(f"shop trace run failed: {type(exc).__name__}: {exc}")
    finally:
        if served is not None:
            served.stop(15)
            served.close()
        receiver.close()
    return problems


class ShowcaseTests(unittest.TestCase):
    """Cheap negative checks for the release assertion, beside the harness that owns it."""

    def test_trace_requires_successful_server_and_related_database(self):
        server = {"name": "POST /login", "kind": 2, "spanId": "s", "traceId": "t",
                  "attributes": [{"key": "http.response.status_code", "value": {"intValue": "303"}}]}
        child = {"kind": 3, "spanId": "d", "parentSpanId": "s", "traceId": "t",
                 "attributes": [{"key": "db.system.name", "value": {"stringValue": "sqlite"}}]}
        self.assertEqual(shop_trace_problems([server, child], b"{}", {"password": "private"}), [])
        for spans in ([], [server], [child], [server, dict(child, traceId="other")],
                      [server, dict(child, parentSpanId="unrelated")], [dict(server, attributes=[]), child]):
            self.assertTrue(shop_trace_problems(spans, b"{}", {}))
        self.assertIn("export contains password", shop_trace_problems([server, child], b"private", {"password": "private"}))
        self.assertIn("missing privacy canary: cookie", shop_trace_problems([server, child], b"{}", {"cookie": ""}))

    def test_native_build_failure_is_not_a_trace_pass(self):
        with patch.object(otlp, "run_command", return_value=(1, "build refused")):
            self.assertIn("native build exit 1", shop_tracing(ROOT / "examples/showcase/v0.5.0-shop", "native")[0])

    def test_production_package_checks_all_three_trace_backends(self):
        package = ROOT / "examples/showcase/v0.5.0-shop"
        with patch.object(docset, "run", return_value=(0, "", "")), patch.object(docset, "run_tests", return_value=(True, "pass", "")), patch(__name__ + ".shop_tracing", return_value=[]) as traced, patch.object(Path, "read_text", side_effect=["migration\n", json.dumps("migration\n")]):
            result = judge_package(package)
            self.assertTrue(result["ok"])
            self.assertEqual([call.args[1] for call in traced.call_args_list], list(service.BACKENDS))


def judge_case(case):
    """One showcase's row: a program's (docset's judgement) or a package's."""
    kind, what = case
    if kind == "program":
        return docset.judge(what)
    return judge_orders(what) if what.name == "v0.6.0-orders" else judge_package(what)


def main():
    result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(ShowcaseTests))
    if not result.wasSuccessful():
        return 1
    if "--self-test" in sys.argv:
        return 0
    programs = sorted((ROOT / "examples/showcase").glob("*.ft"))
    problems, rows = [], []
    if not programs:
        problems.append("no pinned showcase programs")
    Path(docset.WORK, "bin").mkdir(parents=True, exist_ok=True)
    cases = []          # what is judged, in order: ("program", fixture) or ("package", path)
    for program in programs:
        source = program.read_text(encoding="utf-8")
        output = program.with_suffix(".stdout")
        if not output.is_file():
            problems.append(f"{program.name}: missing .stdout")
            continue
        expected = output.read_text(encoding="utf-8")
        relative = program.relative_to(ROOT).as_posix()
        if not source.splitlines() or source.splitlines()[0] != "// accept":
            problems.append(f"{relative}: first line must be // accept")
        if not docset.has_main(source) or not docset.has_tests(source):
            problems.append(f"{relative}: a showcase needs main and tests")
        if program.name == "v0.1.0-coffee.ft":
            page = ROOT / "docs/guide/worked-example.md"
            blocks = docset.fences(page.read_text(encoding="utf-8"))
            matches = [b for b in blocks if b["lang"] == "fortis" and "\n".join(b["lines"]) + "\n" == source]
            if len(matches) != 1:
                problems.append("coffee guide: must contain the complete pinned program exactly once")
            elif not matches[0].get("next") or matches[0]["next"]["lang"] != "output" or "\n".join(matches[0]["next"]["lines"]) + "\n" != expected:
                problems.append("coffee guide: shown output differs from the pinned .stdout")
        cases.append(("program", {"id": relative, "page": relative, "line": 1, "verdict": "accept",
                                  "target": str(program), "display": program.name, "src": source,
                                  "expect": ("output", expected.removesuffix("\n")), "exit": 0}))
    cases += [("package", package) for package in showcase_packages(ROOT / "examples/showcase")]
    # every program and package is judged on its own (its own commands, files and work directory; a served one on a
    # port of its own), so they are judged at once; each row is printed in this order
    for (kind, case), row in zip(cases, parallel.ordered(judge_case, cases, parallel.jobs(sys.argv[1:]))):
        rows.append(row)
        print(f"{'PASS' if row['ok'] else 'FAIL'} {case['id'] if kind == 'program' else row['id']}")
        for check in row["checks"]:
            if not check["ok"]:
                print(f"  {check['tool']}: {check['check']}: {check['detail']}")
    for problem in problems:
        print(f"FAIL {problem}")
    if "--json" in sys.argv:
        (ROOT / "build/showcase.json").write_text(json.dumps({"problems": problems, "fixtures": rows}, indent=1) + "\n", encoding="utf-8", newline="")
    ok = not problems and all(r["ok"] for r in rows)
    print(f"showcase: {'PASS' if ok else 'FAIL'} ({len(rows)} programs; both checkers; interpreter, VM, native; tests; services served)")
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    raise SystemExit(main())
