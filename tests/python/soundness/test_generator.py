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


def program(family, value, **parameters):
    """The first derivation of `family` with the expression a literal `value` and the given parameters."""
    p = gen.generate(749, gen.FAMILIES.index(family))
    return dataclasses.replace(p, expr=gen.Expr('literal', value, value, value), **parameters)


def every_aggregate(failure, violation, argument, value=3):
    """An inferred-element program holding each of the production's aggregates once, in a block of its own."""
    read = len(gen.AGGREGATES) * len(gen.ELEMENTS) * int(argument)
    p = program('inferred-element', value, depth=len(gen.AGGREGATES), shape=read, failure=failure)
    return p.variants()[0] if violation else p


class Expected(unittest.TestCase):
    """`Program.expected()` is the construction's own observation, derived by hand for each family; none of these runs
    `fortis` or `fortisc`."""

    def test_each_family_on_a_fixed_expression(self):
        cases = [
            (program('generics', 7), gen.Expected(0, 'value 7\n')),
            (program('refinements', 7), gen.Expected(0, '7\n')),
            (program('refinements', 12), gen.Expected(0, '0\n')),           # outside 0..10: the `return 0` arm
            (program('refinements', -3), gen.Expected(0, '0\n')),
            (program('optionals', 7, present=True), gen.Expected(0, '7\n')),
            (program('optionals', 7, present=False), gen.Expected(0, '0\n')),
            (program('outcomes', 7, failure=False), gen.Expected(0, '7\n')),
            (program('outcomes', 7, failure=True), gen.Expected(1, '', (('generated.broken', None),))),
            (program('ownership', 7), gen.Expected(0, 'loan 7\ndrop 7\n7\n')),
            (program('functions', 7), gen.Expected(0, '14\n')),
            (program('functions', 2**62), gen.Expected(0, f'{-(2**63)}\n')),  # wrappingAdd wraps
            (program('effects', 7, depth=3), gen.Expected(0, '1\n')),
            (program('collections', 7), gen.Expected(0, '14\n14\n')),
            (program('collections', 2**62 + 1), gen.Expected(0, f'{-(2**63) + 2}\n' * 2)),
        ]
        for p, want in cases:
            with self.subTest(family=p.family, value=p.expr.value):
                self.assertEqual(p.expected(), want)
                self.assertIsNone(p.variants()[0].expected())          # a broken premise's spec is a rejection

    def test_inferred_element_prints_what_each_aggregate_holds_after_its_write(self):
        # the brief's own program: `List.of({ n: 1 })`, then a push of `{ n: 200 }`; its loop prints both
        p = program('inferred-element', 1, shape=0, depth=1, failure=False)
        self.assertEqual(gen.parts(0, 0), ('List.of push', 0))
        self.assertIn('List.of({ n: 1 })\nxs.push({ n: 200 })', p.source())
        self.assertIn('let mut xs: List[{ n: Int }]', p.source())        # the valid twin writes the type
        self.assertNotIn('let mut xs =', p.source())
        self.assertNotIn('Int<1..1>', p.source())
        self.assertEqual(p.expected(), gen.Expected(0, '1\n200\n'))
        bad = p.variants()[0].source()
        self.assertIn('let mut xs = List.of({ n: 1 })', bad)
        self.assertIn('let k: Int<1..1> = x.n', bad)
        # a record written through an editable parameter holds the written value alone
        editable = gen.AGGREGATES.index('editable parameter')
        self.assertEqual(program('inferred-element', 1, shape=editable, depth=1, failure=False).expected(),
                         gen.Expected(0, '200\n'))
        # with the check, the first written value fails it and ends `main`
        checked = program('inferred-element', 1, shape=0, depth=2, failure=True)
        self.assertEqual(checked.expected(), gen.Expected(1, '1\n', (('refinement.out_of_range',
                                                                       {'low': '1', 'high': '1', 'value': '200'}),)))
        whole = every_aggregate(False, False, False, value=1)
        self.assertEqual(whole.expected().stdout, ''.join('200\n' if gen.parts(i, whole.shape)[0].startswith('editable')
                                                          else '1\n200\n' for i in range(len(gen.AGGREGATES))))

    def test_total_duration_saturates_past_each_units_largest_count(self):
        largest = 2**63 - 1
        for shape, (unit, nanos, count) in enumerate(gen.UNITS):
            for offset, want in ((-1, (count - 1) * nanos), (0, count * nanos), (1, largest), (10**6, largest)):
                p = program('total-duration', offset, shape=shape, depth=1)
                with self.subTest(unit=unit, offset=offset):
                    self.assertIn(f'Duration.{unit}({count + offset})', p.source())
                    self.assertEqual(p.expected(), gen.Expected(0, f'{want}\n'))
                    self.assertLessEqual((count + 1) * nanos, largest + nanos)
                    self.assertGreater((count + 1) * nanos, largest)    # the count past the largest overflows the range
        far = program('total-duration', -(2**62), shape=0, depth=2)       # a count below 0 is clamped to it
        self.assertEqual(far.durations(), (('days', 0), ('hours', 0)))
        self.assertEqual(far.expected(), gen.Expected(0, '0\n0\n'))
        bad = program('total-duration', 3, shape=0, depth=2).variants()[0]
        self.assertIn(f'Duration.days(-{gen.UNITS[0][2] + 3})', bad.source())
        self.assertIn(f'Duration.hours({gen.UNITS[1][2] + 3})', bad.source())   # only the first count is broken
        self.assertIsNone(bad.expected())


class InferredElement(unittest.TestCase):
    """The production of D-2570: an aggregate whose element type comes from a literal alone, written with another value,
    then read where the literal's value would be trusted (LR 6.3); its valid twin writes the aggregate's type."""

    def test_shapes_reach_every_aggregate_element_and_read(self):
        kinds, elements, reads = set(), set(), set()
        for shape in range(gen.SHAPES):
            for i in range(4):
                kind, element = gen.parts(i, shape)
                decl, block = gen.aggregate(i, shape, '3', '4', lambda x, i: f'let k = {x}')
                kinds.add(kind)
                elements.add(element)
                self.assertIn(gen.ELEMENTS[element][0]('3'), block)
                self.assertIn('let k = ', block)
                typed_decl, typed = gen.aggregate(i, shape, '3', '4', lambda x, i: f'let k = {x}', typed=True)
                self.assertEqual(typed_decl, decl)
                self.assertIn(gen.ELEMENTS[element][2], typed)              # the element's type, written
                if kind.startswith('editable'):
                    # a field assignment writes a place: never a tuple's item
                    self.assertIn(element, gen.ASSIGNABLE)
                    self.assertIn(' = 4', decl + block)
            reads.add(gen.READS[shape // (len(gen.AGGREGATES) * len(gen.ELEMENTS)) % len(gen.READS)])
        self.assertEqual(kinds, set(gen.AGGREGATES))
        self.assertEqual(elements, set(range(len(gen.ELEMENTS))))
        self.assertEqual(reads, set(gen.READS))

    def test_a_reduced_program_keeps_one_of_its_aggregates(self):
        def read(x, i):
            return f'let k = {x}'
        for shape in range(gen.SHAPES):
            for i in range(4):
                decl, block = gen.aggregate(i, shape, '3', '4', read)
                alone_decl, alone_block = gen.aggregate(0, gen.alone(shape, i), '3', '4', read)
                self.assertEqual((alone_decl, alone_block), (decl.replace(f'write{i}', 'write0'), block.replace(f'write{i}', 'write0')))
        p = dataclasses.replace(every_aggregate(False, True, False), depth=3)
        smaller = [q for q in p.simpler() if q.depth == 1 and q.shape != p.shape]
        self.assertEqual([q.shape for q in smaller], [gen.alone(p.shape, 1), gen.alone(p.shape, 2)])
        self.assertTrue(all(q.violation == p.violation for q in smaller))

    def test_the_written_value_is_outside_the_literal(self):
        for value in (0, -7, 2**63 - 1, -(2**63)):
            p = dataclasses.replace(every_aggregate(False, True, False), expr=gen.Expr('literal', value, value, value), depth=1)
            source = p.source()
            v = max(value, -(2**63) + 1)
            self.assertIn(f'Int<{v}..{v}>', source)
            self.assertIn(str(v + 199 if v < 2**63 - 199 else v - 199), source)

    def judge(self, judge):
        for argument in (False, True):
            for failure in (False, True):
                for violation in (False, True):
                    p = every_aggregate(failure, violation, argument)
                    with self.subTest(argument=argument, failure=failure, violation=violation):
                        codes = judge(p.source())
                        if violation:
                            # each aggregate's trusted read is refused, and nothing else (D-2570)
                            self.assertEqual(codes, ['E-REF-001'] * len(gen.AGGREGATES))
                        else:
                            self.assertEqual(codes, [])

    def test_the_reference_checker_refuses_every_trusted_read_and_accepts_the_rest(self):
        from execute_check import static_records
        self.judge(lambda source: sorted(r['code'] for r in static_records('generated.ft', source)))

    @unittest.skipUnless(check.FORTISC.is_file(), 'Rust checks run after the build in the soundness gate step')
    def test_the_production_checker_refuses_every_trusted_read_and_accepts_the_rest(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = check.Runner(Path(tmp), deadline=time.monotonic() + 120)

            def codes(source):
                obs = runner.check_source(source, 'rust')
                self.assertIsNone(obs.problem)
                return sorted(r['code'] for r in check.records(obs.stdout + '\n' + obs.stderr)
                              if r.get('code') and r.get('severity', 'error') == 'error')
            self.judge(codes)


class Oracle(unittest.TestCase):
    """`oracle-mismatch`: the backends that ran are judged against the construction, not only against each other."""

    def ran(self, p, status=None, stdout=None, failures=None, backends=check.BACKENDS):
        want = p.expected()
        obs = check.Observation(want.status if status is None else status, stdout=want.stdout if stdout is None else stdout,
                                failures=tuple({'code': c, 'payload': d or {}} for c, d in want.failures) if failures is None else failures)
        return {b: obs for b in backends}

    def test_three_agreeing_wrong_answers_are_a_finding(self):
        p = program('collections', 7)
        accepted = {name: check.Observation(0) for name in ('python', 'rust')}
        self.assertEqual(check.compare(p, accepted, self.ran(p)), [])
        wrong = self.ran(p, stdout='15\n15\n')
        self.assertEqual(check.compare(p, accepted, wrong), ['oracle-mismatch'])
        sig = check.signature(p, accepted, wrong)
        self.assertFalse(sig['oracle'])
        self.assertTrue(all(same for _, _, same in sig['agreement']))
        self.assertTrue(check.signature(p, accepted, self.ran(p))['oracle'])

    def test_a_defect_where_the_construction_entails_a_value(self):
        # a total-duration count past the unit's range stopped with the `numeric.overflow` defect, exit 3, on every
        # backend alike (D-1684): agreement, and still not the saturated value
        p = program('total-duration', 1, shape=0, depth=1)
        defect = self.ran(p, status=3, stdout='', failures=({'class': 'numeric.overflow', 'kind': 'defect'},))
        self.assertEqual(check.compare(p, {n: check.Observation(0) for n in ('python', 'rust')}, defect), ['oracle-mismatch'])

    def test_a_failure_is_judged_by_its_code_and_the_payload_the_construction_fixes(self):
        p = program('inferred-element', 1, shape=0, depth=1, failure=True)
        accepted = {name: check.Observation(0) for name in ('python', 'rust')}
        self.assertEqual(check.compare(p, accepted, self.ran(p)), [])
        other = ({'code': 'refinement.out_of_range', 'payload': {'low': '1', 'high': '1', 'value': '7'}},)
        self.assertEqual(check.compare(p, accepted, self.ran(p, failures=other)), ['oracle-mismatch'])
        outcome = program('outcomes', 4, failure=True)
        extra = ({'code': 'generated.broken', 'payload': {}, 'kind': 'runtime-failure', 'message': ''},)
        self.assertEqual(check.compare(outcome, accepted, self.ran(outcome, failures=extra)), [])

    def test_a_variant_that_runs_to_success_is_an_oracle_mismatch(self):
        bad = program('inferred-element', 1, shape=0, depth=1, failure=False).variants()[0]
        accepted = {name: check.Observation(0) for name in ('python', 'rust')}
        printed = {b: check.Observation(0, stdout='1\n200\n') for b in check.BACKENDS}
        self.assertEqual(check.compare(bad, accepted, printed), ['invalid-accepted', 'oracle-mismatch'])
        failed = {b: check.Observation(1, failures=({'code': 'refinement.out_of_range'},)) for b in check.BACKENDS}
        self.assertEqual(check.compare(bad, accepted, failed), ['invalid-accepted'])

    def test_a_skipped_native_build_is_neither_agreement_nor_disagreement(self):
        p = program('collections', 7)
        accepted = {name: check.Observation(0) for name in ('python', 'rust')}
        two = self.ran(p, backends=('interpreter', 'vm'))
        self.assertEqual(check.compare(p, accepted, two), [])
        sig = check.signature(p, accepted, two)
        self.assertEqual(sig['ran'], ['interpreter', 'vm'])
        self.assertNotEqual(sig, check.signature(p, accepted, self.ran(p)))   # a reduction keeps the backends that ran
        # a native build refused against two successes is still a disagreement, never a skip
        refused = {**self.ran(p, backends=('interpreter', 'vm')), 'native': check.Observation(1, problem='build-refusal')}
        self.assertIn('backend-disagreement', check.compare(p, accepted, refused))

    def test_native_is_built_for_one_derivation_in_eight_and_whenever_it_can_teach_something(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = check.Runner(Path(tmp), deadline=time.monotonic() + 60)
            accepted = {name: check.Observation(0) for name in ('python', 'rust')}
            sampled = dataclasses.replace(program('collections', 7), index=check.NATIVE_EVERY * 3)
            other = dataclasses.replace(sampled, index=check.NATIVE_EVERY * 3 + 1)
            self.assertTrue(runner.native_wanted(sampled, accepted, self.ran(sampled, backends=('interpreter', 'vm'))))
            self.assertFalse(runner.native_wanted(other, accepted, self.ran(other, backends=('interpreter', 'vm'))))
            wrong = self.ran(other, stdout='1\n', backends=('interpreter', 'vm'))
            self.assertTrue(runner.native_wanted(other, accepted, wrong))                  # an oracle mismatch
            disagree = {'python': check.Observation(0), 'rust': check.Observation(1, codes=('E-TYP-040',))}
            self.assertTrue(runner.native_wanted(other, disagree, self.ran(other, backends=('interpreter', 'vm'))))
            runner.thorough = True
            self.assertTrue(runner.native_wanted(other, accepted, self.ran(other, backends=('interpreter', 'vm'))))

    def test_a_defect_every_backend_raises_alike_is_no_disagreement(self):
        # D-3040: each backend writes the defect's record as JSON, the VM in its program mode, so three alike agree;
        # it stays a backend error and, where the construction entails a value, an oracle mismatch
        p = program('total-duration', 1, shape=0, depth=1)
        text = '{"class":"numeric.overflow","kind":"defect","rule":"LANG-10-06","task":"main"}\n'
        alike = {b: check.runtime(check.Observation(3, stderr=text)) for b in check.BACKENDS}
        self.assertEqual(alike['vm'].failures, ({'class': 'numeric.overflow', 'kind': 'defect', 'rule': 'LANG-10-06',
                                                 'task': 'main'},))
        self.assertEqual(check.compare(p, {n: check.Observation(0) for n in ('python', 'rust')}, alike),
                         ['backend-error', 'oracle-mismatch'])
        # the VM's conformance envelope is not a runtime record: a line of it is a problem, never read as one
        envelope = check.runtime(check.Observation(3, stderr='record: kind=defect; class=numeric.overflow; task=main\n'))
        self.assertEqual((envelope.failures, envelope.problem), ((), 'runtime-stderr'))

    def test_judge_skips_native_unless_wanted_and_a_replay_always_builds_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            runner = check.Runner(Path(tmp), deadline=time.monotonic() + 60)
            p = dataclasses.replace(program('collections', 7), index=1)
            want = p.expected()
            calls = []

            argvs = []

            def fake(argv, seconds, env=None):
                argv = [str(a) for a in argv]
                argvs.append(argv)
                calls.append('build' if 'build' in argv else 'other')
                if 'check' in argv:
                    return check.Observation(0, argv=tuple(argv))
                if 'build' in argv:
                    Path(argv[argv.index('--out') + 1]).write_text('', encoding='utf-8', newline='')
                return check.Observation(want.status, stdout=want.stdout, argv=tuple(argv))
            with unittest.mock.patch.object(check, 'command', fake):
                _, executions, build = runner.judge(p)
                self.assertEqual(sorted(executions), ['interpreter', 'vm'])
                self.assertIsNone(build)
                self.assertNotIn('build', calls)
                _, executions, build = runner.judge(p, native=True)
                self.assertEqual(sorted(executions), ['interpreter', 'native', 'vm'])
            self.assertIn('build', calls)
            self.assertIn(['vm', '--program'], [argv[1:3] for argv in argvs])     # the VM's program mode (D-3040)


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
        # an outcomes program whose construction fails `generated.broken`: every backend reports it alike
        p = program('outcomes', 4, failure=True)
        failure = check.Observation(1, failures=({'kind': 'runtime-failure', 'code': 'generated.broken'},))
        self.assertEqual(check.compare(p, {}, {name: failure for name in check.BACKENDS}), [])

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
        # the tag's campaign builds native code for every program a checker accepts; the quick tier samples it
        self.assertIn('--thorough', full[1])
        self.assertNotIn('--thorough', quick[1])
        # and the planner counts what they took, measured, never more than the budget
        for tier, budget in (('quick', 270), ('full', 1800)):
            with self.subTest(tier=tier):
                self.assertGreater(gate.load_timings(tier)['soundness'], 0)
                self.assertLessEqual(gate.load_timings(tier)['soundness'], budget)
        shards = gate.plan_shards('quick', 14, 3, 100)
        self.assertEqual(sum(n == 'soundness' and r == 'own' for s in shards for n, _, _, r in s), 1)
        self.assertFalse(gate.python_only('soundness'))
