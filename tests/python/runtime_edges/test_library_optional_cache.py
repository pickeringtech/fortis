"""The compiled core-library facts are valid only for their source and collector."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from support import ROOT
from interpreter import library_facts

class LibraryOptionalCache(unittest.TestCase):
    def test_fingerprint_tracks_inputs_but_not_checkout_or_generated_table(self):
        inputs = ('checker/typer.py', 'library/fortis/prelude.ft',
                  'reference/library/declarations.json', 'reference/grammar/fortis.ebnf',
                  'interpreter/type_facts.py', 'interpreter/library_facts.py',
                  'conformance/tools/tree.py', 'conformance/tools/names.py',
                  'conformance/tools/lexer.py', 'conformance/tools/parser.py',
                  'conformance/generated/fortis_parser.py')
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            hashes = []
            for folder in (first, second):
                root = Path(folder)
                cache = root / 'reference/library/optional-actions.json'
                for relative in inputs:
                    path = root / relative
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('source', encoding='utf-8', newline='')
                with patch.object(library_facts, 'ROOT', root), patch.object(library_facts, 'CACHE', cache):
                    original = library_facts.fingerprint()
                    hashes.append(original)
                    cache.write_text('generated output', encoding='utf-8', newline='')
                    self.assertEqual(library_facts.fingerprint(), original)
                    for relative in inputs:
                        path = root / relative
                        path.write_text('changed source', encoding='utf-8', newline='')
                        self.assertNotEqual(library_facts.fingerprint(), original, relative)
                        path.write_text('source', encoding='utf-8', newline='')
            self.assertEqual(*hashes)

    def test_cache_requires_the_current_fingerprint(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'facts.json'
            data = {'schema': 1, 'fingerprint': 'current', 'modules': {'prelude': [
                ['expr', 1, 2, 1, 3, 1]]}}
            path.write_text(json.dumps(data), encoding='utf-8', newline='')
            with patch.object(library_facts, 'fingerprint', return_value='current'):
                cache = library_facts.read_cache(path)
                self.assertEqual(cache['prelude'][('expr', 1, 2, 1, 3)], 1)
            with patch.object(library_facts, 'fingerprint', return_value='changed'):
                self.assertIsNone(library_facts.read_cache(path))

    def test_missing_cache_uses_runtime_analysis(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertIsNone(library_facts.read_cache(Path(folder) / 'missing.json'))

    def test_checked_in_facts_match_source_and_collector(self):
        self.assertIsNotNone(library_facts.read_cache(library_facts.CACHE),
            "Regenerate core optional facts: python3 -I interpreter/library_facts.py --write")

    def test_cached_library_execution_needs_no_body_analysis(self):
        from collection_values.test_functions import invoke
        from evaluation.context import Syntax
        from types import SimpleNamespace
        from interpreter.eval import Interpreter
        from interpreter.values import ListVal
        with patch('interpreter.eval._LIBRARY', None), \
             patch('interpreter.eval.fparser.load_grammar', return_value=Syntax()):
            runtime = Interpreter('', linked=(None, SimpleNamespace(tree=('module', []), key=None)))
            self.assertIsNotNone(runtime.lib['collections']['cached_actions'])
            with patch('interpreter.eval.library_optional_facts', side_effect=AssertionError('cached body was analysed')):
                queue = invoke(runtime, 'Deque', 'fromList', None, [ListVal([])])
                self.assertIsNone(invoke(runtime, 'Deque', 'popBack', queue, []))

    def test_library_declaration_queries_are_shared_but_runtime_classes_are_fresh(self):
        from collection_values.test_functions import evaluator
        from interpreter import eval as evaluation
        first = evaluator()
        original = evaluation.find
        def find(node, rule):
            if rule == 'fieldDecl':
                raise AssertionError('repeated field search through immutable library syntax')
            return original(node, rule)
        with patch.object(evaluation, 'find', side_effect=find):
            second = evaluator()
        self.assertIsNot(first.classes['Deque'], second.classes['Deque'])
        self.assertIsNot(first.classes['Deque'].methods, second.classes['Deque'].methods)
        self.assertIs(first.classes['Deque'].node, second.classes['Deque'].node)

    def test_uncached_syntax_kind_needs_no_source_span(self):
        from collection_values.test_functions import evaluator
        from interpreter.eval import Env
        runtime = evaluator()
        entry = runtime.lib['collections']
        node = entry['tree']
        runtime.library_optional_actions.pop(id(node), None)
        with patch('interpreter.type_facts.optional_site', side_effect=AssertionError('unneeded source span')):
            self.assertIsNone(runtime.optional_adjust(None, node, Env()))

    def test_generator_serialises_positions_without_checkout_paths(self):
        entries = {'prelude': {'facts_context': {'rec': object()}, 'tree': object(),
                               'file': '/checkout/prelude.ft', 'module': 'fortis.prelude'}}
        actions = {('/checkout/prelude.ft', 'expr', 3, 4, 3, 8): 1}
        with patch('interpreter.eval.library', return_value=entries), \
             patch('names.Library', return_value=object()), \
             patch('interpreter.type_facts.optional_actions', return_value=actions), \
             patch.object(library_facts, 'fingerprint', return_value='source'):
            self.assertEqual(library_facts.generate(), {
                'schema': 1, 'fingerprint': 'source',
                'modules': {'prelude': [['expr', 3, 4, 3, 8, 1]]}})
