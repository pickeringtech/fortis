"""Scheduling must preserve the fixed point without whole-program rounds."""
import support
import unittest
from support import table_tests


def graph(test, data, expect):
    from checker.effect_worklist import Worklist
    edges = data['edges']
    expected = [{i} if i in data['seeds'] else set() for i in range(len(edges))]
    while True:
        before = [set(s) for s in expected]
        for i, targets in enumerate(edges):
            for j in targets:
                expected[i] |= expected[j]
        if before == expected:
            break
    # Reverse discovery as well: scheduling depends on resolved reads, not source order.
    for order in (list(range(len(edges))), list(reversed(range(len(edges))))):
        solver = Worklist()
        for _ in order:
            solver.add()
        actual = [set() for _ in edges]
        while (job := solver.next()) is not None:
            i = order[job]
            solver.begin(job)
            out = {i} if i in data['seeds'] else set()
            for j in edges[i]:
                solver.read(j)
                out |= actual[j]
            solver.publish(i, out != actual[i])
            actual[i] = out
            solver.finish()
        test.assertEqual(actual, expected)
        test.assertLessEqual(sum(solver.evaluations), expect['bound'])
        for i, targets in enumerate(edges):
            if not targets:
                test.assertEqual(solver.evaluations[order.index(i)], 1)


class Scheduling(unittest.TestCase):
    def test_new_dependency_after_discovery_is_scheduled(self):
        from checker.effect_worklist import Worklist
        w = Worklist()
        a, b = w.add(), w.add()
        self.assertEqual(w.next(), a)
        w.begin(a); w.read('b'); w.publish('a', False); w.finish()
        self.assertEqual(w.next(), b)
        w.begin(b); w.publish('b', True); w.finish()
        self.assertEqual(w.next(), a)
        w.begin(a); w.read('b'); w.read('c'); w.publish('a', True); w.finish()
        c = w.add()
        self.assertEqual(w.next(), c)
        w.begin(c); w.publish('c', True); w.finish()
        self.assertEqual(w.next(), a)
        w.begin(a); w.read('b'); w.read('c'); w.publish('a', True); w.finish()
        self.assertIsNone(w.next())


table_tests(Scheduling, 'effects/worklist.json', graph)


class CheckerWork(unittest.TestCase):
    def test_infer_reuses_the_source_site_for_all_instantiation_checks(self):
        from unittest.mock import patch
        from checker import check
        from checker.typer import Env, INT, Typer, tokens
        from mopup.test_checker import LIB
        import lexer
        import tree
        self.assertEqual(check.check_source(LIB, '', 'effects.ft'), [])
        typer = Typer(check.LAST_DC)
        node = LIB.rec.parse(lexer.lex('1 + 2'), 'expr')
        site = tokens(node)[0]
        with patch.object(typer, '_infer', return_value=INT), \
                patch.object(typer, 'temporary_value', return_value=False), \
                patch.object(typer.dc, 'check_linear_instantiation') as linear, \
                patch.object(typer.dc, 'check_keys') as keys, \
                patch.object(typer, 'check_stored_type') as stored, \
                patch('checker.typer.tokens', wraps=tokens) as scan, \
                patch('checker.typer.tree_mod.first_tokens', wraps=tree.first_tokens) as first:
            self.assertEqual(typer.infer(node, Env()), INT)
        linear.assert_called_once_with(INT, site)
        keys.assert_called_once_with(INT, site, unfixed=True)
        stored.assert_called_once_with(INT, site)
        # Looking up a diagnostic site must not flatten the same expression four times: it reads the expression's
        # first token once and flattens nothing (D-2236).
        scan.assert_not_called()
        first.assert_called_once_with(node, 1)

    def test_long_chain_checks_only_changed_callers(self):
        from checker import check
        from mopup.test_checker import LIB
        source = '\n'.join(f'func node{i}() Void {{ ' + (f'node{i+1}()' if i < 79 else 'discard String.from("x")') + ' }' for i in range(80))
        self.assertEqual(check.check_source(LIB, source, 'effects.ft'), [])
        typer = check.LAST_TYPER
        self.assertLessEqual(sum(typer.summary_evaluations.values()), 159)
        self.assertTrue(all('alloc' in typer.summaries[f'function node{i}'].effects for i in range(80)))

    def test_metadata_is_loaded_once_per_process(self):
        from checker.effects import parametric_data
        self.assertIs(parametric_data(), parametric_data())

    def test_ledger_summary_work_is_bounded(self):
        from unittest.mock import patch
        from checker import check
        from checker.typer import Typer
        from mopup.test_checker import LIB
        from support import ROOT
        import resolve
        fixture = ROOT / 'tests/fixtures/effects/worklist'
        ps = resolve.PackageSet(str(fixture), str(fixture.parent), LIB.rec)
        self.assertEqual(ps.run(), [])
        original, counts = Typer.run, []

        def measured(typer, tree):
            records = original(typer, tree)
            own = len(typer.effect_units(tree))
            counts.append((typer.module, dict(typer.summary_evaluations), own))
            return records

        with patch.object(Typer, 'run', measured):
            self.assertEqual(check.check_package_set(ps), [])
        self.assertEqual(len(counts), 3)
        self.assertEqual(len({module for module, _, _ in counts}), 3)
        # Discovery plus at most one changed-input visit per declaration. Concrete
        # imports also schedule cancellation summaries through the diamond (X-1123).
        for module, evaluations, units in counts:
            self.assertGreater(units, 0)
            self.assertGreaterEqual(len(evaluations), units, (module, evaluations, units))
            self.assertLessEqual(len(evaluations), 7)
            self.assertIn(module, {home for home, _ in evaluations})
            self.assertTrue(all(1 <= visits <= 2 for visits in evaluations.values()), (module, evaluations))
            self.assertLessEqual(sum(evaluations.values()), 2 * len(evaluations), (module, evaluations, units))
        # The fixture actually exercises propagation, rather than only discovery.
        self.assertTrue(any(visits == 2 for _, evaluations, _ in counts for visits in evaluations.values()))
