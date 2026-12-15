"""Source at and past the nesting quota (LR 3.1, PROG-SEC-01; D-2329): the reference checker reads what the quota allows,
and refuses what is past it with fortisc's own record, never with a traceback. Also `fortis check` from another directory
(D-2327) and for a target (D-2328)."""
import json
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
FORTIS = os.path.join(ROOT, "bin", "fortis")
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")

# one level is the function's own block, so `n` more make n + 1
BRACKETS = lambda n: "func main() {\n  let n = " + "(" * n + "1" + ")" * n + "\n}\n"  # noqa: E731
BLOCKS = lambda n: "func f(b: Bool) {\n" + "if b {\n" * n + "}\n" * n + "}\n"  # noqa: E731
# in a parameter list, one level is the list's own; both parsers took twice as long for each level (D-2284)
TYPES = lambda n: "func f(a: " + "List[" * n + "Int" + "]" * n + ") {\n}\n"  # noqa: E731
TUPLES = lambda n: "func f(a: " + "(" * n + "Int" + ", Int)" * n + ") {\n}\n"  # noqa: E731
PREFIXES = lambda n: "func f(a: Bool) Bool {\n  let b = " + "!" * n + "a\n  return b\n}\n"  # noqa: E731


def run(command, args, cwd=None):
    r = subprocess.run(command + ["check", "--format", "json"] + args, cwd=cwd, capture_output=True, timeout=120)
    return r.returncode, r.stdout.decode("utf-8"), r.stderr.decode("utf-8")


def check(command, source):
    with tempfile.TemporaryDirectory() as d:
        with open(os.path.join(d, "deep.ft"), "wb") as f:
            f.write(source.encode("utf-8"))
        code, out, err = run(command, ["deep.ft"], d)
    return code, [json.loads(line) for line in out.splitlines()], err


@unittest.skipUnless(os.path.isfile(FORTISC), "the production compiler has not been built")
class Nesting(unittest.TestCase):
    def both(self, source):
        reference, production = check([sys.executable, "-I", FORTIS], source), check([FORTISC], source)
        self.assertEqual(reference, production)
        return reference

    def test_the_deepest_source_the_quota_allows_is_checked(self):
        for name, source in (("brackets", BRACKETS(255)), ("blocks", BLOCKS(255)), ("type arguments", TYPES(255)),
                             ("tuple types", TUPLES(255)), ("prefix operators", PREFIXES(256))):
            with self.subTest(name):
                self.assertEqual(self.both(source), (0, [], ""))

    def test_one_level_more_is_one_record(self):
        for name, source, operation in (("brackets", BRACKETS(256), "nesting 257 deep"), ("blocks", BLOCKS(256), "nesting 257 deep"),
                                        ("type arguments", TYPES(256), "nesting 257 deep"),
                                        ("far past it", BRACKETS(5000), "nesting 257 deep"),
                                        ("prefix operators", PREFIXES(257), "a run of prefix operators 257 deep")):
            with self.subTest(name):
                code, records, err = self.both(source)
                self.assertEqual((code, [r["code"] for r in records], err), (1, ["E-LIM-002"], ""))
                self.assertEqual(records[0]["fields"], {"budget": "nesting depth 256", "operation": operation})


@unittest.skipUnless(os.path.isfile(FORTISC), "the production compiler has not been built")
class Command(unittest.TestCase):
    def test_a_relative_path_is_read_from_the_working_directory(self):
        at = os.path.join(ROOT, "conformance", "di")
        self.assertEqual(run([sys.executable, "-I", FORTIS], ["di_levels.ft"], at), (0, "", ""))

    def test_check_takes_a_target(self):
        source = os.path.join(ROOT, "examples", "01_hello.ft")
        for target in ("x86_64-unknown-linux-gnu", "wasm32-wasip1"):
            with self.subTest(target):
                reference, production = (run(c, ["--target", target, source]) for c in ([sys.executable, "-I", FORTIS], [FORTISC]))
                self.assertEqual(reference, production)
                self.assertNotEqual(reference[0], 2)


if __name__ == "__main__":
    unittest.main()
