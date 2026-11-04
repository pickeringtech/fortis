"""D-893 and D-894: a single file under a program command is judged without its test syntax; coverage needs a run."""
import support
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
FORTIS = ROOT / 'bin/fortis'
FORTISC = ROOT / 'compiler/target/release/fortisc'
SOURCE = '''import fortis.host { Console }

func greet() String => "hi"

examples {
  test "docs" {
    expect greet() == 1
  }
}

func main(console: Console) {
  console.print(greet())
}
'''


def tools():
    out = [[str(FORTIS)]]
    if FORTISC.exists():
        out.append([str(FORTISC)])
    return out


class ProgramCommands(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.file = os.path.join(self.dir.name, 'ex.ft')
        Path(self.file).write_text(SOURCE)

    def tearDown(self):
        self.dir.cleanup()

    def run_tool(self, tool, *args):
        return subprocess.run([*tool, *args, self.file], capture_output=True, text=True, timeout=120, cwd=ROOT)

    def test_check_and_test_keep_examples(self):
        for tool in tools():
            for command in ('check', 'test'):
                p = self.run_tool(tool, command)
                self.assertEqual(p.returncode, 1, (tool, command, p.stdout, p.stderr))
                self.assertIn('E-TYP-040', p.stdout + p.stderr)

    def test_run_ignores_examples(self):
        for tool in tools():
            p = self.run_tool(tool, 'run')
            self.assertEqual(p.returncode, 0, (tool, p.stdout, p.stderr))
            self.assertNotIn('E-TYP-040', p.stdout + p.stderr)
            self.assertIn('hi', p.stdout)

    def test_coverage_reports_nothing_after_a_check_failure(self):
        for tool in tools():
            p = self.run_tool(tool, 'test', '--coverage')
            self.assertEqual(p.returncode, 1)
            self.assertNotIn('"kind": "coverage"', p.stdout + p.stderr)
            self.assertNotIn('coverage', p.stdout.lower().replace('e-typ', ''), (tool, p.stdout))


ARGS = '''import fortis.host { Console }

func main(console: Console, args: List[String]) {
  console.print("${args.count()}")
  for a in args {
    console.print("[${a}]")
  }
}

examples {
  test "ill-typed" {
    expect args() == 1
  }
}
'''

TESTED = '''import fortis.host { Console, Clock }

func greet() String => "hi"

func main(console: Console) {
  console.print(greet())
}

test "the clock is used by the test" (clock: Clock) {
  let t = clock.now()
  expect greet() == "hi"
}
'''


class CommandLines(unittest.TestCase):
    """D-923, D-924 and D-925 on both command lines."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()

    def tearDown(self):
        self.dir.cleanup()

    def write(self, name, source):
        path = os.path.join(self.dir.name, name)
        Path(path).write_text(source)
        return path

    def run_cmd(self, *args):
        return subprocess.run([*args], capture_output=True, text=True, timeout=180, cwd=ROOT)

    def test_program_arguments_are_never_options(self):
        path = self.write('args.ft', ARGS)
        words = ['x', '--tests', '--help', '--format', '--lint-level']
        expected = '5\n' + ''.join(f'[{w}]\n' for w in words)
        runs = [[str(FORTIS), 'run', '--format', 'text', path, '--', *words],
                [str(FORTIS), 'run', '--format', 'text', path, *words]]
        if FORTISC.exists():
            runs.append([str(FORTISC), 'vm', '--stdout', '--format', 'text', path, '--', *words])
        for argv in runs:
            p = self.run_cmd(*argv)
            self.assertEqual((p.returncode, p.stdout), (0, expected), (argv, p.stderr))
        p = self.run_cmd(str(FORTIS), 'run', path, '--', 'x', 'y')
        self.assertEqual(p.stdout, '2\n[x]\n[y]\n', p.stderr)

    def test_a_missing_format_value_is_an_invalid_invocation(self):
        path = self.write('args.ft', ARGS)
        p = self.run_cmd(str(FORTIS), 'run', path, '--format')
        self.assertEqual(p.returncode, 2, p.stderr)
        self.assertNotIn('Traceback', p.stderr)

    def test_strict_imports_are_judged_with_the_tests_in_place(self):
        path = self.write('tested.ft', TESTED)
        for tool in tools():
            for command in (['check'], ['test']):
                p = self.run_cmd(*tool, *command, '--lint-level', 'strict', path)
                self.assertEqual(p.returncode, 0, (tool, command, p.stdout, p.stderr))
            command = ['run'] if tool[0] == str(FORTIS) else ['vm', '--stdout']
            p = self.run_cmd(*tool, *command, '--lint-level', 'strict', path)
            self.assertEqual((p.returncode, p.stdout), (0, 'hi\n'), (tool, p.stderr))
            self.assertNotIn('E-NAM-007', p.stderr)

    def test_every_target_is_checked_and_tested(self):
        good = self.write('good.ft', 'pure func one() Int => 1\n\ntest "one" { expect one() == 1 }\n')
        bad = self.write('bad.ft', 'func f() Int => "x"\n')
        failing = self.write('failing.ft', 'pure func one() Int => 1\n\ntest "two" { expect one() == 2 }\n')
        for tool in tools():
            p = self.run_cmd(*tool, 'check', '--format', 'text', good, bad)
            self.assertEqual(p.returncode, 1, (tool, p.stdout, p.stderr))
            self.assertIn('E-TYP-040', p.stdout + p.stderr)
            p = self.run_cmd(*tool, 'test', '--format', 'text', good, failing)
            self.assertEqual(p.returncode, 1, (tool, p.stdout, p.stderr))
            self.assertIn(f'{good}: 1 passed, 0 failed\n', p.stdout)
            self.assertIn(f'{failing}: 0 passed, 1 failed\n', p.stdout)
            p = self.run_cmd(*tool, 'test', '--format', 'text', good)
            self.assertEqual(p.stdout.splitlines()[-1], '1 passed, 0 failed', (tool, p.stdout))


if __name__ == '__main__':
    unittest.main()
