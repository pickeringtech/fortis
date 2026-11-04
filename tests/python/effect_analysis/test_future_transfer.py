"""LR 11.3, X-764: future construction, poll and destruction."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class FutureTransfer(unittest.TestCase): pass
table_tests(FutureTransfer, "effects/future_transfer.json", check)


def check_graph(test, data, expect):
    from copy import copy, deepcopy
    from itertools import permutations
    import lexer
    from mopup.test_checker import LIB
    from checker import check as checker
    from checker.typer import Typer
    declarations = []
    for i, targets in enumerate(data['edges']):
        alloc = 'discard String.from("x")\n' if data['alloc'][i] else ''
        declarations.append(f'async func leaf{i}() Int {{\n{alloc}return 0\n}}')
        branches = '\n'.join(f'if which {{ return node{j}(false) }}' for j in targets)
        declarations.append(f'func node{i}(which: Bool) Future[Int] {{\n{branches}\nreturn leaf{i}()\n}}')
    parsed = LIB.rec.parse(lexer.lex('\n'.join(declarations)), 'module')
    test.assertEqual(checker.check_tree(LIB, parsed, 'effects.ft'), [])
    checked = checker.LAST_DC
    local = {n: d for n, d in checked.table.decls.items() if d.module == 'main'}
    inherited = {n: d for n, d in checked.table.decls.items() if d.module != 'main'}
    for order in permutations(range(4)):
        dc = copy(checked)
        dc.table = copy(checked.table)
        dc.table.decls = dict(inherited)
        dc.table.decls.update(deepcopy({n: local[n] for i in order for n in (f'leaf{i}', f'node{i}')}))
        dc.records = []
        analysis = Typer(dc)
        analysis.run(parsed)
        test.assertEqual(dc.records, [], (data['seed'], order))
        for i, expected in enumerate(expect):
            summary = analysis.summaries[f'function node{i}']
            test.assertFalse(summary.effects)
            test.assertEqual(set(summary.returned.deferred.poll.effects), {'alloc'} if expected['alloc'] else set(), (data['seed'], order, i))
        # Eight bodies, one allocation bit: five visits per body is a conservative
        # work bound, independent of declaration order and wall-clock speed.
        test.assertLessEqual(sum(analysis.summary_evaluations.values()), 40)


class FutureGraphs(unittest.TestCase): pass
table_tests(FutureGraphs, 'effects/graphs.json', check_graph)


from support import forall
from checker.effects import Summary
from checker.futures import Deferred, join, facts, parameter_type, bind_parameters
from checker.types import Named, OptionalT, TupleT


def deferred(bits):
    summaries = [Summary(), Summary()]
    for i, effect in enumerate(('alloc', 'io', 'mutate', 'block')):
        for phase in range(2):
            if bits & (1 << (i + 4 * phase)):
                summaries[phase].add(effect)
    return Deferred(*summaries)


def key(value):
    return value.poll.semantic_key(), value.destroy.semantic_key()


class FutureAlgebra(unittest.TestCase):
    @forall(lambda rng: [rng.randrange(256) for _ in range(3)], cases=200, seed=764)
    def test_join_laws(self, bits):
        a, b, c = map(deferred, bits)
        self.assertEqual(key(join(a, a)), key(a))
        self.assertEqual(key(join(a, b)), key(join(b, a)))
        self.assertEqual(key(join(join(a, b), c)), key(join(a, join(b, c))))
        self.assertEqual(key(join(None, a)), key(a))
        plain = Named('Future', (Named('Int'),))
        carried = Named('Future', (Named('Int'),), deferred=a)
        self.assertEqual(plain, carried)
        self.assertEqual(hash(plain), hash(carried))
        self.assertNotEqual(facts(plain), facts(carried))

    def test_nested_parameter_binding(self):
        t = TupleT((OptionalT(Named('Future', (Named('Int'),))), Named('Task', (Named('Void'),))))
        symbolic = parameter_type(t, 'work')
        mapping = {}
        bind_parameters(symbolic, 'work', mapping)
        self.assertEqual(set(mapping), {'$future:work.0.inner', '$future:work.1'})
        for parameter, value in mapping.items():
            self.assertEqual(value.deferred.poll.terms, {(parameter, 'poll'): {}})
            self.assertEqual(value.deferred.destroy.terms, {(parameter, 'destroy'): {}})
