"""R14: escaping identities through the existing effect worklist."""
import support
import unittest
from support import table_tests
from effect_analysis.test_core import check as check_core
from checker import check as checker

def check(test, data, expect):
    check_core(test, data, expect)
    for label, want in expect.get('failures', {}).items():
        actual = checker.LAST_TYPER.summaries[label].failures
        test.assertEqual({'identities': sorted(actual.identities), 'open': actual.open}, want, label)

class FailureSets(unittest.TestCase): pass
table_tests(FailureSets, 'effects/failure_sets.json', check)


from itertools import permutations
from mopup.test_checker import LIB
from support import forall
from checker.types import FailureSet

def failure_sets(rng):
    return tuple(FailureSet(frozenset(f'E{i}@sample' for i in range(8) if rng.randrange(2)), bool(rng.randrange(2))) for _ in range(3))

class FailureSetAlgebra(unittest.TestCase):
    @forall(failure_sets, cases=200, seed=803)
    def test_join_and_subset(self, sets):
        a, b, c = sets
        self.assertEqual(a.join(a), a)
        self.assertEqual(a.join(b), b.join(a))
        self.assertEqual(a.join(b).join(c), a.join(b.join(c)))
        self.assertTrue(a.subset(a.join(b)))
        self.assertEqual(a.subset(b), b.open or not a.open and a.identities <= b.identities)

def graph(test, data, expect):
    header = '\n'.join(f'error E{i} {{ code: "unit.e{i}"\n}}' for i in range(3))
    declarations = []
    for i, targets in enumerate(data['edges']):
        body = [f'if stop {{ fail E{e}() }}' for e in data['direct'][i]]
        body += [f'discard node{j}(stop) or fail' for j in targets]
        declarations.append(f'try func node{i}(stop: Bool) Int {{\n' + '\n'.join(body) + '\nreturn 0\n}')
    for order in permutations(range(3)):
        source = header + '\n' + '\n'.join(declarations[i] for i in order)
        test.assertEqual(checker.check_source(LIB, source, 'effects.ft'), [], (data['seed'], order))
        for i, errors in enumerate(expect):
            actual = checker.LAST_TYPER.summaries[f'function node{i}'].failures
            test.assertEqual(actual.identities, {f'E{j}@<single>/main' for j in errors})
            test.assertFalse(actual.open)
    source = header + '\n' + '\n'.join(declarations)
    # Every nonempty written subset of the three named errors, checked against the same inferred body.
    for mask in range(1, 8):
        bound = {i for i in range(3) if mask & (1 << i)}
        written = ', '.join(f'E{i}' for i in sorted(bound))
        records = checker.check_source(LIB, source + f'\ntry func bounded(stop: Bool) Int fails {written} => node0(stop) or fail', 'effects.ft')
        test.assertEqual({r['code'] for r in records}, set() if set(expect[0]) <= bound else {'E-EFF-060'}, (data['seed'], bound))

class FailureGraphs(unittest.TestCase): pass
table_tests(FailureGraphs, 'effects/failure_graphs.json', graph)

class FailureWork(unittest.TestCase):
    def test_failure_chain_uses_existing_worklist(self):
        source = 'error A { code: "unit.a"\n}\n' + '\n'.join(f'try func node{i}() Int {{ ' + (f'return node{i+1}() or fail' if i < 79 else 'fail A()') + ' }' for i in range(80))
        self.assertEqual(checker.check_source(LIB, source, 'effects.ft'), [])
        t = checker.LAST_TYPER
        self.assertEqual(t.summaries['function node0'].failures.identities, {'A@<single>/main'})
        self.assertLessEqual(sum(t.summary_evaluations.values()), 160)


class LibraryFailureDisplay(unittest.TestCase):
    def test_closed_open_and_empty_failure_cells(self):
        import libref
        base = {'declaration': 'func', '_claims': ['pure'], '_effects': ['fail'], 'modifiers': ['pure', 'try']}
        self.assertEqual(libref.failure_cell(dict(base, failures={'identities': ['A@main'], 'open': False})), 'fails {A@main}')
        self.assertEqual(libref.failure_cell(dict(base, failures={'identities': [], 'open': True})), 'fails open')
        self.assertEqual(libref.failure_cell(dict(base, failures={'identities': ['A@main'], 'open': True})), 'fails {A@main, ...} (open)')
        self.assertEqual(libref.failure_cell(dict(base, failures={'identities': [], 'open': False})), 'fails {}')
        self.assertEqual(libref.failure_cell(dict(base, modifiers=[], failures={'identities': [], 'open': False})), '')
