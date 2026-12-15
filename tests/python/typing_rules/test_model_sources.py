"""Model metadata keeps the declaring module's identities across imports."""
import os
import tempfile
import unittest
from pathlib import Path

from support import ROOT, table_tests
from checker import models
from checker.model_sources import package_context


def imported_case(test, data, expect):
    for name, source in data['files'].items():
        test.source(name, source)
    file = test.source('rows', data['source'])
    definitions, _, _ = package_context(data['source'], str(file))
    _, problems = models.analyse(data['source'], definitions)
    test.assertEqual([p['code'] for p in problems], expect['codes'], problems)


class ModelSources(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'project.yaml').write_text('name: shop\nversion: 1.0.0\nroot: rows\nexports: [rows]\n', encoding='utf-8', newline='')
        (self.root / 'src').mkdir()

    def source(self, name, text):
        file = self.root / 'src' / (name + '.ft')
        file.write_text(text, encoding='utf-8', newline='')
        return file

    def test_dependencies_require_the_resolvers_graph(self):
        dependency = self.root / 'packages' / 'hidden@1.0.0'
        (dependency / 'src').mkdir(parents=True)
        (dependency / 'project.yaml').write_text('name: hidden\nversion: 1.0.0\nexports: [types]\n', encoding='utf-8', newline='')
        (dependency / 'src/types.ft').write_text('export type Id = Int32\n', encoding='utf-8', newline='')
        with (self.root / 'project.yaml').open('a', encoding='utf-8', newline='') as stream:
            stream.write('dependencies:\n  hidden: 1.0.0\n')
        source = 'import hidden.types { Id }\n'
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        self.assertNotIn('Id', definitions)

    def test_imported_columns_keep_defining_scope(self):
        self.source('types', 'export type Id = Int\nexport enum Kind { Tea\nCoffee }\n')
        source = ('import fortis.data\nimport shop.types { Id, Kind }\n'
                  'class Int {}\nmodel Item { table: "items"\nkey id: Id\nkind: Kind\n}\n')
        file = self.source('rows', source)
        definitions, visible, combinations = package_context(source, str(file))
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertTrue(found[0].key.generated)
        self.assertEqual(found[0].columns[1].enum_variants, ['Tea', 'Coffee'])

    def test_importer_combinations_reach_declaration(self):
        source = 'import fortis.data\nexport model Item { table: "items"\nkey id: Int\nname: String\nstock: Int\n}\n'
        file = self.source('rows', source)
        self.source('one', 'import shop.rows { Item }\nfunc use() { let q = Item.where(stock: 2) }\n')
        self.source('two', 'import shop as rows\nfunc use() { let q = rows.Item.where(name: "tea", stock: 3) }\n')
        definitions, visible, combinations = package_context(source, str(file))
        self.assertEqual(combinations['Item'], {(2,), (1, 2)})
        importer = self.root / 'src/two.ft'
        definitions, visible, combinations = package_context(importer.read_text(encoding='utf-8'), str(importer))
        self.assertEqual([m.name for m in visible], ['rows.Item'])
        calls, problems = models.where_calls(importer.read_text(encoding='utf-8'), visible)
        self.assertEqual(problems, [])
        self.assertEqual([(name, fields) for name, fields, _ in calls], [('rows.Item', (1, 2))])

    def test_a_module_named_from_the_checkout_is_found_from_its_own_folder(self):
        # the interpreter's link names a module by its path from the checkout; a person's package is elsewhere, and
        # they run it from its folder, so that path from the folder names nothing (D-2450)
        source = 'import fortis.data\nexport model Item { table: "items"\nkey id: Int\nname: String\n}\n'
        file = self.source('rows', source)
        self.source('one', 'import shop.rows { Item }\nfunc use() { let q = Item.where(name: "tea") }\n')
        named = os.path.relpath(file, ROOT)
        # a folder deeper than the checkout, so that the path's `..` steps do not all stop at the file system's root
        folder = self.root.joinpath(*['deep'] * (len(ROOT.resolve().parts) + 1))
        folder.mkdir(parents=True)
        before = os.getcwd()
        os.chdir(folder)
        self.addCleanup(os.chdir, before)
        _, _, combinations = package_context(source, named)
        self.assertEqual(combinations['Item'], {(1,)})
        importer = os.path.relpath(self.root / 'src/one.ft', ROOT)
        _, visible, _ = package_context((self.root / 'src/one.ft').read_text(encoding='utf-8'), importer)
        self.assertEqual([m.name for m in visible], ['Item'])

    def test_unexported_or_shadowed_model_is_not_imported(self):
        self.source('rows', 'import fortis.data\nmodel Item { table: "items"\nkey id: Int\n}\n')
        source = 'import shop.rows { Item }\nclass Item {}\n'
        file = self.source('consumer', source)
        _, visible, _ = package_context(source, str(file))
        self.assertEqual(visible, [])

    def test_transitive_nominal_and_module_alias(self):
        self.source('base', 'export type Id = UInt16\n')
        self.source('types', 'import shop.base as base\nexport type Id = base.Id\n')
        source = 'import fortis.data\nimport shop.types as types\nmodel Item { table: "items"\nkey id: types.Id\n}\n'
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertEqual(found[0].key.hi, 65535)
        self.assertTrue(found[0].key.generated)

    def test_current_source_overrides_disk(self):
        source = 'import fortis.data\nmodel Item { table: "items"\nkey id: Int\nname: String\n}\n'
        file = self.source('rows', source)
        changed = source.replace('name: String', 'title: String') + 'func use() { let q = Item.where(title: "tea") }\n'
        _, visible, combinations = package_context(changed, str(file))
        self.assertEqual([c.name for c in visible[0].columns], ['id', 'title'])
        self.assertEqual(combinations['Item'], {(1,)})

    def test_imported_scalar_spelling_shadows_builtin(self):
        self.source('types', 'export class String {}\n')
        source = 'import fortis.data\nimport shop.types { String }\nmodel Item { table: "items"\nkey id: Int\nname: String\n}\n'
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        _, problems = models.analyse(source, definitions)
        self.assertEqual([p['code'] for p in problems], ['E-DATA-003'])

    def test_package_fixture_shared_combinations(self):
        fixture = ROOT / 'tests/fixtures/data/model_imports/src/rows.ft'
        definitions, visible, combinations = package_context(fixture.read_text(encoding='utf-8'), str(fixture))
        found, problems = models.analyse(fixture.read_text(encoding='utf-8'), definitions)
        self.assertEqual(problems, [])
        self.assertEqual(found[0].columns[2].lo, 0)
        self.assertEqual(found[0].columns[2].hi, 100)
        self.assertEqual(combinations, {'Item': {(1,), (1, 2)}})

    def test_dependency_module_exports_are_respected(self):
        dependency = self.root / 'packages' / 'ids@1.0.0'
        (dependency / 'src').mkdir(parents=True)
        (dependency / 'project.yaml').write_text('name: ids\nversion: 1.0.0\nexports: [public]\n', encoding='utf-8', newline='')
        (dependency / 'src/public.ft').write_text('export type Id = Int32\n', encoding='utf-8', newline='')
        (dependency / 'src/private.ft').write_text('export type Secret = Int\n', encoding='utf-8', newline='')
        with (self.root / 'project.yaml').open('a', encoding='utf-8', newline='') as stream:
            stream.write('dependencies:\n  ids: 1.0.0\n')
        source = 'import ids.public { Id }\nimport ids.private { Secret }\n'
        file = self.source('rows', source)
        import project
        with project.with_model_packages([project.Package(str(self.root)), project.Package(str(dependency))]):
            definitions, _, _ = package_context(source, str(file))
        self.assertEqual(models.type_shape('Id', definitions)[5], 2147483647)
        self.assertNotIn('Secret', definitions)

    def test_imported_where_rewrites_without_redeclaring_model(self):
        fixture = ROOT / 'tests/fixtures/data/model_imports/src/qualified.ft'
        result = models.elaborate(fixture.read_text(encoding='utf-8'), str(fixture))
        self.assertEqual(result.problems, [])
        self.assertIn('rows.Item.fortisDataWhere1(name:', result.text)
        self.assertNotIn('export class Item', result.text)

    def test_defining_module_emits_importers_combinations(self):
        fixture = ROOT / 'tests/fixtures/data/model_imports/src/rows.ft'
        result = models.elaborate(fixture.read_text(encoding='utf-8'), str(fixture))
        self.assertEqual(result.problems, [])
        self.assertIn('func fortisDataWhere1(', result.text)
        self.assertIn('func fortisDataWhere1_2(', result.text)

    def test_imported_constants_keep_constructor_identity(self):
        self.source('types', 'export type Id = Int\nexport const initial = Id(7)\nexport const base = 2 + 3\nexport const stock = base * 2\n')
        source = ('import fortis.data\nimport shop.types as types\n'
                  'model Item { table: "items"\nkey id: Int\nitem: types.Id = types.initial\nstock: Int = types.stock\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        self.assertEqual(definitions.constants['types.initial'], 'types.Id(7)')
        self.assertEqual(models.constant(definitions.constants['types.stock'], {}), 10)
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertEqual([c.default_value for c in found[0].columns[1:]], [7, 10])

    def test_imported_default_does_not_rebind_unseen_nominal(self):
        self.source('types', 'export type Id = Int\nexport const initial = Id(7)\n')
        source = ('import fortis.data\nimport shop.types { initial }\ntype Id = Int\n'
                  'model Item { table: "items"\nkey id: Int\nitem: Id = initial\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        _, problems = models.analyse(source, definitions)
        self.assertEqual([p['code'] for p in problems], ['E-DATA-004'])

    def test_active_graph_collects_downstream_dependency_calls(self):
        import project
        dependency = self.root / 'external' / 'rows'
        (dependency / 'src').mkdir(parents=True)
        (dependency / 'project.yaml').write_text('name: rows\nversion: 1.0.0\nroot: items\nexports: [items]\n', encoding='utf-8', newline='')
        model_source = 'import fortis.data\nexport model Item { table: "items"\nkey id: Int\nname: String\n}\n'
        model_file = dependency / 'src/items.ft'
        model_file.write_text(model_source, encoding='utf-8', newline='')
        with (self.root / 'project.yaml').open('a', encoding='utf-8', newline='') as stream:
            stream.write('dependencies:\n  rows: 1.0.0\n')
        self.source('queries', 'import rows { Item }\nfunc use() { let q = Item.where(name: "tea") }\n')
        packages = [project.Package(str(self.root)), project.Package(str(dependency))]
        with project.with_model_packages(packages):
            _, _, combinations = package_context(model_source, str(model_file))
        self.assertEqual(combinations, {'Item': {(1,)}})
        self.assertEqual(project.model_packages(), ())

    def test_dependency_loader_and_interpreter_replay_same_combinations(self):
        import parser
        import resolve
        import tree
        from interpreter import link
        dependency = self.root / 'external' / 'rows'
        (dependency / 'src').mkdir(parents=True)
        (dependency / 'project.yaml').write_text('name: rows\nversion: 1.0.0\nroot: items\nexports: [items]\n', encoding='utf-8', newline='')
        (dependency / 'src/items.ft').write_text('import fortis.data\nexport model Item { table: "items"\nkey id: Int\nname: String\n}\n', encoding='utf-8', newline='')
        with (self.root / 'project.yaml').open('a', encoding='utf-8', newline='') as stream:
            stream.write('dependencies:\n  rows: 1.0.0\n')
        self.source('queries', 'import rows { Item }\nfunc use() { let q = Item.where(name: "tea") }\n')
        grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
        packages = resolve.PackageSet(str(self.root), str(self.root / 'external'), grammar)
        dependency_module = packages.packages['rows'].modules['items']
        self.assertEqual(dependency_module.di_records, [])
        self.assertIn('fortisDataWhere1', [t.text for t in tree.tokens(dependency_module.tree)])
        linked, _ = link.link(packages, grammar, 'queries')
        self.assertIn('fortisDataWhere1', [t.text for t in tree.tokens(linked.modules['rows.items'].tree)])

    def test_imported_enum_default_and_string_keep_spelling(self):
        self.source('types', 'export enum Kind { Tea\nCoffee }\nexport const kind = Kind.Tea\nexport const label = "Kind.Tea coffee"\n')
        source = ('import fortis.data\nimport shop.types as types\n'
                  'model Item { table: "items"\nkey id: Int\nkind: types.Kind = types.kind\nlabel: String = types.label\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertEqual([c.default_value for c in found[0].columns[1:]], ['Tea', 'Kind.Tea coffee'])

    def test_default_constructor_and_enum_aliases_compare_by_identity(self):
        self.source('types', 'export type Id = Int\nexport const initial = Id(7)\nexport enum Kind { Tea\nCoffee }\nexport const kind = Kind.Tea\n')
        source = ('import fortis.data\nimport shop.types { Id, initial, Kind, kind }\n'
                  'import shop.types as types\n'
                  'model Item { table: "items"\nkey id: Int\nitem: types.Id = initial\nkind: types.Kind = kind\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertEqual([c.default_value for c in found[0].columns[1:]], [7, 'Tea'])

    def test_cyclic_imports_with_acyclic_types_keep_scalar_identity(self):
        self.source('a', 'import shop.b { Other }\nexport type Id = Int\n')
        self.source('b', 'import shop.a { Id }\nexport type Other = Id\n')
        source = 'import fortis.data\nimport shop.b { Other }\nmodel Item { table: "items"\nkey id: Other\n}\n'
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertTrue(found[0].key.generated)

    def test_cyclic_imported_aliases_and_constants_are_refused(self):
        self.source('a', 'import shop.b { Other, other }\nexport type Id = Other\nexport const initial = other\n')
        self.source('b', 'import shop.a { Id, initial }\nexport type Other = Id\nexport const other = initial\n')
        source = 'import fortis.data\nimport shop.a { Id, initial }\nmodel Item { table: "items"\nkey id: Int\nvalue: Id\nstock: Int = initial\n}\n'
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        _, problems = models.analyse(source, definitions)
        self.assertEqual([p['code'] for p in problems], ['E-DATA-003', 'E-DATA-004'])

    def test_imported_builtin_constructor_cannot_be_rebound(self):
        self.source('types', 'export const initial = Int(7)\n')
        source = ('import fortis.data\nimport shop.types { initial }\ntype Int = Int32\n'
                  'model Item { table: "items"\nkey id: Int\nstock: Int = initial\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        _, problems = models.analyse(source, definitions)
        self.assertEqual([p['code'] for p in problems], ['E-DATA-004'])

    def test_plain_model_is_exported_to_sibling_module(self):
        self.source('rows', 'import fortis.data\nmodel Item { table: "items"\nkey id: Int\nname: String\n}\n')
        source = 'import shop.rows { Item }\nfunc use() { let q = Item.where(name: "tea") }\n'
        file = self.source('queries', source)
        _, visible, _ = package_context(source, str(file))
        self.assertEqual([m.name for m in visible], ['Item'])
        calls, problems = models.where_calls(source, visible)
        self.assertEqual(problems, [])
        self.assertEqual(calls[0][1], (1,))

    def test_qualified_prelude_scalars_keep_builtin_identity(self):
        source = ('import fortis.data\nimport fortis.prelude as p\n'
                  'model Item { table: "items"\nkey id: p.Int\nvalue: p.Int64 = Int(7)\nname: p.String\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        found, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])
        self.assertFalse(found[0].key.generated)
        self.assertEqual(found[0].columns[1].default_value, 7)

    def test_imported_constant_annotation_preserves_type(self):
        self.source('types', 'export const initial: Float = 3\n')
        source = 'import fortis.data\nimport shop.types { initial }\nmodel Item { table: "items"\nkey id: Int\nvalue: Int = initial\n}\n'
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        _, problems = models.analyse(source, definitions)
        self.assertEqual([p['code'] for p in problems], ['E-DATA-004'])

    def test_imported_nominal_annotation_and_alias_keep_identity(self):
        self.source('types', 'export type Count = Int\nexport const initial: Count = Count(3)\n')
        source = ('import fortis.data\nimport shop.types { Count, initial }\nimport shop.types as types\n'
                  'model Item { table: "items"\nkey id: Int\nvalue: types.Count = initial\n}\n')
        file = self.source('rows', source)
        definitions, _, _ = package_context(source, str(file))
        _, problems = models.analyse(source, definitions)
        self.assertEqual(problems, [])


table_tests(ModelSources, "data/imports.json", imported_case)
