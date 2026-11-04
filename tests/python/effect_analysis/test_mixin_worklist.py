"""X-764: lexical mixin helpers reach the same fixed point as ordinary bodies."""
import unittest
from contextlib import contextmanager
from support import table_tests
from effect_analysis.test_core import check

class MixinWorklist(unittest.TestCase):
    pass

table_tests(MixinWorklist, "effects/mixin_worklist.json", check)


@contextmanager
def shared_prelude():
    """The graph permutations judge summaries, with one checked immutable prelude."""
    from unittest.mock import patch
    from checker.decls import DeclChecker
    from mopup.test_checker import LIB
    seed = DeclChecker(LIB, 'prelude-fixture.ft')
    seed.load(('module', []))
    assert not seed.records, seed.records
    original = DeclChecker.load_module_tree
    def load(dc, module_tree, module, package, library, only=None, alias=None):
        if module_tree is LIB.prelude.tree and module == 'fortis.prelude' and library and only is None and alias is None:
            dc.table.decls.update(seed.table.decls)
            dc.table.implement_blocks.extend(seed.table.implement_blocks)
            dc.type_params = set(seed.type_params)
            return
        return original(dc, module_tree, module, package, library, only, alias)
    with patch.object(DeclChecker, 'load_module_tree', load):
        yield


def check_graph(test, data, expect):
    from itertools import permutations
    from checker import check as checker
    helpers = []
    for i, targets in enumerate(data['edges']):
        body = ['discard String.from("x")'] if data['alloc'][i] else []
        body += [f'node{j}()' for j in targets]
        helpers.append(f'func node{i}() {{\n' + '\n'.join(body) + '\n}')
    methods = [f'export func run{i}(self) {{ node{i}() }}' for i in range(len(helpers))]
    with shared_prelude():
        for order in permutations(range(len(helpers))):
            module = '\n'.join(helpers[i] for i in order) + '\nexport mixin Worker {\n' + '\n'.join(methods) + '\n}'
            check(test, {'source': 'import helpers { Worker }\nclass Item with Worker {}\n', 'modules': {'helpers': module}},
                  {'codes': [], 'summaries': {f'method Item.run{i}': ['alloc'] if row['alloc'] else [] for i, row in enumerate(expect)}})
            # One effect fact on four helper nodes: at most four evaluations per
            # helper plus eight for the application and its lexical declaration.
            count = sum(checker.LAST_TYPER.summary_evaluations.values())
            test.assertLessEqual(count, 4 * len(helpers) + 8, (data['seed'], order, count))

class MixinGraphs(unittest.TestCase):
    pass

table_tests(MixinGraphs, 'effects/graphs.json', check_graph)


class MixinHarnessWork(unittest.TestCase):
    def test_permutations_load_the_prelude_once(self):
        from unittest.mock import patch
        from checker.decls import DeclChecker
        original = DeclChecker.load_module_tree
        loads = []
        def load(dc, tree, module, *args, **kwargs):
            if module == 'fortis.prelude': loads.append(module)
            return original(dc, tree, module, *args, **kwargs)
        data = {'seed': 764, 'edges': [[1], [2], []],
                'alloc': [False, False, True]}
        with patch.object(DeclChecker, 'load_module_tree', load):
            check_graph(self, data, [{'alloc': True}] * 3)
        self.assertLessEqual(len(loads), 1, 'permutations must not repeat declaration loading')

    def test_permutations_still_expose_a_two_pass_checker(self):
        from unittest.mock import patch
        from checker.typer import Typer
        def two_pass(typer, module):
            saved = len(typer.records)
            typer.final_pass = False
            typer.run_once(module)
            del typer.records[saved:]
            typer.final_pass = True
            typer.run_once(module)
        data = {'seed': 764, 'edges': [[1], [2], []],
                'alloc': [False, False, True]}
        with patch.object(Typer, 'run', two_pass):
            with self.assertRaisesRegex(AssertionError, "alloc"):
                check_graph(self, data, [{'alloc': True}] * 3)
