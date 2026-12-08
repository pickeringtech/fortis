"""E1: fixed points, callable boundaries and owning destruction (X-755 to X-759)."""
import support
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker import check as checker


def check(test, data, expect):
    lib = LIB
    if 'modules' in data:
        from copy import copy
        import names, lexer
        lib = copy(LIB)
        lib.modules = dict(LIB.modules)
        for name, source in data['modules'].items():
            lib.modules[name] = names.LibraryModule(name + '.ft', LIB.rec, LIB.rec.parse(lexer.lex(source), 'module'), package='sample')
    records = checker.check_source(lib, data['source'], 'effects.ft')
    test.assertEqual(sorted({r['code'] for r in records}), sorted(expect['codes']), records)
    if 'count' in expect:                       # a temporary's loss is reported once (X-862)
        test.assertEqual(len(records), expect['count'], records)
    if 'site' in expect:
        hits = [r for r in records if r['code'] == 'E-EFF-001' and r['line'] == expect['site']]
        test.assertTrue(hits, records)
        test.assertTrue(any(expect['argument'] in r['message'] and expect['effect'] in r['message'] and 'drop the claim' in r['message'] for r in hits), hits)
    if 'message' in expect:
        test.assertTrue(any(expect['message'] in r['message'] for r in records), records)
    for label, effects in expect.get('summaries', {}).items():
        test.assertEqual(sorted(checker.LAST_TYPER.summaries[label].effects), effects, label)


class Core(unittest.TestCase):
    pass


table_tests(Core, 'effects/core.json', check)


def check_graph(test, data, expect):
    from itertools import permutations
    from copy import copy, deepcopy
    from checker.typer import Typer
    import lexer
    declarations = []
    parametric = data.get('parametric', False)
    for i, targets in enumerate(data['edges']):
        statements = ['discard String.from("x")'] if data['alloc'][i] else []
        statements += ['value.n = 1'] if data['writes'][i] else []
        statements += [f'node{j}(editable value)' for j in targets]
        if parametric:
            statements = ['value.work()'] if data['alloc'][i] else []
            statements += [f'node{j}(value)' for j in targets]
            declarations.append(f'noalloc func node{i}[T{i}](value: T{i}) Void where T{i} implements Work {{\n' + '\n'.join(statements) + '\n}')
        else:
            declarations.append(f'func node{i}(value: editable Cell) Void {{\n' + '\n'.join(statements) + '\n}')
    # Load and validate the graph once. Each permutation starts a fresh typer and
    # fresh local declarations, in that order; reloading the prelude tests no effect rule.
    source = ('interface Work { func work(self) Void }\n' if parametric else 'class Cell { export n: Int }\n') + '\n'.join(declarations)
    parsed = LIB.rec.parse(lexer.lex(source), 'module')
    test.assertEqual(checker.check_tree(LIB, parsed, 'effects.ft'), [])
    checked = checker.LAST_DC
    local = {n: d for n, d in checked.table.decls.items() if d.module == 'main'}
    inherited = {n: d for n, d in checked.table.decls.items() if d.module != 'main'}
    header = 'Work' if parametric else 'Cell'
    for order in permutations(range(len(declarations))):
        dc = copy(checked)
        dc.table = copy(checked.table)
        dc.table.decls = dict(inherited)
        names = [header] + [f'node{i}' for i in order]
        dc.table.decls.update(deepcopy({n: local[n] for n in names}))
        dc.records = []
        test.assertEqual([d.name for d in dc.table.decls.values() if d.module == 'main'], names)
        analysis = Typer(dc)
        test.assertFalse(analysis.summaries)
        analysis.run(parsed)
        test.assertEqual(dc.records, [], (data['seed'], order, dc.records))
        for i, allocates in enumerate(expect):
            if parametric:
                summary = analysis.summaries[f'function node{i}']
                test.assertEqual(summary.effects, {}, (data['seed'], order, i))
                test.assertEqual(summary.terms, {(f'T{i}', 'work'): {'alloc': 'noalloc'}} if allocates['alloc'] else {}, (data['seed'], order, i))
                continue
            test.assertEqual(set(analysis.summaries[f'function node{i}'].effects),
                             {'alloc'} if allocates['alloc'] else set(), (data['seed'], order, i))
            test.assertEqual(analysis.summaries[f'function node{i}'].footprint,
                             {'value'} if allocates['write'] else set(), (data['seed'], order, i))


class GraphProperties(unittest.TestCase):
    pass


table_tests(GraphProperties, 'effects/graphs.json', check_graph)

class Parametric(unittest.TestCase):
    pass

table_tests(Parametric, 'effects/parametric.json', check)

class ParametricGraphs(unittest.TestCase):
    pass

table_tests(ParametricGraphs, 'effects/parametric_graphs.json', check_graph)

class LibraryMetadata(unittest.TestCase):
    def test_parametric_library_metadata_matches_sources(self):
        import hashlib, json
        from support import ROOT
        data = json.loads((ROOT / 'reference/library/parametric-effects.json').read_text(encoding='utf-8'))
        self.assertTrue(data['sources'])
        for path, expected in data['sources'].items():
            self.assertEqual(hashlib.sha256((ROOT / path).read_bytes()).hexdigest(), expected,
                             'regenerate with python3 -I checker/parametric.py --write: ' + path)


class GraphHarnessRegression(unittest.TestCase):
    def test_every_order_still_exposes_the_old_two_pass_analysis(self):
        from unittest.mock import patch
        from checker.typer import Typer

        def two_pass(typer, module):
            saved = len(typer.records)
            typer.final_pass = False
            typer.run_once(module)
            del typer.records[saved:]
            typer.final_pass = True
            typer.run_once(module)

        data = {'seed': 0, 'edges': [[1], [2], [3], []],
                'alloc': [False, False, False, True], 'writes': [False, False, False, True]}
        expect = [{'alloc': True, 'write': True} for _ in range(4)]
        with patch.object(Typer, 'run', two_pass):
            with self.assertRaisesRegex(AssertionError, 'alloc'):
                check_graph(self, data, expect)
