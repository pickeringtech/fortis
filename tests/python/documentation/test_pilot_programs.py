"""D-2323: the small programs of the documentation pilot (tests/fixtures/pilot), each of which once showed a defect, on the
reference checker and the interpreter. compiler/crates/fortisc/tests/pilot_programs.rs runs the same table on the
production checker, the VM and native code. The release's safety review names them as what keeps those defects fixed."""
import support

import json
import subprocess
import sys
import unittest


def fortis(*args):
    r = subprocess.run([sys.executable, "-I", str(support.ROOT / "bin" / "fortis"), *args, "--format", "json"], cwd=support.ROOT,
                       capture_output=True, text=True, encoding="utf-8", timeout=600)
    return r, [json.loads(line) for line in (r.stdout + "\n" + r.stderr).splitlines() if line.startswith("{")]


def check(case, given, expect):
    path = given["path"]
    if "records" in expect:
        _, records = fortis("check", path)
        case.assertEqual([[r["code"], r["severity"], r["line"]] for r in records], expect["records"])
    elif "observed" in expect:
        r, records = fortis("run", path)              # `run` and `test` check first: a finding would be among the records
        case.assertEqual([x for x in records if "severity" in x], [])
        failed = [f"fail:{x['code']}" for x in records if x["kind"] == "runtime-failure" and r.returncode == 1]
        case.assertEqual("|".join(r.stdout.splitlines() + failed), expect["observed"])
    else:
        r, records = fortis("test", path)
        case.assertEqual([x for x in records if "severity" in x], [])
        case.assertEqual((r.returncode, [(x["passed"], x["failed"]) for x in records if x["kind"] == "test-summary"]), (0, [(expect["passed"], 0)]))


class PilotPrograms(unittest.TestCase):
    def test_every_program_has_a_row(self):
        folder = support.ROOT / "tests" / "fixtures" / "pilot"
        self.assertEqual(sorted(row["input"]["path"] for row in support.read_cases("pilot/programs.json")),
                         sorted(f"tests/fixtures/pilot/{p.name}" for p in folder.iterdir()))


support.table_tests(PilotPrograms, "pilot/programs.json", check)

if __name__ == "__main__":
    unittest.main()
