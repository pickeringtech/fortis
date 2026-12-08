"""Stream H: immutable library bodies use the generated parser once, with identical trees."""
import collections
import os
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from support import ROOT
from interpreter import eval as evaluation
from interpreter import library_facts
from conformance.generated.fortis_parser import FortisParser
import lexer, parser


class LibraryStartup(unittest.TestCase):
    def test_library_bodies_never_use_the_recogniser_and_are_parsed_once(self):
        recogniser = SimpleNamespace(parse=Mock(side_effect=AssertionError('recogniser traversed a library body')))
        calls = []
        parse = FortisParser.parse
        def counted(instance, start):
            calls.append(start)
            return parse(instance, start)
        # without the parse cache's entries (D-2230), so each body is parsed here: once, by the generated parser
        with patch.object(evaluation, '_LIBRARY', None), \
             patch.object(evaluation.fparser, 'load_grammar', return_value=recogniser), \
             patch.object(library_facts, 'read_cache', return_value=None), \
             patch.dict(os.environ, {parser.CACHE_ENV: 'off'}), \
             patch.object(parser, '_memo', collections.OrderedDict()), \
             patch.object(FortisParser, 'parse', counted):
            first = evaluation.library()
            self.assertIs(evaluation.library(), first)
            self.assertEqual(calls, ['module'] * len(evaluation.LIBRARY_MODULES))
            recogniser.parse.assert_not_called()

    def test_library_bodies_from_the_parse_cache_are_the_generated_parsers_trees(self):
        trees = {}
        with patch.object(evaluation, '_LIBRARY', None), patch.dict(os.environ, {parser.CACHE_ENV: 'off'}), \
             patch.object(parser, '_memo', collections.OrderedDict()):
            for module, entry in evaluation.library().items():
                trees[module] = entry['tree']
                fresh = FortisParser(lexer.lex((ROOT / 'library/fortis' / (module + '.ft')).read_text(encoding='utf-8'))).parse('module')
                self.assertEqual(entry['tree'], fresh)
            with patch.object(evaluation, '_LIBRARY', None), \
                 patch.object(FortisParser, 'parse', side_effect=AssertionError('parsed again')):
                for module, entry in evaluation.library().items():          # every body now from the memo
                    self.assertEqual(entry['tree'], trees[module])
                    self.assertIsNot(entry['tree'], trees[module])

    def test_generated_library_trees_equal_the_recogniser(self):
        grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
        for module in evaluation.LIBRARY_MODULES:
            with self.subTest(module=module):
                tokens = lexer.lex((ROOT / 'library/fortis' / (module + '.ft')).read_text(encoding='utf-8'))
                self.assertEqual(FortisParser(tokens).parse('module'), grammar.parse(tokens, 'module'))

    def test_same_size_same_mtime_source_change_rejects_cached_facts(self):
        import os, tempfile
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            paths = ['checker/source.py', 'library/fortis/prelude.ft',
                     'interpreter/type_facts.py', 'interpreter/library_facts.py',
                     'conformance/tools/tree.py', 'conformance/tools/names.py',
                     'conformance/tools/lexer.py', 'conformance/tools/parser.py',
                     'conformance/generated/fortis_parser.py', 'reference/grammar/fortis.ebnf']
            for name in paths:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('before', encoding='utf-8', newline='')
            cache = root / 'reference/library/optional-actions.json'
            cache.parent.mkdir(parents=True, exist_ok=True)
            with patch.object(library_facts, 'ROOT', root), patch.object(library_facts, 'CACHE', cache):
                import json
                cache.write_text(json.dumps({'schema': 1, 'fingerprint': library_facts.fingerprint(), 'modules': {}}), encoding='utf-8', newline='')
                self.assertEqual(library_facts.read_cache(cache), {})
                source = root / paths[0]
                previous = source.stat()
                source.write_text('after!', encoding='utf-8', newline='')
                os.utime(source, ns=(previous.st_atime_ns, previous.st_mtime_ns))
                self.assertIsNone(library_facts.read_cache(cache))
