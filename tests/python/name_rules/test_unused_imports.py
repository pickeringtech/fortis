"""LR 4.3, X-809: import use follows the resolved binding."""
import unittest
from support import table_tests
from name_rules.test_resolution import library
from names import Resolver
from lexer import lex
from conformance.generated.fortis_parser import FortisParser

def check(test, data, expect):
    r = Resolver(library(), 'unit.ft')
    r.resolve_module(FortisParser(lex(data['source'])).parse('module'))
    records = r.unused_imports(data['strict'])
    actual = [dict(code=x['code'], severity=x['severity'], name=x['fields']['name'], module=x['fields']['candidates'][0]) for x in records]
    test.assertEqual(actual, expect)
    for record in records:
        test.assertEqual(__import__('diagnostics').validate(record), [])
        test.assertEqual((record['line'], record['column']), (1, 8))

class UnusedImports(unittest.TestCase): pass
table_tests(UnusedImports, 'names/unused_imports.json', check)

class ImportLintCollection(unittest.TestCase):
    def test_lints_do_not_stop_or_escape_a_check(self):
        from names import with_import_lints
        source = 'import acme.items\nfunc f() {}'
        def run():
            return Resolver(library(), 'unit.ft').resolve_module(FortisParser(lex(source)).parse('module'))
        self.assertEqual(run(), [])
        self.assertEqual([r['severity'] for r in with_import_lints(False, run)], ['warning'])
        self.assertEqual([r['severity'] for r in with_import_lints(True, run)], ['error'])
        self.assertEqual(run(), [])

    def test_nested_collection_restores_after_failure(self):
        from names import with_import_lints
        def run():
            with self.assertRaises(RuntimeError):
                with_import_lints(True, lambda: (_ for _ in ()).throw(RuntimeError('stop')))
            r = Resolver(library(), 'unit.ft')
            return r.resolve_module(FortisParser(lex('import acme.items\nfunc f() {}')).parse('module'))
        self.assertEqual([r['severity'] for r in with_import_lints(False, run)], ['warning'])

    def test_type_errors_take_precedence_over_lints(self):
        from names import with_import_lints
        failure = {'code': 'E-TYP-040', 'severity': 'error'}
        def run():
            r = Resolver(library(), 'unit.ft')
            r.resolve_module(FortisParser(lex('import acme.items\nfunc f() {}')).parse('module'))
            return [failure]
        self.assertEqual(with_import_lints(True, run), [failure])

    def test_nested_module_lints_yield_to_later_type_errors(self):
        from names import with_import_lints, collect_import_lints
        failure = {'code': 'E-TYP-040', 'severity': 'error'}
        def module():
            r = Resolver(library(), 'unit.ft')
            return r.resolve_module(FortisParser(lex('import acme.items\nfunc f() {}')).parse('module'))
        for strict in (False, True):
            self.assertEqual(with_import_lints(strict, lambda: collect_import_lints(module) + [failure]), [failure])
            self.assertEqual([r['code'] for r in with_import_lints(strict, lambda: collect_import_lints(module))], ['E-NAM-007'])

class AnnotationImportCheck(unittest.TestCase):
    def test_http_error_maps_pass_strict_check(self):
        from support import ROOT
        from mopup.test_checker import LIB
        from checker.check import check_source
        from names import with_import_lints
        path = ROOT / 'conformance/programs/http_failure_imports_used.ft'
        records = with_import_lints(True, lambda: check_source(LIB, path.read_text(encoding='utf-8'), str(path)))
        self.assertEqual(records, [])
