"""D-893 and D-894: a single file under a program command is judged without its test syntax; coverage needs a run."""
import support
import json
import re
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
FORTIS = ROOT / 'bin/fortis'
# The reference command runs through this interpreter: Windows cannot execute the script itself (X-1241).
REFERENCE = [sys.executable, str(FORTIS)]
FORTISC = ROOT / 'compiler/target/release' / ('fortisc.exe' if os.name == 'nt' else 'fortisc')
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
    out = [list(REFERENCE)]
    if FORTISC.exists():
        out.append([str(FORTISC)])
    return out


class ProgramCommands(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.file = os.path.join(self.dir.name, 'ex.ft')
        Path(self.file).write_text(SOURCE, encoding='utf-8', newline='')

    def tearDown(self):
        self.dir.cleanup()

    def run_tool(self, tool, *args):
        return subprocess.run([*tool, *args, self.file], capture_output=True, text=True, timeout=120, cwd=ROOT, encoding='utf-8')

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
            self.assertNotIn('"kind":"coverage"', p.stdout + p.stderr)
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
        Path(path).write_text(source, encoding='utf-8', newline='')
        return path

    def run_cmd(self, *args):
        return subprocess.run([*args], capture_output=True, text=True, timeout=180, cwd=ROOT, encoding='utf-8')

    def test_program_arguments_are_never_options(self):
        path = self.write('args.ft', ARGS)
        words = ['x', '--tests', '--help', '--format', '--lint-level']
        expected = '5\n' + ''.join(f'[{w}]\n' for w in words)
        runs = [[*REFERENCE, 'run', '--format', 'text', path, '--', *words],
                [*REFERENCE, 'run', '--format', 'text', path, *words]]
        if FORTISC.exists():
            runs.append([str(FORTISC), 'vm', '--stdout', '--format', 'text', path, '--', *words])
        for argv in runs:
            p = self.run_cmd(*argv)
            self.assertEqual((p.returncode, p.stdout), (0, expected), (argv, p.stderr))
        p = self.run_cmd(*REFERENCE, 'run', path, '--', 'x', 'y')
        self.assertEqual(p.stdout, '2\n[x]\n[y]\n', p.stderr)

    def test_a_file_of_statements_alone_is_refused_alike(self):
        # D-1731, D-1756 (LR 4.2): a file is a module, on both checkers and the query database: statements alone are
        # E-SYN-000 at the first statement, a lambda's misordered modifiers among them too
        querydb = ROOT / 'compiler/target/release/fortis-query-db'
        for name, source in (('alone.ft', 'let x = 1\n'), ('frag.ft', 'let g = try pure fn() Int => 1\ndiscard g\n')):
            path = self.write(name, source)
            outs = []
            for tool in tools():
                for command in ('check', 'test'):
                    p = self.run_cmd(*tool, command, '--format', 'json', path)
                    self.assertEqual(p.returncode, 1, (tool, command, p.stdout, p.stderr))
                    outs.append([json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith('{') and '"class"' in l])
            if querydb.exists():
                p = self.run_cmd(str(querydb), 'records', path)
                outs.append([json.loads(l) for l in p.stdout.splitlines()])
            for records in outs:
                self.assertEqual([(r['code'], r['line'], r['column'], r['fields']['found_token']) for r in records],
                                 [('E-SYN-000', 1, 1, 'let')], (name, outs))

    def test_a_missing_format_value_is_an_invalid_invocation(self):
        path = self.write('args.ft', ARGS)
        p = self.run_cmd(*REFERENCE, 'run', path, '--format')
        self.assertEqual(p.returncode, 2, p.stderr)
        self.assertNotIn('Traceback', p.stderr)

    def test_strict_imports_are_judged_with_the_tests_in_place(self):
        path = self.write('tested.ft', TESTED)
        for tool in tools():
            for command in (['check'], ['test']):
                p = self.run_cmd(*tool, *command, '--lint-level', 'strict', path)
                self.assertEqual(p.returncode, 0, (tool, command, p.stdout, p.stderr))
            command = ['run'] if tool == REFERENCE else ['vm', '--stdout']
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


FAILING = '''import fortis.host { Console }

error Bad {
  code: "run.bad"
  payload { n: Int }
  message: "bad ${n}"
}

try func half(n: Int) Int {
  if n % 2 == 1 {
    fail Bad(n: n)
  }
  return n / 2
}

try func main(console: Console, args: List[String]) {
  console.print("args ${args.count()} | kept")
  log.info("halving", n: 3)
  let w = half(3) catch e {
    report annotate(move e, "while halving three")
    recover 0
  }
  console.print("w ${w}")
  let x = half(5) or fail
  console.print("x ${x}")
}
'''

DEFECT = '''import fortis.host { Console }

func main(console: Console) {
  console.print("before")
  injectDefect("contract_violation")
}
'''


OBSERVED = ('error Bad {\n  code: "l.bad"\n  payload { zeta: Int, alpha: String }\n}\n\nobservation Trace {\n'
            '  alpha: Int                         required: all\n  zeta: Int                          required: all\n}\n\n'
            'observation Ev {\n  alpha: String<scalars: 0..64>      required: all\n  zeta: Int                          required: all\n}\n\n'
            '@observe(Trace)\nfunc work() Int {\n  capture zeta = 2\n  capture alpha = 1\n  return 0\n}\n\n'
            'try func main() {\n  discard work()\n  record Ev(zeta: 5, alpha: "a,zeta=9\\tq")\n'
            '  log.info("step", zeta: 2, alpha: "a\\nwarn: forged")\n  let v = 3\n  if v > 2 {\n    fail Bad(alpha: "x\\ny", zeta: v)\n  }\n}\n')

TEST_TEXT = ('func s() String => "a\\nFAIL forged\\tz"\n\nexamples {\n  test "ctl\\nPASS forged" {\n    expect s() == "x\\r"\n  }\n\n'
             '  test "ok" {\n    expect s() == s()\n  }\n}\n')


@unittest.skipUnless(FORTISC.exists(), 'the production tools are not built')
class TestText(unittest.TestCase):
    """D-1917 (X-1228, X-1285): a test result's text escapes its name and its evidence on `fortis test` and `fortisc
    test`, so a value cannot forge a result line."""

    def test_a_value_cannot_forge_a_result_line(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, 'tc.ft')
            Path(path).write_text(TEST_TEXT, encoding='utf-8', newline='')
            runs = [subprocess.run([*tool, 'test', '--format', 'text', path], capture_output=True, text=True, timeout=180, cwd=ROOT, encoding='utf-8')
                    for tool in tools()]
        want = 'FAIL ctl\\nPASS forged: expected == x\\r, actual a\\nFAIL forged\\tz (line 5)\nPASS ok\n'
        for p in runs:
            self.assertEqual((p.returncode, p.stderr, p.stdout), (1, want, '1 passed, 1 failed\n'))


@unittest.skipUnless(FORTISC.exists(), 'the production tools are not built')
class RunOnTheVm(unittest.TestCase):
    """D-59.3: `fortis run --vm` gives the program's own output, its records and its own status (D-59.2)."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()

    def tearDown(self):
        self.dir.cleanup()

    def run_both(self, source, *args):
        path = os.path.join(self.dir.name, 'prog.ft')
        Path(path).write_text(source, encoding='utf-8', newline='')
        run = lambda *extra: subprocess.run([*REFERENCE, 'run', *extra, '--format', 'json', path, '--', *args],
                                            capture_output=True, text=True, encoding='utf-8', timeout=180, cwd=ROOT)
        return run(), run('--vm')

    def test_the_vm_gives_the_interpreter_s_output_records_and_status(self):
        interp, vm = self.run_both(FAILING, 'one', '--tests')
        self.assertEqual(interp.returncode, 1, interp.stderr)
        self.assertEqual((vm.returncode, vm.stdout), (interp.returncode, interp.stdout), vm.stderr)
        self.assertEqual(vm.stdout, 'args 2 | kept\nw 0\n')
        records = [json.loads(line) for line in vm.stderr.splitlines()]
        self.assertEqual(records, [json.loads(line) for line in interp.stderr.splitlines()])
        self.assertEqual([r['kind'] for r in records], ['log', 'runtime-failure', 'runtime-failure'])
        self.assertEqual(records[1]['annotations'], ['while halving three'])
        self.assertEqual(records[2]['rule'], 'LANG-10-07')

    def test_a_defect_exits_three_on_both(self):
        interp, vm = self.run_both(DEFECT)
        self.assertEqual((interp.returncode, vm.returncode), (3, 3), (interp.stderr, vm.stderr))
        self.assertEqual(vm.stdout, 'before\n')
        [record] = [json.loads(line) for line in vm.stderr.splitlines()]
        self.assertEqual((record['kind'], record['class'], record['rule']), ('defect', 'contract_violation', 'LANG-10-06'))

    def test_the_text_lists_fields_in_declaration_order_on_both(self):
        # D-1755 (X-1227): a failure's payload in the order its error declares it, a log's fields as written; the
        # VM's text once sorted them; a value holding `,` and `=` does not move them
        source = ('error Bad {\n  code: "l.bad"\n  payload { zeta: Int, alpha: String }\n}\n\n'
                  'try func main() {\n  log.info("step", zeta: 2, alpha: "a,zeta=1")\n  let v = 3\n  if v > 2 {\n'
                  '    fail Bad(alpha: "x", zeta: v)\n  }\n}\n')
        path = os.path.join(self.dir.name, 'prog.ft')
        Path(path).write_text(source, encoding='utf-8', newline='')
        run = lambda *extra: subprocess.run([*REFERENCE, 'run', *extra, '--format', 'text', path],
                                            capture_output=True, text=True, encoding='utf-8', timeout=180, cwd=ROOT)
        interp, vm = run(), run('--vm')
        want = 'info: step (zeta: 2, alpha: a,zeta=1)\nfailure l.bad in main at prog.ft:10 (zeta: 3, alpha: x)\n'
        # the file is shown as every record shows it: relative inside the checkout, by its name outside
        shown = lambda p: re.sub(r' at \S*prog\.ft:', ' at prog.ft:', p.stderr)
        self.assertEqual((interp.returncode, shown(interp)), (1, want))
        self.assertEqual((vm.returncode, shown(vm)), (1, want))
        self.assertEqual(interp.stderr, vm.stderr)

    def test_control_characters_are_escaped_in_the_text_on_both(self):
        # D-1759 (X-1228): a payload, a message, a note, a log message and a log field keep their control characters in
        # the JSON record, and the text escapes them, so no record's text breaks a line or forges another's
        source = ('error Bad {\n  code: "r.bad"\n  payload { who: String }\n  message: "bad ${who}"\n}\n\n'
                  'try func main() {\n  log.warn("one\\ntwo", who: "x\\ty")\n  let v = 3\n  if v > 2 {\n'
                  '    fail annotate(Bad(who: "a\\nfailure forged"), "esc \\0 end")\n  }\n}\n')
        path = os.path.join(self.dir.name, 'prog.ft')
        Path(path).write_text(source, encoding='utf-8', newline='')
        run = lambda *extra: subprocess.run([*REFERENCE, 'run', *extra, '--format', 'text', path],
                                            capture_output=True, text=True, encoding='utf-8', timeout=180, cwd=ROOT)
        want = ('warn: one\\ntwo (who: x\\ty)\n'
                'failure r.bad in main at prog.ft:11 (who: a\\nfailure forged): bad a\\nfailure forged\n  note: esc \\0 end\n')
        for p in (run(), run('--vm')):
            self.assertEqual((p.returncode, re.sub(r' at \S*prog\.ft:', ' at prog.ft:', p.stderr)), (1, want))
        as_json = subprocess.run([*REFERENCE, 'run', '--format', 'json', path], capture_output=True, text=True, encoding='utf-8', timeout=180, cwd=ROOT)
        records = [json.loads(line) for line in as_json.stderr.splitlines()]
        self.assertEqual(records[0]['message'], 'one\ntwo')
        self.assertEqual(records[1]['payload'], {'who': 'a\nfailure forged'})

    def test_the_harness_record_lines_never_break(self):
        # D-1916 (X-1285): `fortisc vm F --stdout` writes each harness `record:` line whole, every value escaped, and a
        # log's fields in the order its statement writes them
        source = ('error Bad {\n  code: "r.bad"\n  payload { who: String, n: Int }\n  message: "bad ${who}"\n}\n\n'
                  'try func main() {\n  log.info("step", zeta: 2, alpha: "a\\tb")\n  let v = 3\n  if v > 2 {\n'
                  '    fail annotate(Bad(who: "a \\"q\\"\\nline2", n: v), "second\\tnote")\n  }\n}\n')
        path = os.path.join(self.dir.name, 'prog.ft')
        Path(path).write_text(source, encoding='utf-8', newline='')
        p = subprocess.run([str(FORTISC), 'vm', path, '--stdout'], capture_output=True, text=True, timeout=180, cwd=ROOT, encoding='utf-8')
        self.assertEqual(p.returncode, 1, p.stderr)
        lines = [l for l in p.stderr.splitlines() if l.startswith('record: ')]
        self.assertEqual([l.split('; ')[0] for l in lines], ['record: kind=log', 'record: kind=runtime-failure'], p.stderr)
        self.assertIn('fields={"zeta": "2", "alpha": "a\\tb"}', lines[0])
        self.assertIn('message=bad a "q"\\nline2;', lines[1])
        self.assertIn('payload=who=a "q"\\nline2,n=3;', lines[1])
        self.assertIn('annotations=second\\tnote;', lines[1])
        self.assertFalse([c for l in p.stderr.splitlines() for c in l if c != '\t' and ord(c) < 0x20 or c == '\t' and l.startswith('record: ')])

    def test_every_record_kind_is_written_as_text_alike(self):
        # D-1915 (X-1285): `fortis run --vm --format text` writes every kind of record in the words and field order
        # `fortis run` writes it, never as its JSON: observation frames and events in capture order, task lifecycle
        # and completion, audit and buffer overflow; a program's text escaped (D-1917)
        path = os.path.join(self.dir.name, 'prog.ft')
        Path(path).write_text(OBSERVED, encoding='utf-8', newline='')
        env = dict(os.environ, FORTIS_TELEMETRY='permit-all')
        run = lambda target, *extra: subprocess.run([*REFERENCE, 'run', *extra, '--format', 'text', target],
                                                    capture_output=True, text=True, timeout=180, cwd=ROOT, env=env, encoding='utf-8')
        # each process keys its own secret fingerprints (Platform 8.1); the file is shown as every record shows it
        shown = lambda p: re.sub(r'Secret\([0-9a-f]{8}\)', 'Secret(_)', re.sub(r' at \S*prog\.ft:', ' at prog.ft:', p.stderr))
        want = ('frame Trace of work [success]: zeta=2, alpha=1\nevent Ev: zeta=5, alpha=a,zeta=9\\tq\n'
                'info: step (zeta: 2, alpha: a\\nwarn: forged)\nfailure l.bad in main at prog.ft:29 (zeta: 3, alpha: x\\ny)\n')
        for p in (run(path), run(path, '--vm')):
            self.assertEqual((p.returncode, shown(p)), (1, want))
        kinds = {'exec_cancel_unstarted_owned.ft': 'task hold: not_started\ntask work: not_started\n',
                 'exec_defect_detached.ft': 'task broken#1 completed: Defect\n',
                 'exec_secret_reveal_audit.ft': 'audit secret.reveal Secret(_) at conformance/programs/exec_secret_reveal_audit.ft:11\n',
                 'exec_observation_overflow.ft': 'observation buffer overflow: bound 1000, 201 record(s) dropped\n'}
        # the run's records, not the check's warnings before it, which `fortis run` gives and `--vm` leaves out (a
        # program whose pooled work holds a `Shared` handle is named by E-INT-004; D-3048)
        ran = lambda p: re.sub(r'(?m)^\S+:\d+:\d+: warning .*\n(?:    .*\n)*', '', shown(p))
        for name, line in kinds.items():
            target = os.path.join('conformance', 'programs', name)
            interp, vm = run(target), run(target, '--vm')
            self.assertEqual((vm.returncode, ran(vm)), (interp.returncode, ran(interp)), name)
            self.assertIn(line, shown(vm), name)
            self.assertFalse([l for l in vm.stderr.splitlines() if l.startswith('{')], name)

    def combined(self, source, fmt, *extra, env=None):
        """`fortis run` and `fortis run --vm` of `source`, standard output and standard error on one pipe, as a
        terminal or a log shows them: (interpreter, vm), each (status, bytes)."""
        path = os.path.join(self.dir.name, 'prog.ft')
        Path(path).write_bytes(source.encode('utf-8'))
        run = lambda *more: subprocess.run([*REFERENCE, 'run', *more, '--format', fmt, path, *extra], stdout=subprocess.PIPE,
                                           stderr=subprocess.STDOUT, timeout=180, cwd=ROOT, env=env)
        # the file as every record shows it: relative inside the checkout, by its name outside, absolute for a refusal
        shown = lambda p: (p.returncode, re.sub(rb'[^\s"]*prog\.ft', b'prog.ft', p.stdout))
        return shown(run()), shown(run('--vm'))

    def test_console_lines_and_records_keep_the_program_s_order(self):
        # X-1296 (LR 15; D-1959, D-1734): the VM writes each line and record when the program writes it, as the
        # interpreter and native code do, in text and in JSON, from main and from a task
        source = ('import fortis.host { Console }\n\nasync func step(console: Shared[Console]) Int {\n  console.print("task")\n'
                  '  log.warn("in task")\n  return 1\n}\n\nasync func both(console: Shared[Console]) Int {\n  scope tasks {\n'
                  '    let t = tasks.launch(step(console))\n    let n = await t\n    return n\n  }\n}\n\n'
                  'async func main(out: Console) {\n  let console = Shared.create(move out)\n  log.info("first")\n'
                  '  console.print("second")\n  let n = await both(console)\n  log.info("third", n: n)\n  console.print("fourth")\n}\n')
        for fmt in ('text', 'json'):
            interp, vm = self.combined(source, fmt)
            self.assertEqual(vm, interp, fmt)
        self.assertEqual(interp, (0, b'{"function":"main","kind":"log","level":"info","message":"first","rule":"LANG-13-04"}\nsecond\ntask\n'
                                     b'{"function":"step","kind":"log","level":"warn","message":"in task","rule":"LANG-13-04"}\n'
                                     b'{"fields":{"n":"1"},"function":"main","kind":"log","level":"info","message":"third","rule":"LANG-13-04"}\nfourth\n'))
        env = dict(os.environ, FORTIS_TELEMETRY='permit-all')
        events = os.path.join('conformance', 'programs', 'exec_record_event.ft')
        Path(os.path.join(self.dir.name, 'prog.ft')).write_text(Path(ROOT, events).read_text(encoding='utf-8'), encoding='utf-8', newline='')
        interp, vm = self.combined(Path(ROOT, events).read_text(encoding='utf-8'), 'text', env=env)
        self.assertEqual(vm, interp)
        self.assertEqual(vm, (0, b'event Sample: value=1\nevent Sample: value=2\nevent Sample: value=3\ndone\n'))

    def test_a_dynamic_check_and_a_missing_main_say_why_alike(self):
        # X-1296 (D-1958): what the interpreter writes when a dynamic check stops the program, the VM writes, after what
        # the program wrote before it; a module with no `main` is that check
        unhashable = ('import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print("before")\n'
                      '  let mut key: Map[Int, Int] = Map.default()\n  key.set(1, 2)\n'
                      '  let mut outer: Map[Map[Int, Int], Int] = Map.default()\n  outer.set(move key, 3)\n}\n')
        for source, want in ((unhashable, b'before\ndynamic check failed: {1: 2} is not Hashable\n'),
                             ('func one() Int => 1\n\ntest "one" {\n  expect one() == 1\n}\n', b'dynamic check failed: no main\n')):
            for fmt in ('text', 'json'):
                interp, vm = self.combined(source, fmt)
                self.assertEqual((interp, vm), ((2, want), (2, want)), fmt)

    def test_a_program_that_does_not_run_says_so_alike(self):
        # a check refusal: its records, then `fortis run`'s line, and no harness line (X-1296)
        interp, vm = self.combined('func main() {\n  let x: Int = "a"\n}\n', 'text')
        self.assertEqual(vm, interp)
        self.assertEqual(vm[0], 1)
        self.assertTrue(vm[1].endswith(b'prog.ft: 1 finding; not run\n'), vm)
        self.assertNotIn(b'observed:', vm[1])

    def test_line_separators_and_codes_are_escaped_one_way(self):
        # X-1295 (D-1961, D-1962): a program's text, an error's code included, escapes every control character and
        # U+2028 and U+2029 in the text; the JSON is the interpreter's bytes on the VM, one line per record
        source = ('import fortis.host { Console }\n\nerror Bad {\n  code: "x.\x1b[2J\x85FAIL forged"\n  payload { who: String }\n}\n\n'
                  'try func main(console: Console) {\n  log.info("a b", zeta: "z ", alpha: "é")\n  console.print("mid")\n'
                  '  fail Bad(who: "w x")\n}\n')
        for fmt in ('text', 'json'):
            interp, vm = self.combined(source, fmt)
            self.assertEqual(vm, interp, fmt)
            self.assertEqual(interp[0], 1)
            # no reader finds a line the program's text made: `str.splitlines` breaks at U+2028, U+2029 and NEL too
            self.assertEqual(len(interp[1].decode().splitlines()), 3, interp)
        self.assertTrue(interp[1].isascii(), interp)
        self.assertEqual(interp[1].split(b'\n')[2],
                         b'{"annotations":[],"cause":[],"code":"x.\\u001b[2J\\u0085FAIL forged","kind":"runtime-failure","message":"",'
                         b'"origin":{"file":"prog.ft","function":"main","line":11,"module":"main"},"payload":{"who":"w\\u2028x"},'
                         b'"reported_by":"main","rule":"LANG-10-07"}')
        interp, _ = self.combined(source, 'text')
        self.assertEqual(interp[1], b'info: a\\u{2028}b (zeta: z\\u{2029}, alpha: \xc3\xa9)\nmid\n'
                                    b'failure x.\\u{1b}[2J\\u{85}FAIL forged in main at prog.ft:11 (who: w\\u{2028}x)\n')

    def test_a_property_s_inputs_are_written_in_its_parameters_order(self):
        # D-1960: `fortis test` and `fortisc test` write a property's failing input as the property declares it
        path = os.path.join(self.dir.name, 'prop.ft')
        Path(path).write_text('func same(n: Int) Int => n\nproperty "order" forall (zeta: Int<1..2>, alpha: Int<1..2>) {\n'
                              '  expect same(zeta) == 0\n}\n', encoding='utf-8', newline='')
        args = ['--format', 'text', '--seed', '1', '--cases', '1', '--shrink-budget', '2', path]
        runs = [subprocess.run([*tool, 'test', *args], capture_output=True, text=True, timeout=180, cwd=ROOT, encoding='utf-8') for tool in tools()]
        for p in runs:
            self.assertEqual(p.returncode, 1, p.stderr)
            self.assertIn('shrinks from {"zeta": 2, "alpha": 1}): {"zeta": 1, "alpha": 1}\n', p.stderr)
        self.assertEqual(runs[0].stderr, runs[1].stderr)

    def test_one_program_only(self):
        p = subprocess.run([*REFERENCE, 'run', '--vm', 'a.ft', 'b.ft'], capture_output=True, text=True, encoding='utf-8', timeout=60, cwd=ROOT)
        # `b.ft` is the program's first argument, so the program `a.ft` does not exist: an invalid invocation
        self.assertEqual(p.returncode, 2, p.stderr)


if __name__ == '__main__':
    unittest.main()
