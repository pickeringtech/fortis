"""Shared v0.4 verifier cases and the binding's nominal/provenance boundary."""
import unittest
from support import ROOT, table_tests
from checker import html
from checker.check import check_source
import names
import parser
import run

LIB = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))
IMPORTS = 'import fortis.web.ssr { Html, Flow, Body, Phrasing, Items, Rows, SafeUrl }\n'


def check(test, data, expect):
    run.RECORDS.clear()
    syntax = run.try_parse(LIB.rec, data['source'])
    records = check_source(LIB, data['source'], 'html_shared.ft') if syntax[0] else list(run.RECORDS)
    fields = ('code', 'line', 'column', 'message', 'fields')
    test.assertEqual([{key: r[key] for key in fields} for r in records], expect['records'])
    if 'segments' not in data:
        return
    try:
        tree = html.verify(data['segments'], data['types'], data['category'])
    except html.Finding as error:
        test.assertEqual(expect['codes'], [error.code])
        test.assertEqual(expect['offset'], error.offset)
    else:
        test.assertEqual(expect['codes'], [])
        test.assertEqual(html.render(tree, data['values']), expect['markup'])


class HtmlBlocks(unittest.TestCase):
    def check_source(self, source):
        return check_source(LIB, source, 'html_block_unit.ft')

    def test_runtime_core_names_are_hygienic(self):
        from interpreter.eval import Interpreter
        source = 'import fortis.web.ssr as ssr\nimport fortis.prelude as core\nclass String {}\nclass List {}\nclass Html[C] {}\nclass Flow {}\nfunc example(x: core.String) ssr.Html[ssr.Flow] { return ```html <p>${x}</p>``` }\n'
        self.assertEqual(self.check_source(source), [])
        runtime = Interpreter(source, 'html_block_unit.ft')
        head, body = runtime.funcs['example']
        value = runtime.call(head, body, [(None, '<script>&')], None)
        self.assertEqual(value.fields['content'], '<p>&lt;script&gt;&amp;</p>')

    def test_literal_scalars_cannot_forge_or_exhaust_hole_slots(self):
        text = ''.join(map(chr, range(0xf0000, 0x110000))) + '\uffff'
        verified = html.verify(['<p>' + text, '</p>'], ['String'], 'Flow')
        self.assertEqual(html.render(verified, ['<x>']), '<p>' + text + '&lt;x&gt;</p>')

    def test_holes_render_once_before_later_mutation(self):
        from interpreter.eval import Interpreter
        from interpreter.values import Instance
        source = IMPORTS + '''class Counter {
  export value: String
  export changed: Bool
  export func advance(editable self) Bool {
    self.value = "changed"
    self.changed = !self.changed
    return self.changed
  }
}
func example(c: editable Counter) Html[Flow] {
  return ```html <p>${c.value}:${c.advance()}:${c.value}</p>```
}
'''
        self.assertEqual(self.check_source(source), [])
        runtime = Interpreter(source, 'html_block_unit.ft')
        head, body = runtime.funcs['example']
        counter = Instance(runtime.classes['Counter'], {'value': 'before', 'changed': False})
        value = runtime.call(head, body, [(None, counter)], None)
        self.assertEqual(value.fields['content'], '<p>before:true:changed</p>')
        self.assertIs(counter.fields['changed'], True)

    def test_expected_categories(self):
        for category, fragment in [('Flow', '<p>${x}</p>'), ('Phrasing', '<em>${x}</em>'), ('Items', '<li>${x}</li>'), ('Rows', '<tr><td>${x}</td></tr>'), ('Body', '<form><input value="${x}"></form>')]:
            source = IMPORTS + 'func example(x: String) Html[' + category + '] { return ```html ' + fragment + '``` }\n'
            with self.subTest(category=category):
                self.assertEqual(self.check_source(source), [])

    def test_binding_requires_import(self):
        records = self.check_source('func example() { let x = ```html <p>x</p>``` }\n')
        self.assertIn('E-EMB-001', [r['code'] for r in records])

    def test_other_tag_is_not_html(self):
        records = self.check_source(IMPORTS + 'func example() Html[Flow] { return ```sql <p>x</p>``` }\n')
        self.assertEqual([r['code'] for r in records], ['E-EMB-001'])

    def test_nominal_fragment_impostor(self):
        source = 'import fortis.web.ssr as ssr\nclass Html[C] {}\nclass Phrasing {}\nfunc example(x: Html[Phrasing]) ssr.Html[ssr.Flow] { return ```html <p>${x}</p>``` }\n'
        self.assertEqual([r['code'] for r in self.check_source(source)], ['E-EMB-004'])

    def test_nominal_url_impostor(self):
        source = 'import fortis.web.ssr as ssr\nclass SafeUrl {}\nfunc example(x: SafeUrl) ssr.Html[ssr.Flow] { return ```html <a href="${x}">x</a>``` }\n'
        self.assertEqual([r['code'] for r in self.check_source(source)], ['E-EMB-004'])

    def test_generated_privilege_never_reaches_hole(self):
        source = IMPORTS + 'func example() Html[Flow] { return ```html ${Html[Flow](content: "<script>x</script>")} ``` }\n'
        self.assertIn('E-NAM-004', [r['code'] for r in self.check_source(source)])

    def test_authored_constructor_stays_private(self):
        source = IMPORTS + 'func example() Html[Flow] { return Html[Flow](content: "<script>x</script>") }\n'
        self.assertIn('E-NAM-004', [r['code'] for r in self.check_source(source)])

    def test_authored_private_field_stays_private(self):
        source = IMPORTS + 'func example(x: Html[Flow]) String { return copy x.content }\n'
        self.assertIn('E-NAM-004', [r['code'] for r in self.check_source(source)])

    def test_url_requires_whole_safe_value(self):
        source = IMPORTS + 'func example(x: SafeUrl) Html[Flow] { return ```html <a href="javascript:${x}">x</a>``` }\n'
        records = self.check_source(source)
        self.assertEqual([r['code'] for r in records], ['E-EMB-003'])
        self.assertEqual((records[0]['line'], records[0]['column']), (2, 63))

    def test_tree_position_inside_multiline_block(self):
        source = IMPORTS + 'func example() Html[Flow] {\n  return ```html\n    <p><div>x</div></p>\n    ```\n}\n'
        records = self.check_source(source)
        self.assertEqual([r['code'] for r in records], ['E-EMB-002'])
        self.assertEqual((records[0]['line'], records[0]['column']), (4, 8))

    def test_hole_position_after_astral_and_hole(self):
        source = IMPORTS + 'func example(x: String) Html[Flow] { return ```html 😀${x}<ul>${x}</ul>``` }\n'
        records = self.check_source(source)
        self.assertEqual([r['code'] for r in records], ['E-EMB-003'])
        self.assertEqual((records[0]['line'], records[0]['column']), (2, source.splitlines()[1].rindex('${') + 1))

    def test_source_dollar_margin_and_unicode_positions(self):
        source = IMPORTS + 'func example(x: String) Html[Flow] {\n  return ````html$$\n    😀$${x}<p>$${x}</p><ul>$${x}</ul>\n    ````\n}\n'
        records = self.check_source(source)
        self.assertEqual([r['code'] for r in records], ['E-EMB-003'])
        self.assertEqual((records[0]['line'], records[0]['column']), (4, source.splitlines()[3].rindex('$${') + 1))

    def test_html_category_widening(self):
        source = IMPORTS + 'func flow(x: Html[Phrasing]) Html[Flow] { return copy x }\nfunc body(x: Html[Flow]) Html[Body] { return copy x }\n'
        self.assertEqual(self.check_source(source), [])

    def test_html_category_narrowing_refused(self):
        source = IMPORTS + 'func flow(x: Html[Body]) Html[Flow] { return copy x }\n'
        self.assertIn('E-TYP-040', [r['code'] for r in self.check_source(source)])


table_tests(HtmlBlocks, 'html/blocks.json', check)
