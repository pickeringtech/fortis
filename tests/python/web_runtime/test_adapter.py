"""Typed values and schema extraction around the shared form decoder."""
import support
import unittest
from interpreter.eval import Interpreter
from interpreter import web, web_adapter
from interpreter.values import EnumValue


class Adapters(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.it = Interpreter('''import fortis.host { Secret }
import fortis.web.forms { Shown }
class Fields[T] { value: T }
class Entry { name: String<scalars: 1..80>
 count: Int<1..100>
 password: Secret[String] }
func main() {}
''', 'web_adapter.ft')

    def test_typed_values_and_secret_exclusion(self):
        cls = self.it.classes['Entry']
        rows, descs = web_adapter.schema(self.it, cls)
        desc = ('form', cls, rows, descs)
        got = web_adapter.decode(self.it, desc, 'name=Ada&count=42&password=unrepeatable')
        self.assertIsInstance(got, EnumValue)
        self.assertEqual(got.variant, 'Valid')
        self.assertEqual(got.payload['value'].fields['count'], 42)
        got = web_adapter.decode(self.it, desc, 'name=&count=bad&password=unrepeatable')
        self.assertEqual(got.variant, 'Invalid')
        state = got.payload['shown'].fields['state']
        self.assertNotIn('unrepeatable', state)
        self.assertEqual(web.shown_get(state, 'count'), 'bad')
        self.assertEqual(web.shown_get(state, 'count', True), 'Enter a whole number from 1 to 100')

    def test_refined_secret_schema_and_binding(self):
        it = Interpreter('import fortis.host { Secret }\nimport fortis.web.forms { Shown }\nclass Entry { password: Secret[String<scalars: 2..4>] }', 'secret_form.ft')
        cls = it.classes['Entry']
        rows, descs = web_adapter.schema(it, cls)
        self.assertEqual(rows, [dict(name='password', optional=False, kind='secret', lo='2', hi='4')])
        desc = ('form', cls, rows, descs)
        for text, valid in [('😀é', True), ('abcd', True), ('x', False), ('unrepeatable', False)]:
            got = web_adapter.decode(it, desc, 'password=' + text)
            self.assertEqual(got.variant, 'Valid' if valid else 'Invalid')
            if not valid:
                state = got.payload['shown'].fields['state']
                self.assertEqual(web.shown_get(state, 'password'), '')
                self.assertEqual(web.shown_get(state, 'password', True), 'Enter 2 to 4 characters')

    def test_substituted_field_type_drives_the_schema(self):
        rows, _ = web_adapter.schema(self.it, self.it.classes['Fields'], {'T': ('int', -128, 127, 1, 100)})
        self.assertEqual(rows, [dict(name='value', optional=False, kind='int', min='-128', max='127', lo='1', hi='100')])

    def test_endpoint_limit_folds_the_whole_constant_expression(self):
        from interpreter.http_host import ProgramHost
        it = Interpreter('''import fortis.http.server { get, PublicApi, HttpLimits }
const cap = 256
class Routes {
 @get("/", limits: HttpLimits(bodyBytes: cap * 2))
 export PublicApi func get(self) Int { return 1 }
}
application Site { state: Routes
 routes: [Routes.get] }
''', 'web_limits.ft')
        self.assertEqual(ProgramHost(it).body_limit(0), 512)

    def test_unprefixed_variant_positions_belong_to_the_expected_enum(self):
        source = '''import fortis.host { Console }
enum Verdict { Valid(value: Int)
 Invalid(line: Int, detail: String) }
func verdict() Verdict { return Invalid(7, detail: "bad") }
func main(console: Console) {
 match verdict() {
  Valid(value) => { console.print("valid") }
  Invalid(line: line, detail: detail) => { console.print("${line}|${detail}") }
 }
}
'''
        for prefix in ["", "import fortis.web.forms { Form }\n"]:
            with self.subTest(imports_forms=bool(prefix)):
                it = Interpreter(prefix + source, 'variant_payload.ft')
                self.assertEqual(it.run_main([]), 0)
                self.assertEqual(it.out, ["7|bad"])


class LocalPathLiterals(unittest.TestCase):
    def test_checked_literals_materialise_at_each_context(self):
        from interpreter.values import Instance, optional_value
        source = '\n'.join([
            'import fortis.http.server { LocalPath }',
            'func direct() LocalPath => "/direct"',
            'func raw() LocalPath => """/raw"""',
            'func optional() LocalPath? => "/optional"',
            'func branch() LocalPath => if true { give "/branch" } else { give "/other" }',
            'func binding() LocalPath { let p: LocalPath = ("/binding")\n return p }',
            'func identity(path: LocalPath) LocalPath => copy path',
            'func argument() LocalPath => identity("/argument")',
        ])
        it = Interpreter(source, 'local_paths.ft')
        for name in ['direct', 'raw', 'optional', 'branch', 'binding', 'argument']:
            with self.subTest(name=name):
                head, body = it.funcs[name]
                got = it.call(head, body, [], None, None)
                if name == 'optional': got = optional_value(got)
                self.assertIsInstance(got, Instance)
                self.assertEqual(got.fields, {'value': '/' + name})
