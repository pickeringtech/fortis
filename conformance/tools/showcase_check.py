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

The packages `fortis new` starts (reference/templates; X-1367, X-1372) are judged here too, each made by the command in a new
folder: what a newcomer's first commands do, on every backend. So is each tutorial of the guide (tutorial_check.py,
X-1376), done step by step in a new folder on Linux and macOS, from `fortis new` to a native build.

Every program and package is judged on its own, so they are judged at once (`--jobs N`, or the gate's FORTIS_JOBS;
conformance/tools/parallel.py), each row printed and reported in order.
"""
from __future__ import annotations

import json
import os
import re
import shlex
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
import tutorial_check as tutorial  # noqa: E402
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


TEMPLATES = ROOT / "reference/templates"
STARTERS = {"program": [], "cli": ["--cli"], "web": ["--web"], "data": ["--data"], "app": ["--app"]}  # each template, and the option of `fortis new` that asks for it
LAYERS = {"data": "cli", "app": "data"}     # a template that is a layer, and the starter it is written over (new.rs's STARTERS)
RUNS = {"data": "FORTIS_DEV_ROOT=. fortis run .", "app": "FORTIS_DEV_ROOT=. fortis run ."}     # how a starter is run, where not `fortis run .`


def written(folder: Path) -> dict:
    return {p.relative_to(folder).as_posix(): p.read_bytes() for p in sorted(folder.rglob("*")) if p.is_file()}


def starter_files(template: str) -> dict:
    """What `fortis new` writes for a starter, before the name: its base's files, with each layer's written over them."""
    files = starter_files(LAYERS[template]) if template in LAYERS else {}
    files.update(written(TEMPLATES / template))
    return files


# what each command line of the command-line starter prints, and its exit status: (arguments, status, stdout, a word of stderr)
CLI_ANSWERS = [([], 0, "commands:\n  hello [NAME]    greet NAME, or the world\n  sum NUMBER...   add the numbers up\n  help            list the commands\n", ""),
               (["hello", "Ada"], 0, "Hello, Ada!\n", ""), (["sum", "2", "3", "-1"], 0, "4\n", ""),
               (["sum", "2", "three"], 1, "", "conversion.parse"), (["frob"], 1, "", "cli.unknown_command")]


def answers(program, package):
    """(whether each command line of the command-line starter prints and ends as it should, what they did)."""
    said = [docset.run([*program, *args], cwd=package) for args, *_ in CLI_ANSWERS]
    ok = all(code == status and out == stdout and (word in err if word else not err)
             for (code, out, err), (_, status, stdout, word) in zip(said, CLI_ANSWERS))
    return ok, str(said)


def agent_commands(text: str) -> list:
    """The `fortis` commands an AGENTS.md tells an agent to run: the lines of its blocks and the spans of its tables, in the
    person's text and in the generated part's Commands (X-1416), whose `fortis agents --check .` must pass. The part's
    other tables name where to read more (`fortis view --card NAME`), not commands to run after a change."""
    part = re.search(r"^<!-- BEGIN fortis agents v1.*?^<!-- END fortis agents -->$", text, re.M | re.S)
    if part:
        commands = re.search(r"^### Commands\n\n```sh\n(.*?)^```$", part.group(0), re.M | re.S)
        text = text[:part.start()] + (commands.group(1) if commands else "") + text[part.end():]
    return re.findall(r"^fortis .+$", text, re.M) + re.findall(r"^\|[^|]*\| `(fortis [^`]+)`", text, re.M)


def starter_exchanges(port: int) -> list:
    """What the web service answers: each status, with the body where a request has one answer."""
    said = []
    for method, target, body, shown in (("POST", "/notes", '{"text":"Buy milk"}', True), ("GET", "/notes/1", None, True), ("GET", "/notes/7", None, False),
                                        ("POST", "/notes", '{"text":""}', False), ("GET", "/health", None, True), ("GET", "/ready", None, True)):
        answer = service.Exchange(method, target, body).send(port)
        said.append((method, target, answer.status, answer.text if shown else ""))
    metrics = service.Exchange("GET", "/metrics").send(port)
    return said + [("GET", "/metrics", metrics.status, 'route="/notes",status="201"} 1\n' in metrics.text)]


STARTER_ANSWERS = [("POST", "/notes", 201, '{"id":1,"text":"Buy milk"}'), ("GET", "/notes/1", 200, '{"id":1,"text":"Buy milk"}'), ("GET", "/notes/7", 404, ""),
                   ("POST", "/notes", 422, ""), ("GET", "/health", 200, '"ok"'), ("GET", "/ready", 200, '"ready"'), ("GET", "/metrics", 200, True)]


def judge_starter(template: str) -> dict:
    """A package that `fortis new` has just made: the template's files with the new name, no record from either checker,
    nothing for the formatter to change, its tests and its program alike on every backend, and every command of its
    AGENTS.md. The web service answers requests and stops when it is asked to. A starter with layers (X-1372) is also the
    `--cli` starter grown with `--upgrade`, byte for byte, and its tests write its migrations as they are; the command-line
    program answers each command line, the data service keeps its notes when it starts again, and the web app signs a
    person up and stops before it listens when it has no session key."""
    fortis, checks = hostcmd.command(docset.FORTIS), []
    with tempfile.TemporaryDirectory(prefix="fortis-new-") as temporary:
        name = "first.steps"
        package = Path(temporary) / name
        code, out, err = docset.run([*fortis, "new", name, *STARTERS[template]], cwd=temporary)
        checks.append(("new", "it says what to run next, and nothing else", code == 0 and not err
                       and [line.split("  ")[0] for line in out.splitlines()] == [f"cd {name}", "fortis test .", RUNS.get(template, "fortis run .")], f"exit {code}: {out + err}"))
        want = {path: data.replace(b"starter", name.encode()) for path, data in starter_files(template).items()}
        checks.append(("new", "the folder is the template with the new name", os.listdir(temporary) == [name] and written(package) == want, str(sorted(written(package)))))
        if template in LAYERS:
            # a starter is its base with its layers: `--cli`, grown one layer at a time with `--upgrade`, is the same
            # package byte for byte, and growing it again changes nothing (X-1372)
            grown = Path(temporary, "grown")
            grown.mkdir()
            layers = [template]
            while layers[0] in LAYERS:
                layers.insert(0, LAYERS[layers[0]])
            said = [docset.run([*fortis, "new", name, "--cli"], cwd=grown)]
            said += [docset.run([*fortis, "new", "--upgrade", f"--{layer}"], cwd=grown / name) for layer in layers[1:] + layers[-1:]]
            checks.append(("new", "--cli grown with --upgrade is this starter, byte for byte, and growing it again changes nothing",
                           all(code == 0 and not err for code, _, err in said) and said[-1][1].endswith("nothing was changed\n") and written(grown / name) == want,
                           str([(code, err[-300:]) for code, _, err in said])))
        tests = "".join(p.read_text(encoding="utf-8") for p in sorted(package.glob("tests/*.ft")))
        for migration in sorted(package.glob("migrations/*.sql")):
            # a test's file system starts empty, so the tests write each migration into it (the v0.4 shop's way)
            checks.append(("new", f"the tests apply {migration.name}'s exact bytes", json.dumps(migration.read_text(encoding="utf-8"), ensure_ascii=False) in tests, "the tests' SQL differs"))
        for tool in (docset.FORTIS, docset.FORTISC):
            code, out, err = docset.run([*hostcmd.command(tool), "check", ".", "--format", "json"], cwd=package)
            checks.append(("checker", f"{Path(tool).name} finds nothing", (code, out, err) == (0, "", ""), f"exit {code}: {out + err}"))
            # the strict lint level finds nothing either, the class the head generates included (D-2411)
            code, out, err = docset.run([*hostcmd.command(tool), "check", ".", "--format", "json", "--lint-level", "strict"], cwd=package)
            checks.append(("checker", f"{Path(tool).name} --lint-level strict finds nothing", (code, out, err) == (0, "", ""), f"exit {code}: {out + err}"))
        code, out, err = docset.run([*fortis, "fmt", "--check", "."], cwd=package)
        checks.append(("fmt", "the formatter changes nothing", code == 0, out + err))

        git = ["git", "-c", "user.name=Fortis", "-c", "user.email=check@example.com", "-c", "commit.gpgsign=false"]
        for command in (["init", "-q"], ["add", "."], ["commit", "-q", "-m", "Start"]):
            code, out, err = docset.run([*git, *command], cwd=package)
            checks.append(("agents", f"git {command[0]}", code == 0, out + err))
        commands = agent_commands((package / "AGENTS.md").read_text(encoding="utf-8"))
        checks.append(("agents", "AGENTS.md gives its commands", len(commands) >= 7, str(commands)))
        for command in commands:
            code, out, err = docset.run([*fortis, *shlex.split(command)[1:]], cwd=package)
            checks.append(("agents", f"`{command}` succeeds", code == 0, f"exit {code}: {(out + err)[-600:]}"))
        checks.append(("agents", "those commands change no file", written(package).items() >= want.items(), "a file differs"))

        executable = hostcmd.executable(package / "build" / "app")
        for backend, program in (("interpreter", [*fortis, "run", "."]), ("vm", [*fortis, "run", "--vm", "."]), ("native", [executable])):
            ok, detail, _ = docset.run_tests(backend, str(package), name)
            checks.append((backend, "its tests pass", ok, detail))
            if backend == "native":
                code, out, err = docset.run([*fortis, "build", ".", "--out", executable], cwd=package)
                checks.append((backend, "it builds", code == 0, (out + err)[-1500:]))
                if code:
                    continue
            if template == "program":
                said = [docset.run([*program, *args], cwd=package) for args in ([], ["Ada"])]
                checks.append((backend, "it prints its greetings", said == [(0, "Hello, world!\n", ""), (0, "Hello, Ada!\n", "")], str(said)))
            elif template == "cli":
                checks.append((backend, "each command prints its answer, and one that fails ends with status 1 and its report", *answers(program, package)))
            elif template in ("data", "app"):
                said = docset.run([*program, "hello", "Ada"], cwd=package)
                checks.append((backend, "it runs a command", said == (0, "Hello, Ada!\n", ""), str(said)))
                if template == "data":
                    checks.append((backend, "it serves, keeps its notes in its database file, and has them again when it starts again", *serves_data(program, package)))
                else:
                    checks.append((backend, "it serves pages, signs a person up and in, and keeps their notes", *serves_app(program, package)))
                    command = [str(package) if word == "." else word for word in program]
                    stopped = service.startup_failure(command, {}, "config.missing", "sessionKey")
                    checks.append((backend, "with no session key it stops before it listens, with one report that names the key", not stopped, "; ".join(stopped)))
            else:
                checks.append((backend, "it serves", *serves(backend, program, package)))
    return docset.finish({"id": f"fortis new {' '.join(['NAME', *STARTERS[template]])}", "page": "reference/templates", "line": 1, "verdict": "accept", "backends": {}}, checks)


def serves(backend, program, package):
    """(whether the new web service answers as it should and then stops with status 0, what it did)."""
    command = [str(package) if word == "." else word for word in program]      # a served program runs in a folder of its own
    served, bound = service.started(command, {})
    try:
        if not bound:
            return False, f"it did not listen: {''.join(served.output())[-800:]}"
        said = starter_exchanges(served.port)
        status = served.stop(30)
        return said == STARTER_ANSWERS and status == 0, f"exit {status}: {said}"
    except OSError as error:
        return False, f"{type(error).__name__}: {error}"
    finally:
        served.stop(15)
        served.close()


# what the data service answers, in order, and then again after it is started again: (method, target, body, status,
# the body of the answer, where a request has one answer)
DATA_ANSWERS = [("POST", "/notes", '{"text":"Buy milk"}', 201, '{"id":1,"text":"Buy milk"}'), ("GET", "/notes/1", None, 200, '{"id":1,"text":"Buy milk"}'),
                ("POST", "/notes", '{"text":"Buy milk"}', 409, None), ("GET", "/notes/7", None, 404, None), ("POST", "/notes", '{"text":""}', 422, None),
                ("GET", "/ready", None, 200, '"ready"'), ("GET", "/health", None, 200, '"ok"')]
DATA_AGAIN = [("GET", "/notes/1", None, 200, '{"id":1,"text":"Buy milk"}')]


def serves_data(program, package):
    """(whether the data service answers as it should, keeps its notes in notes.db, has them again when it is started
    again on that file, and stops with status 0 each time, what it did). Its file system holds the package's migrations,
    as FORTIS_DEV_ROOT=. gives them to `fortis run .` in the package's folder."""
    command = [str(package) if word == "." else word for word in program]
    files = {p.relative_to(package).as_posix(): p for p in sorted((package / "migrations").iterdir())}
    done = []
    with tempfile.TemporaryDirectory(prefix="fortis-data-") as kept:
        for exchanges in (DATA_ANSWERS, DATA_AGAIN):
            served, bound = service.started(command, {}, files)
            try:
                if not bound:
                    return False, f"it did not listen: {''.join(served.output())[-800:]}"
                said = [(method, target, service.Exchange(method, target, body).send(served.port)) for method, target, body, *_ in exchanges]
                status = served.stop(30)
                got = [(method, target, answer.status, answer.text if body is not None else None) for (method, target, answer), (*_, body) in zip(said, exchanges)]
                done.append((status, got))
                if status != 0 or got != [(method, target, status, body) for method, target, _, status, body in exchanges]:
                    return False, f"exit {status}: {got}: {''.join(served.output())[-800:]}"
                database = Path(served.tmp.name, "root", "notes.db")
                if not database.is_file():
                    return False, "it kept no notes.db"
                shutil.copyfile(database, Path(kept, "notes.db"))
                files = {**files, "notes.db": Path(kept, "notes.db")}
            except OSError as error:
                return False, f"{type(error).__name__}: {error}"
            finally:
                served.stop(15)
                served.close()
    return True, str(done)


APP_KEY = "0123456789abcdef0123456789abcdef"     # a session key for the served app, as `.env` would give it


def cookie(answer, name: str) -> str:
    """The cookie NAME an answer sets, as a browser sends it back (`NAME=VALUE`), or ""."""
    found = re.findall(rf"^set-cookie: ({re.escape(name)}=[^;\n]*)", answer.raw, re.M | re.I)
    return found[0] if found else ""


def serves_app(program, package):
    """(whether the web app serves its pages, signs a person up with the CSRF field of the form, shows them the notes
    page with their session, adds a note, is ready, and stops with status 0, what it did)."""
    command = [str(package) if word == "." else word for word in program]
    files = {p.relative_to(package).as_posix(): p for p in sorted((package / "migrations").iterdir())}
    served, bound = service.started(command, {"APP__SESSION_KEY": APP_KEY}, files)
    form = {"Content-Type": "application/x-www-form-urlencoded"}
    try:
        if not bound:
            return False, f"it did not listen: {''.join(served.output())[-800:]}"
        port, said = served.port, []
        home = service.Exchange("GET", "/").send(port)
        said.append(("GET /", home.status, "<h1>Notes</h1>" in home.text))
        away = service.Exchange("GET", "/notes").send(port)
        said.append(("GET /notes", away.status, away.response_headers.get("location")))
        page = service.Exchange("GET", "/signup").send(port)
        csrf = cookie(page, "__Host-fortis-csrf")
        token = csrf.partition("=")[2]
        said.append(("GET /signup", page.status, bool(token) and f'value="{token}"' in page.text))
        body = f"email=ada%40example.com&name=Ada&password=correct+horse+battery&_csrf={token}"
        refused = service.Exchange("POST", "/signup", body, {**form, "Cookie": csrf, "Sec-Fetch-Site": "cross-site"}).send(port)
        said.append(("POST /signup from another site", refused.status))
        signed = service.Exchange("POST", "/signup", body, {**form, "Cookie": csrf}).send(port)
        session = cookie(signed, "__Host-fortis-session")
        said.append(("POST /signup", signed.status, signed.response_headers.get("location"), bool(session)))
        notes = service.Exchange("GET", "/notes", None, {"Cookie": session}).send(port)
        fresh = cookie(notes, "__Host-fortis-csrf") or csrf
        said.append(("GET /notes signed in", notes.status, "Signed in as Ada." in notes.text))
        added = service.Exchange("POST", "/notes", f"text=Buy+milk&_csrf={fresh.partition('=')[2]}", {**form, "Cookie": f"{session}; {fresh}"}).send(port)
        listed = service.Exchange("GET", "/notes", None, {"Cookie": session}).send(port)
        said.append(("POST /notes", added.status, "<li>Buy milk</li>" in listed.text))
        ready = service.Exchange("GET", "/ready").send(port)
        said.append(("GET /ready", ready.status, ready.text))
        status = served.stop(30)
        want = [("GET /", 200, True), ("GET /notes", 303, "/login?next=%2Fnotes"), ("GET /signup", 200, True), ("POST /signup from another site", 403),
                ("POST /signup", 303, "/notes", True), ("GET /notes signed in", 200, True), ("POST /notes", 303, True), ("GET /ready", 200, '"ready"')]
        return said == want and status == 0, f"exit {status}: {said}"
    except OSError as error:
        return False, f"{type(error).__name__}: {error}"
    finally:
        served.stop(15)
        served.close()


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
    """One showcase's row: a program's (docset's judgement), a package's, or that of one `fortis new` starts."""
    kind, what = case
    if kind == "program":
        return docset.judge(what)
    if kind == "starter":
        return judge_starter(what)
    if kind == "tutorial":
        return tutorial.judge(what)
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
    cases = []          # what is judged, in order: ("program", fixture), ("package", path), ("starter", template) or ("tutorial", page)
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
    cases += [("starter", template) for template in STARTERS]
    if sorted(STARTERS) != sorted(p.name for p in TEMPLATES.iterdir() if p.is_dir()):
        problems.append("reference/templates: a template that no check starts, or one that is missing")
    if os.name == "posix":
        cases += [("tutorial", page) for page in docset.TUTORIALS]
    else:
        print(f"showcase: the tutorials ({', '.join(docset.TUTORIALS)}) are not run on Windows: a terminal and `--watch` need Linux or macOS")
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
