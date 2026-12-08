"""Optional representation and shared layer cases (X-800, D-815)."""
import unittest
from support import table_tests, forall
from runtime_edges.test_function_values import SYNTAX, LIBRARY
from interpreter.type_facts import optional_actions, array_sizes
from interpreter.eval import Interpreter
from lexer import lex
from types import SimpleNamespace
from unittest.mock import patch

def check(test, data, expect):
    import os
    from checker import check as checked
    # Every row shares one file name: drop the previous row's recorded receiver facts.
    checked.CONVERSIONS.pop(os.path.abspath('rc1.ft'), None)
    module = SYNTAX.parse(lex(data['source']), 'module')
    entry = SimpleNamespace(tree=module, key=None, optional_actions=optional_actions(module, LIBRARY, 'rc1.ft'),
                            array_sizes=array_sizes(module, LIBRARY, 'rc1.ft'))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        runtime = Interpreter(data['source'], 'rc1.ft', linked=(None, entry))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)
from interpreter.values import optional_present, optional_value, OptionalPresent, display

class OptionalLayers(unittest.TestCase):
    @forall(lambda rng: rng.randint(1, 64), cases=200, seed=800)
    def test_absence_layers_round_trip(self, depth):
        value = None
        for _ in range(depth):
            value = optional_present(value)
        for _ in range(depth):
            self.assertIsInstance(value, OptionalPresent)
            self.assertEqual(display(value), 'null')
            value = optional_value(value)
        self.assertIsNone(value)

class LayerCases(unittest.TestCase):
    pass

table_tests(LayerCases, "runtime/optional_layers.json", check)

class OptionalIntrinsics(unittest.TestCase):
    def test_collection_presence_distinguishes_absent_elements(self):
        from interpreter import intrinsics
        from interpreter.values import ListVal
        from evaluation.context import evaluator
        runtime = evaluator()
        xs = ListVal([None])
        self.assertIsInstance(intrinsics.METHODS['List', 'get'](runtime, xs, [0]), OptionalPresent)
        self.assertIsNone(intrinsics.METHODS['List', 'get'](runtime, xs, [1]))
        cursor = intrinsics.CursorVal([None])
        self.assertIsInstance(intrinsics.cursor_next(runtime, cursor, []), OptionalPresent)
        self.assertIsNone(intrinsics.cursor_next(runtime, cursor, []))
        self.assertIsInstance(intrinsics.METHODS['List', 'pop'](runtime, xs, []), OptionalPresent)
        self.assertIsNone(intrinsics.METHODS['List', 'pop'](runtime, xs, []))
        mapping = intrinsics.MapVal()
        intrinsics.map_set(runtime, mapping, [1, None])
        self.assertIsInstance(intrinsics.map_get(runtime, mapping, [1]), OptionalPresent)
        self.assertIsNone(intrinsics.map_get(runtime, mapping, [2]))
        self.assertIsInstance(intrinsics.map_remove(runtime, mapping, [1]), OptionalPresent)
        self.assertIsNone(intrinsics.map_remove(runtime, mapping, [1]))

    @forall(lambda rng: (rng.randint(0, 32), rng.randint(0, 32)), cases=200, seed=800)
    def test_equality_and_hash_preserve_absence_depth(self, depths):
        from interpreter.intrinsics import freeze
        from evaluation.context import evaluator
        a, b = None, None
        for _ in range(depths[0]):
            a = optional_present(a)
        for _ in range(depths[1]):
            b = optional_present(b)
        self.assertEqual(evaluator().equal(a, b), depths[0] == depths[1])
        self.assertEqual(freeze(a) == freeze(b), depths[0] == depths[1])

    def test_library_zero_action_does_not_inherit_user_coordinates(self):
        from interpreter.eval import Env
        from interpreter.type_facts import optional_site
        from evaluation.context import evaluator
        node = SYNTAX.parse(lex('null'), 'expr')
        runtime = evaluator()
        runtime.optional_actions[optional_site(runtime.file, node)] = 1
        runtime.library_optional_actions[id(node)] = (node, 0)
        self.assertIsNone(runtime.optional_adjust(None, node, Env()))

class OptionalLibraryFacts(unittest.TestCase):
    def test_library_facts_are_lazy_and_share_checked_declarations(self):
        # Count analyses and declaration loads, not elapsed time: an unused
        # library body needs no facts, and a used module is analysed only once.
        import interpreter.eval as runtime
        import names
        with patch('interpreter.eval._LIBRARY', None), \
             patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX), \
             patch('interpreter.type_facts.optional_actions', return_value={}) as actions, \
             patch('names.Library', wraps=names.Library) as factory:
            entries = runtime.library()
            actions.assert_not_called()
            factory.assert_not_called()
            for entry in list(entries.values())[:2]:
                runtime.library_optional_facts(entry)
                runtime.library_optional_facts(entry)
            self.assertEqual(actions.call_count, 2)
            self.assertEqual(factory.call_count, 1)
            self.assertEqual(len({id(call.args[1]) for call in actions.call_args_list}), 1)

    def test_interpreters_share_library_node_index_and_actions(self):
        from collection_values.test_functions import evaluator
        first, second = evaluator(), evaluator()
        self.assertIs(first.library_node_modules, second.library_node_modules)
        self.assertIs(first.library_optional_actions, second.library_optional_actions)

class OptionalCheckerLibrary(unittest.TestCase):
    def test_programs_share_library_input_but_keep_their_own_facts(self):
        import json
        import names
        import interpreter.eval as runtime
        from support import ROOT
        rows = json.loads((ROOT / 'tests/cases/runtime/optional_layers.json').read_text(encoding='utf-8'))
        cases = [next(row for row in rows if row['name'] == key)
                 for key in ('inner_absent', 'absent')]
        with patch('interpreter.eval._CHECKER_LIBRARY', None, create=True), \
             patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX), \
             patch('names.Library', wraps=names.Library) as factory:
            for row in cases:
                it = runtime.Interpreter(row['input']['source'], 'same.ft')
                self.assertEqual(it.run_main([]), 0)
                self.assertEqual(it.out, row['expect'])
            self.assertEqual(factory.call_count, 1)

class OptionalFactCollection(unittest.TestCase):
    def test_representation_facts_are_collected_only_after_effects_settle(self):
        from checker.typer import Typer
        from interpreter import type_facts
        original_run = Typer.run
        original_depth = type_facts.optional_depth
        phases = []
        def run(typer, module):
            def depth(ty):
                phases.append(typer.final_pass)
                return original_depth(ty)
            with patch.object(type_facts, 'optional_depth', side_effect=depth):
                return original_run(typer, module)
        source = 'func value(x: Int?) (Int?)? { return x }'
        module = SYNTAX.parse(lex(source), 'module')
        with patch.object(Typer, 'run', run):
            actions = type_facts.optional_actions(module, LIBRARY, 'facts.ft')
        self.assertTrue(phases)
        self.assertTrue(all(phases), 'provisional effect passes collected representation facts')
        self.assertEqual(list(actions.values()), [1])


class NeverBottom(unittest.TestCase):
    """An inferred Never? payload widens without a further present layer (X-824; D-887)."""
    @forall(lambda rng: rng.randint(0, 32), cases=100, seed=887)
    def test_never_under_every_layer(self, depth):
        from interpreter.type_facts import never_bottom
        from checker.types import OptionalT, NEVER, INT
        bottom, inhabited = NEVER, INT
        for _ in range(depth):
            bottom, inhabited = OptionalT(bottom), OptionalT(inhabited)
        self.assertTrue(never_bottom(bottom))
        self.assertFalse(never_bottom(inhabited))
        self.assertFalse(never_bottom(None))

    def test_map_of_null_records_no_injection(self):
        source = "func value(x: ((Int?)?)?) (((Int?)?)?)? { return x.map(fn(n) => null) }\n"
        module = SYNTAX.parse(lex(source), 'module')
        actions = optional_actions(module, LIBRARY, 'd887.ft')
        self.assertFalse([count for count in actions.values() if count > 0], actions)
