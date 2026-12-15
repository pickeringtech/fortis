"""A module with an `application` head is checked and run as the Runtime host kit elaborates it, with five import lines
before its source (Platform 2.3). Every line a record names is the source's: a check record's own, its correction's
edits (D-2377) and its `obligation_origin` (D-2800), from both checkers, and a runtime failure's origin (D-1735) and an
`expect`'s evidence, on the interpreter and the VM. Each module is checked and run with the head and without it: the head
comes last, so it moves none of the lines before it, and the records must be the same. The lines go through one mapping
(conformance/tools/elaboration.py `source_line`, fortis-di's `source_line`, fortis-mir's `Program::source_line`).
conformance/tools/request_policy_check.py holds native code to the same line (tests/cases/http/startup_review.ft).
A module with a `model` as well as a head is placed alike by both checkers (D-3013, D-3014).
A lambda's and an aspect hook's label names the source's line too (D-3015).
A test's coverage names the source's lines, and none of the code the head generates (D-3016)."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import ROOT
import elaboration
import hostcmd

FORTIS = [sys.executable, "-I", str(ROOT / "bin" / "fortis")]
FORTISC = Path(hostcmd.executable(ROOT / "compiler" / "target" / "release" / "fortisc"))
HEAD = "application Probe {\n  state: State\n  routes: [ok]\n}\n"

# E-ERR-001 at line 14 (`or fail` in a function that is not `try`, its origin `n()` at 14:11) and E-TYP-140 at line 15,
# each with a correction
CHECKED = """import fortis.http.server { PublicApi, get }

error Missing {
  code: "lines.missing"
}

class State {}

try func n() Int {
  fail Missing()
}

func f() Int {
  let x = n() or fail
  1 + 1
  return x
}

@get("/ok")
export PublicApi func ok() Int => 7
"""

# E-TYP-070 at line 7, whose message names the first key's place on line 7
MESSAGE = """import fortis.http.server { PublicApi, get }

class State {}

pure func g(a: Int) Int => a

func h() Int => Map.of((1, 1), (1, 2)).count()

@get("/ok")
export PublicApi func ok() Int => 7
"""

# `main` fails at line 18 (placed in `n` at line 11), and the test's `expect` at line 23 does not hold
RUN = """import fortis.host { Console }
import fortis.http.server { PublicApi, get }

error Missing {
  code: "lines.missing"
}

class State {}

try func n() Int {
  fail Missing()
}

@get("/ok")
export PublicApi func ok() Int => 7

try func main(console: Console) {
  let x = n() or fail
  console.print("${x}")
}

test "the line of an expect" {
  expect 1 + 1 == 3
}
"""

# a model the kit refuses and a head: E-DATA-001 and E-DATA-002 at the model, line 5 (D-3013)
REFUSED_MODEL = """import fortis.http.server { PublicApi, get }
import fortis.data { Database }
import fortis.data.sqlite { Sqlite }

model Note {
  id: Int
  body: String
}

class State {}

@get("/ok")
export PublicApi func ok() Int => 1

application Probe {
  state: State
  routes: [ok]
}
"""

# a model and a head with code after the head: the last line's E-TYP-140 at 18:19, with its correction, is not taken for
# generated code (D-3014)
MODELLED = """import fortis.http.server { PublicApi, get }

model Item {
  table: "items"
  key id: Int
}

class State {}

@get("/ok")
export PublicApi func ok() Int => 7

application Probe {
  state: State
  routes: [ok]
}
func late() Int => 1
func end() Void { 1 + 1 }
"""


# a lambda fails at line 15 (its `fn` at 14:15), and an aspect hook at line 21 fails at line 22
LABELS = """import fortis.host { Console }
import fortis.http.server { PublicApi, get }

error Boom {
  code: "lines.boom"
}

class State {}

@get("/ok")
export PublicApi func ok() Int => 7

try func viaLambda() Int {
  let f = try fn() Int {
    fail Boom()
  }
  return f() or fail
}

aspect guard() {
  before {
    fail Boom()
  }
}

@guard
try func guarded() Int => 1

try func main(console: Console, args: List[String]) {
  if args.isEmpty() {
    let x = viaLambda() or fail
    console.print("${x}")
  }
  let y = guarded() or fail
  console.print("${y}")
}
"""

# a test reaches `covered` (line 5) and not the endpoint (line 8) or the branch's other side (line 12)
COVERED = """import fortis.http.server { PublicApi, get }

class State {}

func covered() Int => 7

@get("/ok")
export PublicApi func ok() Int => covered()

func pick(b: Bool) Int {
  if b {
    return 1
  }
  return 0
}

test "covers" {
  expect covered() == 7 && pick(true) == 1
}
"""

class SourceLine(unittest.TestCase):
    def test_a_line_maps_through_its_origins_and_any_other_stays(self):
        origins = [3, 3, 1, 2, 4]
        self.assertEqual([elaboration.source_line(origins, n) for n in range(0, 7)], [0, 3, 3, 1, 2, 4, 6])
        self.assertEqual(elaboration.source_line(None, 9), 9)

    def test_a_message_names_the_source_lines(self):
        origins = [1, 1, 1, 1, 1] + list(range(1, 30))
        said = ["made at 16:3 is", "first at 12:5: each", "at line 9 names", "lambda@10:11 and what 7:2", "Int<1..65535>", "pkg@1.2.0", "at 3:x"]
        self.assertEqual([elaboration.message_lines(m, origins) for m in said],
                         ["made at 11:3 is", "first at 7:5: each", "at line 4 names", "lambda@5:11 and what 7:2", "Int<1..65535>", "pkg@1.2.0", "at 3:x"])

    def test_remap_moves_every_field_that_names_a_line(self):
        origins = [1, 1, 1, 1, 1] + list(range(1, 11))
        record = {"line": 9, "column": 3, "fields": {"obligation_origin": "9:7", "unconsumed_path": "or fail"},
                  "correction": {"kind": "k", "edits": [{"line": 8, "end_line": 9, "column": 1, "end_column": 1, "replacement": ""}, {"column": 1}]}}
        (moved,) = elaboration.remap([record], origins, len(origins))
        self.assertEqual((moved["line"], moved["fields"]["obligation_origin"]), (4, "4:7"))
        self.assertEqual(moved["correction"]["edits"], [{"line": 3, "end_line": 4, "column": 1, "end_column": 1, "replacement": ""}, {"column": 1}])

    def test_a_label_names_the_source_line(self):
        origins = [1, 1, 1, 1, 1] + list(range(1, 11))
        said = ["lambda@10:15", "aspect guard before@9 for main::function f", "main", "pkg@1.2.0"]
        self.assertEqual([elaboration.label_lines(x, origins) for x in said],
                         ["lambda@5:15", "aspect guard before@4 for main::function f", "main", "pkg@1.2.0"])


class WithAndWithoutHead(unittest.TestCase):
    def setUp(self):
        self.top = Path(tempfile.mkdtemp(prefix="fortis-lines-"))
        self.addCleanup(shutil.rmtree, self.top, True)

    def pair(self, text):
        """The module without the head and with it, each in a file of the same name in its own folder."""
        out = []
        for name, source in (("plain", text), ("head", text + HEAD)):
            folder = self.top / name
            folder.mkdir(exist_ok=True)
            (folder / "lines.ft").write_text(source, encoding="utf-8", newline="")
            out.append(folder)
        return out

    def run_in(self, folder, command, env=None):
        return subprocess.run(command, cwd=folder, capture_output=True, encoding="utf-8", timeout=300, env=env)

    def records(self, folder, command):
        r = self.run_in(folder, command)
        return [json.loads(line) for line in (r.stdout + r.stderr).splitlines() if line.startswith("{")]

    def assert_same(self, command, text, wanted):
        plain, head = (self.records(folder, command) for folder in self.pair(text))
        self.assertEqual(head, plain)
        self.assertEqual(wanted(plain), True, plain)

    def test_check_records_name_the_source_lines(self):
        def wanted(records):
            fields = {r["code"]: (r["line"], [(e["line"], e["end_line"]) for e in r["correction"]["edits"]], r["fields"].get("obligation_origin")) for r in records}
            return fields == {"E-ERR-001": (14, [(13, 13)], "14:11"), "E-TYP-140": (15, [(15, 15)], None)}
        self.assert_same([*FORTIS, "check", "--format", "json", "lines.ft"], CHECKED, wanted)
        if FORTISC.is_file():
            self.assert_same([str(FORTISC), "check", "--format", "json", "lines.ft"], CHECKED, wanted)

    def test_a_message_names_the_source_lines(self):
        def wanted(records):
            return [(r["code"], r["line"]) for r in records] == [("E-TYP-070", 7)] and "first at 7:" in records[0]["message"]
        self.assert_same([*FORTIS, "check", "--format", "json", "lines.ft"], MESSAGE, wanted)
        if FORTISC.is_file():
            self.assert_same([str(FORTISC), "check", "--format", "json", "lines.ft"], MESSAGE, wanted)

    def test_runtime_records_name_the_source_lines(self):
        def failed(records):
            return [(r["code"], r["origin"]["function"], r["origin"]["line"]) for r in records if r.get("kind") == "runtime-failure"] == [("lines.missing", "n", 11)]

        def tested(records):
            return [r["evidence"]["line"] for r in records if r.get("kind") == "test-result"] == [23]
        self.assert_same([*FORTIS, "run", "--format", "json", "lines.ft"], RUN, failed)
        self.assert_same([*FORTIS, "test", "--format", "json", "lines.ft"], RUN, tested)
        if FORTISC.is_file():
            self.assert_same([*FORTIS, "run", "--vm", "--format", "json", "lines.ft"], RUN, failed)
            self.assert_same([str(FORTISC), "test", "--format", "json", "lines.ft"], RUN, tested)

    def test_a_labels_line_is_the_sources(self):
        def lambda_failed(records):
            return [(r["origin"]["function"], r["origin"]["line"]) for r in records if r.get("kind") == "runtime-failure"] == [("lambda@14:15", 15)]

        def hook_failed(records):
            return [(r["origin"]["function"], r["origin"]["line"]) for r in records if r.get("kind") == "runtime-failure"] == [
                ("aspect guard before@21 for main::function guarded", 22)]
        runs = [[*FORTIS, "run", "--format", "json"]] + ([[*FORTIS, "run", "--vm", "--format", "json"]] if FORTISC.is_file() else [])
        for run in runs:
            with self.subTest(run=run[3:]):
                self.assert_same([*run, "lines.ft"], LABELS, lambda_failed)
                self.assert_same([*run, "lines.ft", "--", "hook"], LABELS, hook_failed)

    def test_coverage_names_the_source_lines(self):
        def covered(records):
            (module,) = [r for r in records if r.get("kind") == "coverage" and r["module"] != "total"]
            return ([(x["line"], x["hit"]) for x in module["line_hits"]] == [(5, True), (8, False), (11, True), (12, True), (14, False)]
                    and [(x["line"], x["outcome"], x["hit"]) for x in module["branch_hits"]] == [(11, 0, True), (11, 1, False)])
        self.assert_same([*FORTIS, "test", "--coverage", "--format", "json", "lines.ft"], COVERED, covered)
        if FORTISC.is_file():
            self.assert_same([str(FORTISC), "test", "--coverage", "--format", "json", "lines.ft"], COVERED, covered)


class ModelAndHead(unittest.TestCase):
    def test_both_checkers_place_a_modules_records_alike(self):
        top = Path(tempfile.mkdtemp(prefix="fortis-lines-"))
        self.addCleanup(shutil.rmtree, top, True)
        commands = [FORTIS] + ([[str(FORTISC)]] if FORTISC.is_file() else [])
        cases = ((REFUSED_MODEL, [("E-DATA-001", 5, 1, False, False), ("E-DATA-002", 5, 1, False, False)]),
                 (MODELLED, [("E-TYP-140", 18, 19, False, True)]))
        for source, wanted in cases:
            (top / "lines.ft").write_text(source, encoding="utf-8", newline="")
            for command in commands:
                with self.subTest(command=command[-1], wanted=wanted[0][0]):
                    r = subprocess.run([*command, "check", "--format", "json", "lines.ft"], cwd=top, capture_output=True, encoding="utf-8", timeout=300)
                    records = [json.loads(line) for line in r.stdout.splitlines() if line.startswith("{")]
                    placed = sorted((x["code"], x["line"], x["column"], "generated_line" in x["fields"], bool(x.get("correction"))) for x in records)
                    self.assertEqual(placed, wanted, r.stdout)


if __name__ == "__main__":
    unittest.main()
