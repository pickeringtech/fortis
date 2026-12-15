"""The sqlite binding's front end against the shared block table (LR 16.3; X-993, X-1406)."""
import unittest
from support import read_cases, table_tests
from checker import sql_binding

SCHEMAS = {row['name']: row['expect'] for row in read_cases('data/block_schemas.json')}


def check(test, data, expect):
    test.assertEqual(sql_binding.case_outcome(data, SCHEMAS), expect)


class SqlBlocks(unittest.TestCase):
    def test_every_case_names_a_schema(self):
        for row in read_cases('data/blocks.json'):
            self.assertIn(row['input']['schema'], SCHEMAS, row['name'])

    def test_slots_cannot_be_forged_by_text(self):
        # U+FFFF in the text is text: hole identity belongs to offsets, as for html blocks
        schema = SCHEMAS['shop']
        data = {'schema': 'shop', 'segments': ["SELECT * FROM items WHERE name = '￿' AND stock > ", ''],
                'holes': ['Int'], 'expected': 'Query[Item]'}
        self.assertIn('statement', sql_binding.case_outcome(data, {'shop': schema}))

    def test_placeholders_follow_the_dialect(self):
        self.assertEqual(sql_binding.placeholders(['a = ', ' AND b = ', ''], sql_binding.DIALECTS['sqlite']), 'a = ? AND b = ?')
        self.assertEqual(sql_binding.placeholders(['a = ', ' AND b = ', ''], sql_binding.DIALECTS['postgres']), 'a = $1 AND b = $2')

    def test_types_show_their_fortis_spelling(self):
        for spelling in ['Int', 'Int<1..20>', 'Int<0..>', 'Int<..5>', 'String<scalars: 1..40>', 'Int32', 'Float', 'Bool', 'StringView']:
            t, optional = sql_binding.parse_type(spelling)
            self.assertEqual((t.show(), optional), (spelling, False))
        t, optional = sql_binding.parse_type('UInt')
        self.assertEqual((t.show(), t.bounds()), ('UInt64', (0, (1 << 64) - 1)))

    def test_header_keys_are_in_a_fixed_order(self):
        self.assertEqual(sql_binding.header('sqlite', ['Int'], ['String?'], [('a', 'b')], scalar=False),
                         '/*fortis.data {"dialect":"sqlite","params":["Int"],"columns":["String?"],"fields":{"a":"b"}}*/')


table_tests(SqlBlocks, 'data/blocks.json', check)


SHOP = SCHEMAS and read_cases('data/block_schemas.json')[0]['input']['source']


class SqlBlocksInTheChecker(unittest.TestCase):
    """The binding inside the Python checker: holes, models and expected types from the module (16.3)."""

    def check(self, body):
        import names
        import parser
        from support import ROOT
        from checker.check import check_source
        lib = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))
        source = SHOP.replace('import fortis.data.sqlite { Sqlite }\n', 'import fortis.data.sqlite { Sqlite }\nimport fortis.data { Db, Query, Change }\n') + body
        return [r for r in check_source(lib, source, 'sql_blocks_unit.ft') if r.get('severity') != 'warning']

    def test_the_schema_source_checks(self):
        self.assertEqual(self.check(''), [])

    def test_an_accepted_block_elaborates(self):
        from checker import html
        before = len(html.EXPANSIONS)
        records = self.check('try func mine(db: Db, who: AccountId) List[Order] {\n'
                             '  let rows: Query[Order] = ```sqlite SELECT * FROM orders WHERE owner = ${who}```\n'
                             '  return rows.all(db) or fail\n}\n')
        self.assertEqual(records, [])
        self.assertGreater(len(html.EXPANSIONS), before)

    def test_a_record_names_the_offending_character(self):
        records = self.check('pure func large(least: Int<1..20>) Query[Order] => ```sqlite SELECT * FROM orders WHERE quantitty >= ${least}```\n')
        self.assertEqual([(r['code'], r['fields']['binding']) for r in records], [('E-NAM-001', 'sqlite')])
        line = (SHOP.count('\n') + 2)
        self.assertEqual((records[0]['line'], records[0]['column']), (line, 89))

    def test_a_hole_takes_its_type_from_the_module(self):
        records = self.check('pure func mine(id: OrderId) Query[Order] => ```sqlite SELECT * FROM orders WHERE owner = ${id}```\n')
        self.assertEqual([r['code'] for r in records], ['E-EMB-004'])
        self.assertEqual(records[0]['fields']['found'], 'OrderId')

    def test_a_fallible_hole_is_refused(self):
        records = self.check('try func mine(text: String) Query[Order] => ```sqlite SELECT * FROM orders WHERE quantity = ${text as Int or fail}```\n')
        self.assertIn('E-EMB-004', [r['code'] for r in records])

    def test_a_string_row_is_a_scalar(self):
        self.assertEqual(self.check('pure func names() Query[String] => ```sqlite SELECT login FROM users```\n'), [])

    def test_only_generated_code_constructs_a_block_value(self):
        records = self.check('pure func forged() Change => Change(statement: "DELETE FROM orders", params: List[String].of())\n')
        self.assertIn('E-NAM-004', [r['code'] for r in records])


class ExpansionFiles(unittest.TestCase):
    def test_a_module_named_from_the_checkout_finds_its_expansions_from_another_folder(self):
        # D-2660: the checker names a module with models from the checkout, and the run by the file's own name
        import os
        from checker import html
        key = (html.expansion_file('tests/python/typing_rules/test_sql_blocks.py'), 3, 5, '```sqlite x```')
        html.EXPANSIONS[key] = ('marker',)
        try:
            node = ('primaryExpr', [__import__('lexer').Token('BLOCK', '```sqlite x```', 3, 5)])
            html.apply_expansions(node, os.path.basename('test_sql_blocks.py'))
            self.assertEqual(node[1][1], ('marker',))
        finally:
            del html.EXPANSIONS[key]


class Oracle(unittest.TestCase):
    def test_sqlite_gives_every_accepted_statement_the_types_the_binding_inferred(self):
        # conformance/tools/sql_oracle.py: each accepted statement on empty and filled STRICT tables, every value checked
        import contextlib
        import io
        import sql_oracle
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            status = sql_oracle.main([])
        self.assertEqual(status, 0, out.getvalue())


class ModelsInAPackage(unittest.TestCase):
    """A block sees the models its module declares or imports, and no other (the owner's decision of 9 December, Q4):
    the module's imports say what its SQL touches. Both checkers, through their command lines."""

    def test_only_imported_models_are_visible(self):
        import json
        import shutil
        import subprocess
        import sys
        import tempfile
        from pathlib import Path
        from support import ROOT
        (ROOT / 'build').mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT / 'build') as folder:
            root = Path(folder)
            (root / 'project.yaml').write_text('name: shop\nversion: 1.0.0\nroot: reader\nexports: [models, reader, stranger]\n', encoding='utf-8', newline='')
            (root / 'src').mkdir()
            (root / 'src' / 'models.ft').write_text(
                'export type OrderId = Int<1..>\n\nexport model Order {\n  table: "orders"\n  key id: OrderId\n  quantity: Int<1..20>\n}\n',
                encoding='utf-8', newline='')
            block = 'pure func large() Query[Int<0..>] => ```sqlite SELECT COUNT(*) FROM orders WHERE quantity > 3```\n'
            (root / 'src' / 'reader.ft').write_text(
                'import fortis.data { Query }\nimport fortis.data.sqlite { Sqlite }\nimport shop.models { Order }\n\n'
                'export pure func count(o: Order) Int => o.quantity\n\nexport ' + block, encoding='utf-8', newline='')
            (root / 'src' / 'stranger.ft').write_text(
                'import fortis.data { Query }\nimport fortis.data.sqlite { Sqlite }\n\nexport ' + block, encoding='utf-8', newline='')
            commands = [[sys.executable, '-I', str(ROOT / 'bin' / 'fortis'), 'check', str(root)]]
            native = ROOT / 'compiler' / 'target' / 'release' / 'fortisc'
            if native.exists():
                commands.append([str(native), 'check', str(root)])
            found = []
            for command in commands:
                run = subprocess.run(command, capture_output=True, text=True, encoding='utf-8', timeout=600, cwd=ROOT)
                records = [json.loads(line) for line in (run.stdout + run.stderr).splitlines() if line.startswith('{')]
                found.append(sorted((Path(r['file']).name, r['code'], r['line'], r['column']) for r in records if r.get('severity') != 'warning'))
            self.assertEqual(found[0], [('stranger.ft', 'E-NAM-001', 4, 76)], found)
            self.assertTrue(all(f == found[0] for f in found), found)
