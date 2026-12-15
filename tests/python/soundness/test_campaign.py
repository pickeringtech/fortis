"""The campaign spread over worker processes (D-2253): derivations are dealt out by index, the results taken in
derivation order, so cases.jsonl, the report, the findings' numbers and their reductions equal those of the same
derivations judged one after another; a deadline ends both alike. The judge here is a stand-in, so no checker,
interpreter or native build runs."""
import io
import json
import os
import tempfile
import time
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import support  # noqa: F401
import parallel
import soundness_check as check
import soundness_gen as gen

FORK = parallel.start_method() == 'fork'


def judge(self, program, source=None, native=None):
    """A stand-in for Runner.judge, decided by the program alone: the earlier derivations take longest, so a pool
    finishes them out of order; derivation 5 and the next of its family are rejected by one checker only, a finding.
    Every backend shows what the construction entails."""
    time.sleep(0.004 * ((20 - program.index) % 6))
    source = program.source() if source is None else source
    if program.violation:
        checks = {name: check.Observation(1, codes=(program.violation.code,)) for name in ('python', 'rust')}
        return checks, {}, None
    checks = {'python': check.Observation(0, stdout=''), 'rust': check.Observation(0, stdout='')}
    if program.index in (5, 5 + len(gen.FAMILIES)):
        checks['rust'] = check.Observation(1, codes=('E-TYP-040',))
    want = program.expected()
    failures = tuple({'code': code, 'payload': payload or {}} for code, payload in want.failures)
    executions = {b: check.Observation(want.status, stdout=want.stdout, failures=failures) for b in check.BACKENDS}
    return checks, executions, check.Observation(0)


def expiring(at):
    """A judge whose deadline ends the campaign at derivation `at`'s first variant."""
    def j(self, program, source=None, native=None):
        if program.index == at and program.violation is not None:
            raise check.BudgetExpired
        return judge(self, program, source, native)
    return j


def campaign(directory, *args, judge_with=judge):
    with patch.object(check.Runner, 'judge', judge_with), redirect_stdout(io.StringIO()) as out:
        code = check.main(['--out', str(directory), '--binary', str(Path(directory) / 'missing'), *args])
    return code, out.getvalue()


def outputs(directory):
    """Every file a campaign wrote, its durations left out and its own directory's name replaced."""
    def plain(value):
        if isinstance(value, dict):
            return {k: None if k == 'seconds' else plain(v) for k, v in value.items()}
        if isinstance(value, list):
            return [plain(v) for v in value]
        if isinstance(value, str):
            return value.replace(check.portable_path(directory), '<out>')
        return value
    d = Path(directory)
    files = {}
    for path in sorted(d.rglob('*')):
        if path.is_file() and path.name != 'missing':
            text = path.read_text(encoding='utf-8')
            if path.suffix == '.json':
                text = plain(json.loads(text))
            elif path.suffix == '.jsonl':
                text = [plain(json.loads(line)) for line in text.splitlines()]
            files[path.relative_to(d).as_posix()] = text
    return files


class Workers(unittest.TestCase):
    @unittest.skipUnless(FORK, 'the stand-in judge reaches forked workers only')
    def test_workers_write_the_campaign_one_process_writes(self):
        with tempfile.TemporaryDirectory() as one, tempfile.TemporaryDirectory() as many:
            code1, out1 = campaign(one, '--cases', '16', '--jobs', '1')
            code4, out4 = campaign(many, '--cases', '16', '--jobs', '4')
            a, b = outputs(one), outputs(many)
        self.assertEqual((code1, code4), (1, 1))         # the finding is not a known one
        self.assertEqual(a, b)
        report = a['report.json']
        self.assertEqual(report['completed_derivations'], 16)
        self.assertEqual(report['programs'], sum(1 + len(gen.generate(749, i).variants()) for i in range(16)))
        self.assertEqual([f['path'] for f in report['findings']], ['<out>/finding-000/finding.json'])
        self.assertEqual(report['findings'][0]['occurrences'], 2)          # derivation 5 and the next of its family
        self.assertEqual([r['program']['index'] for r in a['cases.jsonl']],
                         [i for i in range(16) for _ in range(1 + len(gen.generate(749, i).variants()))])
        cases = [line for line in out4.splitlines() if line.startswith('case ')]
        self.assertEqual([int(line.split()[1][:-1]) for line in cases], list(range(16)))

    @unittest.skipUnless(FORK, 'the stand-in judge reaches forked workers only')
    def test_a_deadline_ends_both_at_the_same_program(self):
        with tempfile.TemporaryDirectory() as one, tempfile.TemporaryDirectory() as many:
            campaign(one, '--cases', '16', '--jobs', '1', judge_with=expiring(6))
            campaign(many, '--cases', '16', '--jobs', '4', judge_with=expiring(6))
            a, b = outputs(one), outputs(many)
        self.assertEqual(a, b)
        report = a['report.json']
        self.assertTrue(report['budget_exhausted'])
        self.assertEqual(report['completed_derivations'], 6)
        self.assertEqual(report['incomplete'], {'index': 6, 'violation': gen.generate(749, 6).variants()[0].violation.name})
        self.assertEqual(report['status'], 'FAIL')           # the finding at derivation 5

    def test_a_deadline_passed_before_the_first_derivation(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = check.Runner(Path(tmp), time.monotonic() - 1)
            self.assertEqual(list(check.in_process(runner, 749, 0, 4, runner.deadline)), [])
            if FORK:
                with patch.object(check.Runner, 'judge', judge):
                    self.assertEqual(list(check.in_workers(Path(tmp) / 'w', time.monotonic() - 1, Path(tmp) / 'x', 749, 0, 4, 3)), [])

    @unittest.skipUnless(FORK, 'the stand-in judge reaches forked workers only')
    def test_derivations_are_dealt_by_index_and_taken_in_order(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(check.Runner, 'judge', judge):
            deadline = time.monotonic() + 60
            got = [(e[0], e[1].index if e[0] == 'program' else e[1]) for e in
                   check.in_workers(Path(tmp) / 'w', deadline, Path(tmp) / 'x', 749, 3, 9, 4)]
            want = [(e[0], e[1].index if e[0] == 'program' else e[1]) for e in
                    check.in_process(check.Runner(Path(tmp) / 'one', deadline), 749, 3, 9, deadline)]
        self.assertEqual(got, want)
        self.assertEqual([i for kind, i in got if kind == 'end'], list(range(3, 12)))

    @unittest.skipUnless(FORK, 'the stand-in judge reaches forked workers only')
    def test_each_worker_judges_in_a_directory_of_its_own(self):
        seen = []

        def where(self, program, source=None, native=None):
            time.sleep(0.03)
            return {'python': check.Observation(0, stdout=str(self.path)), 'rust': check.Observation(0)}, {}, None
        with tempfile.TemporaryDirectory() as tmp, patch.object(check.Runner, 'judge', where):
            for e in check.in_workers(Path(tmp) / 'w', time.monotonic() + 60, Path(tmp) / 'x', 749, 0, 12, 3):
                if e[0] == 'program':
                    seen.append(e[2]['checks']['python']['stdout'])
        folders = {os.path.dirname(s) for s in seen}
        self.assertTrue(1 <= len(folders) <= 3, folders)
        for s in seen:
            self.assertRegex(os.path.basename(s), r'^soundness_\d+\.ft$')
            self.assertEqual(os.path.basename(os.path.dirname(s)), 'worker-' + os.path.basename(s)[len('soundness_'):-3])

    def test_jobs_come_from_the_option_or_the_gate(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(check, 'in_workers') as workers, \
                patch.dict(os.environ, {'FORTIS_JOBS': '3'}):
            workers.return_value = iter(())
            campaign(tmp, '--cases', '2')
            self.assertEqual(workers.call_args.args[-1], 3)
            workers.reset_mock()
            campaign(tmp, '--cases', '2', '--jobs', '1')
            workers.assert_not_called()
            campaign(tmp, '--case', '4', '--jobs', '8')   # one derivation: judged here
            workers.assert_not_called()

    def test_one_case_builds_native_and_a_campaign_samples_it(self):
        seen = []

        def asked(self, program, source=None, native=None):
            seen.append(native)
            return judge(self, program, source, native)
        with tempfile.TemporaryDirectory() as tmp:
            campaign(tmp, '--case', '3', '--jobs', '1', judge_with=asked)
            self.assertEqual(seen, [True] * (1 + len(gen.generate(749, 3).variants())))   # a replay builds native
            seen.clear()
            campaign(tmp, '--cases', '2', '--jobs', '1', judge_with=asked)
            self.assertEqual(set(seen), {None})                                           # the Runner decides
            report = json.loads(Path(tmp, 'report.json').read_text(encoding='utf-8'))
            self.assertFalse(report['thorough'])
            self.assertEqual(report['native_built'] + report['native_skipped'], report['accepted'])
            campaign(tmp, '--cases', '1', '--jobs', '1', '--thorough', judge_with=asked)
            self.assertTrue(json.loads(Path(tmp, 'report.json').read_text(encoding='utf-8'))['thorough'])

    def test_a_short_campaign_of_every_family_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            code, _ = campaign(tmp, '--cases', str(len(gen.FAMILIES)), '--jobs', '1', judge_with=expiring(2))
            report = json.loads(Path(tmp, 'report.json').read_text(encoding='utf-8'))
            self.assertEqual(code, 1)
            self.assertIn('every construction family', report['error'])
            code, out = campaign(tmp, '--cases', '3', '--jobs', '1', judge_with=expiring(1))
            self.assertIn('ended the campaign after 1 of its 3 derivations', out)


if __name__ == '__main__':
    unittest.main()
