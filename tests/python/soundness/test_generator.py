"""Construction, single-premise mutation, reduction and independent observations (X-775)."""
import dataclasses
import random
import tempfile
import time
import unittest
import unittest.mock
from pathlib import Path

import support
import soundness_gen as gen
import soundness_check as check


class Generator(unittest.TestCase):
    def test_seed_replays_source_and_derivation(self):
        for i in range(24):
            self.assertEqual(gen.generate(749, i), gen.generate(749, i))

    def test_cycle_covers_every_family_and_variants_name_one_rule(self):
        programs = [gen.generate(749, i) for i in range(len(gen.FAMILIES))]
        self.assertEqual({p.family for p in programs}, set(gen.FAMILIES))
        for p in programs:
            self.assertTrue(p.derivation())
            variants = p.variants()
            self.assertTrue(variants)
            for v in variants:
                self.assertTrue(v.violation.rule.startswith('LANG-'))
                self.assertTrue(v.violation.code.startswith('E-'))
                self.assertTrue(v.violation.premise)
                self.assertNotEqual(v.source(), p.source())
                self.assertEqual(v.expr, p.expr)

    @support.forall(lambda r: gen.integer(r, r.randrange(8)), cases=200, seed=775)
    def test_expression_derivation_bounds_its_value(self, expr):
        self.assertLessEqual(expr.low, expr.value)
        self.assertLessEqual(expr.value, expr.high)
        self.assertGreaterEqual(expr.low, -(2**63))
        self.assertLess(expr.high, 2**63)
        self.assertEqual(expr.type, 'Int')

    def test_fixed_seed_valid_programs_pass_reference(self):
        from execute_check import static_records
        for i in range(2 * len(gen.FAMILIES)):
            p = gen.generate(749, i)
            with self.subTest(family=p.family):
                self.assertEqual(static_records('generated.ft', p.source()), [])

    @unittest.skipUnless(check.FORTISC.is_file(), 'Rust checks run after the build in the soundness gate step')
    def test_fixed_seed_valid_programs_pass_production(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = check.Runner(Path(tmp), deadline=time.monotonic() + 30)
            for i in range(2 * len(gen.FAMILIES)):
                p = gen.generate(749, i)
                with self.subTest(family=p.family):
                    obs = runner.check_source(p.source(), 'rust')
                    self.assertEqual(obs.codes, ())
                    self.assertEqual(obs.status, 0)
                    self.assertIsNone(obs.problem)


class Reducer(unittest.TestCase):
    def test_keeps_family_violation_and_failure_predicate(self):
        p = gen.generate(749, 0).variants()[0]
        r = check.reduce_program(p, lambda q: q.expr.value >= 0, time.monotonic() + 1)
        self.assertEqual(r.program.family, p.family)
        self.assertEqual(r.program.violation, p.violation)
        self.assertGreaterEqual(r.program.expr.value, 0)
        self.assertLessEqual(len(r.program.source()), len(p.source()))

    def test_cannot_shrink_into_a_different_failure(self):
        p = gen.generate(749, 0)
        r = check.reduce_program(p, lambda q: False, time.monotonic() + 1)
        self.assertEqual(r.program, p)

    def test_first_native_build_has_the_cold_cache_deadline(self):
        # D-1068: the campaign's first native build compiles the runtime into a cold cache; it gets its own deadline,
        # and the builds after one that finished get the ordinary one
        with tempfile.TemporaryDirectory() as directory:
            runner = check.Runner(Path(directory), deadline=time.monotonic() + 3600, build_seconds=60, cold_build_seconds=300)
            limits = []

            def fake(argv, seconds, env=None):
                limits.append(round(seconds))
                return check.Observation(0, argv=tuple(argv))

            with unittest.mock.patch.object(check, 'command', fake):
                runner.run(['build'], build=True)
                runner.run(['build'], build=True)
                runner.run(['run'])
            self.assertEqual(limits, [300, 60, 20])

    def test_a_cold_build_that_times_out_keeps_the_cold_deadline(self):
        with tempfile.TemporaryDirectory() as directory:
            runner = check.Runner(Path(directory), deadline=time.monotonic() + 3600, build_seconds=60, cold_build_seconds=300)
            limits = []

            def fake(argv, seconds, env=None):
                limits.append(round(seconds))
                return check.Observation(None, problem='timeout', argv=tuple(argv))

            with unittest.mock.patch.object(check, 'command', fake):
                runner.run(['build'], build=True)
                runner.run(['build'], build=True)
            self.assertEqual(limits, [300, 300])

    def test_deadline_is_reported(self):
        p = gen.generate(749, 0)
        r = check.reduce_program(p, lambda q: self.fail('called after deadline'), time.monotonic() - 1)
        self.assertTrue(r.exhausted)
        self.assertEqual(r.program, p)

    def test_interrupted_attempt_keeps_progress_and_count(self):
        p = dataclasses.replace(gen.generate(749, 6), expr=gen.Expr('literal', 1234, 1234, 1234), depth=3)
        calls = 0
        def interrupted(candidate):
            nonlocal calls
            calls += 1
            if calls == 1:
                return True
            raise check.BudgetExpired
        r = check.reduce_program(p, interrupted, time.monotonic() + 1)
        self.assertTrue(r.exhausted)
        self.assertEqual(r.attempts, 2)
        self.assertEqual(r.program.expr.value, 0)
        self.assertEqual(r.program.depth, p.depth)

    def test_campaign_reports_interrupted_reduction_count(self):
        import io
        import json
        from contextlib import redirect_stdout
        from unittest.mock import patch
        p = dataclasses.replace(gen.generate(749, 0), expr=gen.Expr('literal', 1234, 1234, 1234))
        rejected = {name: check.Observation(1, codes=('E-TYP-040',)) for name in ('python', 'rust')}
        with tempfile.TemporaryDirectory() as directory, patch.object(check, 'Runner') as runner, \
             patch.object(gen, 'generate', return_value=p), \
             patch.object(check, 'command', return_value=check.Observation(0, stdout='revision\n')), \
             redirect_stdout(io.StringIO()):
            runner.return_value.judge.side_effect = [(rejected, {}, None), check.BudgetExpired(), check.BudgetExpired()]
            code = check.main(['--out', directory, '--binary', directory + '/missing', '--cases', '1', '--jobs', '1'])
            data = json.loads(Path(directory, 'finding-000/finding.json').read_text(encoding='utf-8'))
        self.assertEqual(code, 1)
        self.assertEqual(data['reduction'], {'attempts': 1, 'exhausted': True})
        self.assertEqual(data['reduced_source'], p.source())


class Comparison(unittest.TestCase):
    def test_failure_payload_preserves_scalar_types_and_ignores_object_key_order(self):
        def failure(value):
            return check.Observation(1, failures=({'code': 'broken', 'fields': {'value': value}},))
        for a, b in ((True, 1), (False, 0), (1, 1.0)):
            with self.subTest(a=a, b=b):
                self.assertIn('backend-disagreement', check.compare(gen.generate(749, 0), {},
                              {'interpreter': failure(a), 'vm': failure(b), 'native': failure(a)}))
        reordered = check.Observation(1, failures=({'fields': {'value': True}, 'code': 'broken'},))
        self.assertEqual(failure(True).behaviour(), reordered.behaviour())

    def test_ordinary_failure_agreement_is_not_an_internal_error(self):
        failure = check.Observation(1, failures=({'kind': 'runtime-failure', 'code': 'bad'},))
        self.assertEqual(check.compare(gen.generate(749, 0), {},
                         {name: failure for name in check.BACKENDS}), [])

    def test_wrong_code_is_detected_when_both_reject(self):
        p = gen.generate(749, 1).variants()[0]
        rejected = check.Observation(1, codes=('E-SYN-000',))
        self.assertIn('wrong-rejection', check.compare(p, {'python': rejected, 'rust': rejected}, {}))

    def test_saved_derivation_roundtrip_and_portable_replay(self):
        import json
        p = gen.generate(775, 12).variants()[0]
        self.assertEqual(check.decode_program(json.loads(json.dumps(check.encode_program(p)))), p)
        self.assertEqual(check.portable_path(support.ROOT / 'build/finding.json'), 'build/finding.json')

    def test_reduction_signature_preserves_the_disagreeing_backend(self):
        p = gen.generate(749, 0)
        a, b = check.Observation(0, stdout='1'), check.Observation(0, stdout='2')
        self.assertNotEqual(check.signature(p, {}, {'interpreter': a, 'vm': a, 'native': b}),
                            check.signature(p, {}, {'interpreter': a, 'vm': b, 'native': a}))

    def test_known_finding_requires_every_part_of_signature(self):
        import json
        import hashlib
        from unittest.mock import patch
        open_record = patch.object(check, 'defect_open', return_value=True)
        open_record.start()
        self.addCleanup(open_record.stop)
        p = gen.generate(749, 0).variants()[0]
        checks = {'python': check.Observation(0), 'rust': check.Observation(0)}
        sig = check.signature(p, checks, {})
        known = [{'family': p.family, 'violation': p.violation.name, 'defect': 'D-754',
                  'source_sha256': {'checker/literals.py': hashlib.sha256((support.ROOT / 'checker/literals.py').read_bytes()).hexdigest()},
                  'signature': json.loads(json.dumps(sig))}]
        self.assertEqual(check.known_finding(p, sig, known), 'D-754')
        checks['rust'] = check.Observation(1, codes=('E-TYP-040',))
        self.assertIsNone(check.known_finding(p, check.signature(p, checks, {}), known))
        known[0]['source_sha256']['checker/literals.py'] = 'changed'
        self.assertIsNone(check.known_finding(p, sig, known))

    def test_known_finding_expires_when_defect_is_fixed(self):
        from unittest.mock import patch
        import json
        with patch.object(Path, 'is_file', return_value=True), \
             patch.object(Path, 'read_text', return_value=json.dumps({'defects': [{'id': 'D-754', 'status': 'fixed'}]})):
            self.assertFalse(check.defect_open('D-754'))

    def test_agreement_is_not_a_typing_oracle(self):
        p = gen.generate(749, 0).variants()[0]
        accepted = check.Observation(0)
        self.assertIn('invalid-accepted', check.compare(p, {'python': accepted, 'rust': accepted}, {}))

    def test_codes_and_acceptance_both_matter(self):
        p = gen.generate(749, 0)
        for rust in (check.Observation(1, codes=('E-TYP-040',)),
                     check.Observation(1, codes=('E-REF-001',))):
            findings = check.compare(p, {'python': check.Observation(0), 'rust': rust}, {})
            self.assertIn('checker-disagreement', findings)

    def test_output_exit_failure_payload_and_crashes_matter(self):
        p = gen.generate(749, 0)
        good = check.Observation(0, stdout='3\n')
        for bad in (dataclasses.replace(good, stdout='4\n'),
                    dataclasses.replace(good, status=1),
                    dataclasses.replace(good, failures=({'code': 'x', 'fields': {'n': 1}},)),
                    dataclasses.replace(good, problem='timeout'),
                    dataclasses.replace(good, problem='internal-error')):
            got = check.compare(p, {}, {'interpreter': good, 'vm': good, 'native': bad})
            self.assertTrue(got)

    def test_identical_internal_errors_are_still_findings(self):
        bad = check.Observation(1, problem='internal-error')
        self.assertIn('backend-error', check.compare(gen.generate(749, 0), {},
                      {name: bad for name in ('interpreter', 'vm', 'native')}))

    def test_failure_normalisation_keeps_semantic_fields(self):
        a = {'kind': 'runtime-failure', 'code': 'bad', 'fields': {'file': 'user.txt', 'n': 3},
             'site': {'file': '/tmp/a.ft', 'line': 4, 'column': 1}}
        b = {**a, 'site': {'file': 'a.ft', 'line': 4, 'column': 1}}
        self.assertEqual(check.failure_value(a), check.failure_value(b))
        self.assertNotEqual(check.failure_value(a), check.failure_value({**a, 'fields': {'n': 4}}))

    def test_child_timeout_is_an_observation(self):
        import sys
        obs = check.command([sys.executable, '-c', 'import time; time.sleep(10)'], 0.05)
        self.assertEqual(obs.problem, 'timeout')

    def test_a_childs_deadline_stops_the_processes_below_it(self):
        # D-2215: the whole tree, on every host: the process group on POSIX, `taskkill /T` on Windows
        import os
        import sys
        grandchild = ('import sys, time\nopen(sys.argv[1], "wb").close()\ntime.sleep(4)\n'
                      'open(sys.argv[2], "wb").close()\n')
        child = 'import subprocess, sys\nsubprocess.run([sys.executable, "-c"] + sys.argv[1:])\n'
        with tempfile.TemporaryDirectory() as tmp:
            started, finished = os.path.join(tmp, 'started'), os.path.join(tmp, 'finished')
            begun = time.monotonic()
            obs = check.command([sys.executable, '-c', child, grandchild, started, finished], 2.0)
            self.assertEqual(obs.problem, 'timeout')
            if not os.path.exists(started):
                self.skipTest('this machine did not start the grandchild within the deadline')
            time.sleep(max(0.0, 5.0 - (time.monotonic() - begun)))
            self.assertFalse(os.path.exists(finished), 'the grandchild outlived its parent\'s deadline')

    def test_malformed_failure_record_is_a_backend_error(self):
        for text in ('{truncated', '{"code":', '["not a record"]'):
            with self.subTest(stderr=text):
                observed = check.runtime(check.Observation(0, stderr=text))
                self.assertEqual(observed.problem, 'runtime-stderr')
                self.assertEqual(observed.stderr, text)
                self.assertIn('backend-error', check.compare(gen.generate(749, 0), {},
                              {name: observed for name in check.BACKENDS}))

    def test_valid_json_failure_record_accepts_leading_space(self):
        observed = check.runtime(check.Observation(1, stderr=' {"code":"broken","fields":{"n":3}}\n'))
        self.assertIsNone(observed.problem)
        self.assertEqual(observed.failures, ({'code': 'broken', 'fields': {'n': 3}},))


class Wiring(unittest.TestCase):
    def test_unit_deadline_allows_the_measured_ci_workload(self):
        import gate
        import subprocess
        from unittest.mock import patch
        for tier in ('quick', 'full'):
            unit = next(s for s in gate.tier_steps(tier) if s[0] == 'unit')
            # the step's runner is subprocess.run, or on Windows run_tree: both are this mock, so the real suite never
            # runs inside itself (it did on Windows, recursively, D-2186)
            run = unittest.mock.Mock(return_value=subprocess.CompletedProcess([], 0, '', ''))
            with self.subTest(tier=tier), patch.object(gate, 'RUN_TMP', None), patch.object(gate.subprocess, 'run', run), \
                    patch.object(gate, 'run_tree', run):
                result = gate.run_step(check.ROOT, *unit)
                self.assertEqual(result['status'], 'pass')
                self.assertEqual(run.call_args.kwargs['timeout'], 5400)  # X-827: 10 minutes on 4 Nov 2026 (261 s typical, 307 s on a slow runner); 60 since v1.0.0-rc.1, where 12,500 tests took 20 minutes on a two-core runner and more than 30 on the tier-1 hosts (D-2178, D-2181); 90 since Windows ran each module about twice as slowly (D-2187)
        for shard in gate.plan_shards('quick', 14, 3, 100):
            self.assertNotIn('unit', [name for name, _, _, _ in shard])

    def test_quick_and_tag_budgets_and_shard_ownership(self):
        import gate
        quick = next(s for s in gate.tier_steps('quick') if s[0] == 'soundness')
        full = next(s for s in gate.tier_steps('full') if s[0] == 'soundness')
        self.assertIn('--seconds 270', quick[1])
        self.assertIn('--seconds 1800', full[1])
        # the campaigns are fixed amounts of work, measured on one core in those budgets (D-2253)
        self.assertIn('--cases 27', quick[1])
        self.assertIn('--cases 180', full[1])
        # and the planner counts what they took, measured, never more than the budget
        for tier, budget in (('quick', 270), ('full', 1800)):
            with self.subTest(tier=tier):
                self.assertGreater(gate.load_timings(tier)['soundness'], 0)
                self.assertLessEqual(gate.load_timings(tier)['soundness'], budget)
        shards = gate.plan_shards('quick', 14, 3, 100)
        self.assertEqual(sum(n == 'soundness' and r == 'own' for s in shards for n, _, _, r in s), 1)
        self.assertFalse(gate.python_only('soundness'))
