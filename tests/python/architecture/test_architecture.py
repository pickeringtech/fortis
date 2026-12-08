import json
import unittest
from pathlib import Path
import support
from checker import architecture


class ArchitectureTests(unittest.TestCase):
    def test_record_comparison_keeps_file(self):
        from frontend_check import architecture_records
        record = {'code': 'E-ARC-002', 'file': 'conformance/packages/architecture.domain-kit/src/domain.ft'}
        absolute = {**record, 'file': str(support.ROOT / record['file'])}
        self.assertNotEqual(architecture_records([record]), architecture_records([absolute]))
        self.assertEqual(architecture_records([record, absolute]), architecture_records([absolute, record]))

    def test_dynamic_key_walk_and_substitution(self):
        from checker.decls import DeclChecker
        from checker.types import DynamicT, Named, TypeParam
        dc = object.__new__(DeclChecker)
        dc.tparam_bounds = {}
        invalid = DynamicT(TypeParam('T'))
        self.assertEqual(dc.key_problems(invalid), [])
        self.assertEqual(dc.dynamic_problems(invalid)[0][0], 'E-TYP-172')
        interface = Named('Box', (TypeParam('T'),), package='pkg@1', origin='pkg.api')
        want = DynamicT(Named('Box', (Named('Int'),), package='pkg@1', origin='pkg.api'))
        self.assertEqual(dc.subst(DynamicT(interface), {'T': Named('Int')}), want)
        self.assertEqual(dc.subst(DynamicT(interface), {'Box': Named('Int')}), DynamicT(interface))

    def test_dynamic_type_positions(self):
        from checker import check
        import names
        import parser
        lib = names.Library(parser.load_grammar(str(support.ROOT / 'reference/grammar/fortis.ebnf')))
        for row in support.read_cases('architecture/dynamic.json'):
            with self.subTest(row['name']):
                records = check.check_source(lib, row['input']['source'], 'dynamic.ft')
                codes = {r['code'] for r in records if r['severity'] == 'error'}
                if row['expect']['code']:
                    self.assertIn(row['expect']['code'], codes, records)
                    self.assertNotIn('E-NAM-001', codes, records)
                else:
                    self.assertFalse(codes, records)

    def test_tparams_every_type_form(self):
        from checker.types import TypeParam, Named, DynamicT, OptionalT, LoanT, Refined, TupleT, RecordT, FnT, Unknown
        from checker.typer import Typer
        ty = object.__new__(Typer)
        t = TypeParam('T')
        n = Named('Box', (t,))
        forms = [t, n, DynamicT(n), OptionalT(t), LoanT(t, 'alias', 'x'),
                 Refined(n, None, None), TupleT((t,)), RecordT((('item', t),)),
                 FnT((t,), Named('Int')), FnT((), t)]
        for form in forms:
            with self.subTest(form=form):
                self.assertEqual(ty.tparams_of(form), {'T'})
        self.assertEqual(ty.tparams_of(Unknown('test')), set())
        self.assertEqual(ty.tparams_of(Named('Int')), set())

    def test_lambda_parameter_contexts(self):
        from checker import check
        import names
        import parser
        lib = names.Library(parser.load_grammar(str(support.ROOT / 'reference/grammar/fortis.ebnf')))
        for row in support.read_cases('architecture/lambdas.json'):
            with self.subTest(row['name']):
                errors = [r for r in check.check_source(lib, row['input']['source'], 'lambda.ft') if r['severity'] == 'error']
                self.assertEqual(not errors, row['expect']['accepted'], errors)
                if errors:
                    self.assertTrue(any(r['code'] == 'E-TYP-040' and r['fields']['actual_type'] == 'uninferred lambda parameter' for r in errors), errors)

    def test_flow_manifest_cases(self):
        import project
        import tempfile
        for row in support.read_cases('architecture/manifest.json'):
            with self.subTest(row['name']), tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / 'project.yaml'
                path.write_text('name: shop\nversion: 1.0.0\narchitecture: ' + row['input']['block'] + '\n', encoding='utf-8', newline='')
                code = ''
                try:
                    manifest = project.read_manifest(str(path))
                    try:
                        config = architecture.block(manifest['architecture'])
                        if 'domain' in row['expect']:
                            self.assertEqual(config['domain'], row['expect']['domain'])
                    except ValueError:
                        code = 'E-ARC-004'
                except project.ManifestError:
                    code = 'E-NAM-001'
                self.assertEqual(code, row['expect']['code'])

    def test_duplicate_manifest_keys(self):
        import project
        import tempfile
        for tail in ('architecture:\narchitecture:\n', 'architecture:\n  style: hexagonal\n  style: onion\n', 'architecture: {style: hexagonal, domain: [a, b], style: onion}\n'):
            with self.subTest(tail), tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / 'project.yaml'
                path.write_text('name: shop\nversion: 1.0.0\n' + tail, encoding='utf-8', newline='')
                with self.assertRaisesRegex(project.ManifestError, 'duplicate architecture'):
                    project.read_manifest(str(path))

    def test_shared_import_rules(self):
        path = Path(__file__).resolve().parents[2] / 'cases/architecture/rules.json'
        for case in support.read_cases('architecture/rules.json'):
            row = {'name': case['name'], **case['input'], **case['expect']}
            with self.subTest(row['name']):
                self.assertEqual(architecture.import_code(row['layer'], row['target']), row['code'])

    def test_prefix_boundary(self):
        self.assertTrue(architecture.matches('shop.domain', 'shop.domain.orders'))
        self.assertTrue(architecture.matches('shop.domain', 'shop.domain'))
        self.assertFalse(architecture.matches('shop.domain', 'shop.domainish'))

    def test_manifest_forms(self):
        expected = {'style': 'hexagonal', 'domain': ['shop.domain'], 'application': [], 'adapters': []}
        self.assertEqual(architecture.block({'style': 'hexagonal', 'domain': '[shop.domain]'}), expected)
        self.assertEqual(architecture.block('{ style: hexagonal, domain: [shop.domain], application: [], adapters: [] }'), expected)
        for raw in ('hexagonal', {'style': 'onion'}, {'style': 'hexagonal', 'domain': 'shop.domain'}, {'style': 'hexagonal', 'extra': '[]'}):
            with self.assertRaises(ValueError):
                architecture.block(raw)

    def test_authority_shared_cases(self):
        import names
        import parser
        from checker import check
        rec = parser.load_grammar(str(support.ROOT / 'reference/grammar/fortis.ebnf'))
        lib = names.Library(rec)
        for case in support.read_cases('architecture/authority.json'):
            row = {'name': case['name'], **case['input'], **case['expect']}
            with self.subTest(row['name']):
                previous = check.RECORD_TYPES
                check.RECORD_TYPES = True
                try:
                    records = check.check_source(lib, row['source'], 'architecture.ft', entry=None)
                    self.assertFalse([r for r in records if r['severity'] == 'error'], records)
                    found = architecture.check_module(check.LAST_TYPER, None, 'main', [(None, {'main': 'domain'})])
                    self.assertEqual(bool(found), row['authority'], found)
                    if 'subject' in row:
                        self.assertTrue(any('declaration ' + row['subject'] + ' ' in r['message'] for r in found), found)
                    import diagnostics
                    self.assertTrue(all(not diagnostics.validate(r) for r in found), found)
                finally:
                    check.RECORD_TYPES = previous

    def test_package_policies(self):
        import parser
        import resolve
        import project
        from checker import check
        rec = parser.load_grammar(str(support.ROOT / 'reference/grammar/fortis.ebnf'))
        for d in sorted((support.ROOT / 'conformance/packages').glob('architecture.*')):
            if not (d / 'expect.json').exists():
                continue
            with self.subTest(d.name):
                ex = json.loads((d / 'expect.json').read_text(encoding='utf-8'))
                try:
                    ps = resolve.PackageSet(str(d), str(d.parent), rec)
                    records = check.check_package(ps)
                except project.ManifestError as error:
                    records = [resolve.manifest_record(error, str(d / 'project.yaml'))]
                errors = {r['code'] for r in records if r.get('severity') == 'error'}
                if ex['verdict'] == 'reject':
                    self.assertIn(ex['code'], errors, records)
                    self.assertTrue(all(c.startswith('E-ARC') or c == ex['code'] for c in errors), records)
                else:
                    self.assertFalse(errors, records)
