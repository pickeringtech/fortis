"""LR 3: shared fenced-block lexical, parsing and coordinate cases."""
import unittest
from unittest.mock import patch
from support import ROOT, table_tests
import diagnostics
from lexer import lex, LexError, scan_block
import run
import parser
import ebnf


def check(test, source, expected):
    if expected.get('phase') == 'parse':
        recogniser = parser.Recogniser(ebnf.load(str(ROOT / 'reference/grammar/fortis.ebnf'))[0])
        run.RECORDS.clear()
        result = run.try_parse(recogniser, source, 'module' if expected.get('region') else 'expr')
        test.assertEqual((result[2], result[3], result[4]), (expected['code'], expected['line'], expected['col']))
    elif 'code' in expected:
        with test.assertRaises(LexError) as e:
            lex(source)
        test.assertEqual((e.exception.code, e.exception.line, e.exception.col), (expected['code'], expected['line'], expected['col']))
    else:
        if expected.get('region'):
            tokens = lex(source)
            region = next(t for t in tokens if t.kind == 'TEMPLATE')
            test.assertEqual(region.text, expected['text'])
            test.assertEqual([list(h) for h in region.interps], expected['holes'])
            test.assertFalse(any(t.kind == 'BLOCK' for t in tokens))
            return
        block = scan_block(source)
        test.assertEqual(block.text, expected['text'])
        test.assertEqual(block.segments, expected['segments'])
        test.assertEqual([list(h) for h in block.holes], expected['holes'])
        test.assertEqual(lex(source)[0].kind, 'BLOCK')


class Blocks(unittest.TestCase):
    def test_invalid_holes_do_not_offer_inapplicable_edits(self):
        recogniser = parser.Recogniser(ebnf.load(str(ROOT / 'reference/grammar/fortis.ebnf'))[0])
        for source in ('```html ${}```', '```html ${x +}```'):
            with self.subTest(source), patch.object(run, 'CURRENT_FILE', ['bad.ft']):
                run.RECORDS.clear()
                result = run.try_parse(recogniser, source, 'expr')
                self.assertEqual(result[2], 'E-SYN-013')
                self.assertTrue(run.RECORDS)
                for record in run.RECORDS:
                    self.assertIsNone(record.get('correction'))
                    self.assertEqual(diagnostics.validate(record), [])

    def test_many_inline_blocks_preserve_their_positions(self):
        tokens = [t for t in lex("```html x``` " * 1000) if t.kind == "BLOCK"]
        self.assertEqual(len(tokens), 1000)
        self.assertEqual(tokens[-1].col, 13 * 999 + 1)

    def test_quotas_inherit_outer_depth(self):
        source = 'func f() { let x = ' + '(' * 250 + '```html ${' + '(' * 8 + 'x' + ')' * 8 + '}```' + ')' * 250 + ' }'
        with self.assertRaises(LexError) as error:
            lex(source)
        self.assertEqual(error.exception.code, 'E-LIM-002')

    def test_raw_region_holes_share_nesting_quota(self):
        source = 'view Demo {${' + '(' * 256 + 'value' + ')' * 256 + '}}'
        with self.assertRaises(LexError) as error:
            lex(source)
        self.assertEqual(error.exception.code, 'E-LIM-002')

    def test_embed_is_reserved_without_a_file_form(self):
        self.assertEqual(lex("embed")[0].kind, "KW")

    def test_fences_in_strings_and_comments(self):
        tokens = lex('"```html x```" // ```html ignored\n')
        self.assertFalse(any(t.kind == 'BLOCK' for t in tokens))

    def test_positions_include_margin_and_unicode(self):
        block = scan_block('```html\r\n\t😀 ${name}\r\n\t```', line=3, col=7)
        self.assertEqual(block.positions, [(4, col) for col in range(2, 12)])


table_tests(Blocks, 'syntax/blocks.json', check)
