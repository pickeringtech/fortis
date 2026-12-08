"""Constant model defaults follow Fortis arithmetic, escapes and SQL storage."""
import sqlite3
import unittest
from support import table_tests, ROOT
import names
import parser
from checker.check import check_source

LIBRARY = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))
from checker.models import analyse, sql_value, statements


def check(test, data, expect):
    found, problems = analyse(data['source'])
    test.assertEqual([p['code'] for p in problems], expect['codes'])
    if problems:
        return
    records = check_source(LIBRARY, data['source'], 'model-default.ft')
    test.assertEqual([r for r in records if r.get('severity') == 'error'], [])
    column = found[0].columns[1]
    test.assertEqual(sql_value(column.default_value), expect['sql_default'])
    database = sqlite3.connect(':memory:')
    try:
        database.execute(statements(found[0])['createTable'])
        database.execute('INSERT INTO "items" ("id") VALUES (1)')
        test.assertEqual(database.execute('SELECT "value" FROM "items"').fetchone()[0], column.default_value)
    finally:
        database.close()


class ModelDefaults(unittest.TestCase):
    pass


table_tests(ModelDefaults, 'data/defaults.json', check)

class GeneratedStrings(unittest.TestCase):
    def test_fortis_literal_roundtrip(self):
        from checker.models import constant, ft_string
        values = [''.join(chr(i) for i in range(32)), '茶😀', '"quoted" \\slashes\\', '${value}', '\\${value}', 'a\0b']
        for value in values:
            with self.subTest(value=value):
                self.assertEqual(constant(ft_string(value), {}), value)
