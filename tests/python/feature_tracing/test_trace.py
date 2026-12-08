"""v0.9 R11 (X-1208 to X-1210): the reading rules of feature tracing, in trace_check.py's independent implementation.
The tables are shared with fortis-trace's unit tests (tests/cases/trace/*.json); the fixtures under conformance/trace
pin each package's codes and exit status, which fortis-trace's tests/fixtures.rs also reads."""
import json
import os
import unittest
from support import ROOT, table_tests
import parser
import trace_check


def spec_case(test, data, expect):
    test.assertEqual(trace_check.spec_items(data['markdown']), expect['items'])


def id_case(test, data, expect):
    test.assertEqual(trace_check.is_id(data['word']), expect['id'])


def link_case(test, data, expect):
    link = trace_check.link_of(data['line'])
    if link is not None:
        link = {'verb': link['verb'], 'column': link['column'], 'words': [{'word': w, 'column': c} for w, c in link['words']]}
    test.assertEqual(link, expect['link'])


class SpecItems(unittest.TestCase):
    pass


class Ids(unittest.TestCase):
    pass


class Links(unittest.TestCase):
    pass


table_tests(SpecItems, 'trace/spec_items.json', spec_case)
table_tests(Ids, 'trace/ids.json', id_case)
table_tests(Links, 'trace/links.json', link_case)


class Fixtures(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rec = parser.load_grammar(str(ROOT / 'reference' / 'grammar' / 'fortis.ebnf'))
        cls.cwd = os.getcwd()
        os.chdir(ROOT)

    @classmethod
    def tearDownClass(cls):
        os.chdir(cls.cwd)

    def test_each_fixture_gives_its_codes_and_exit_status(self):
        base = ROOT / 'conformance' / 'trace'
        for name in sorted(os.listdir(base)):
            expect = json.loads((base / name / 'expect.json').read_text(encoding='utf-8'))
            lines, status = trace_check.oracle_trace(self.rec, f'conformance/trace/{name}/')
            codes = sorted({json.loads(l)['code'] for l in lines if '"code"' in l})
            self.assertEqual((codes, status), (expect['codes'], expect['exit']), name)

    def test_views_both_ways(self):
        t = trace_check.Traced(self.rec, 'conformance/trace/shop/')
        view = t.spec_view('SHOP-CHK-02')
        self.assertEqual([d['declaration'] for d in view['implemented_by']], ['domain.orders.price', 'domain.orders.EmptyCart'])
        self.assertEqual(view['features'], ['checkout'])
        self.assertIsNone(t.spec_view('SHOP-GLO-99'))           # a heading inside a fence is no item
        why = t.why('conformance/trace/shop/src/checkout.ft', 10)
        self.assertEqual((why['declaration'], [l['through'] for l in why['links']]), ('checkout.Checkout.place', ['checkout.Checkout']))
        self.assertIsNone(t.why('conformance/trace/shop/src/checkout.ft', 2))

    def test_errors_cover_the_package_and_warnings_the_traced_features(self):
        t = trace_check.Traced(self.rec, 'conformance/trace/malformed/')
        _, refunds = t.trace(['refunds'])
        self.assertNotIn('E-TRC-002', {r['code'] for r in refunds})      # orders' items are not traced
        self.assertIn('E-TRC-004', {r['code'] for r in refunds})

    def test_stray_links_and_implement_blocks(self):
        """D-1952 (X-1294): a link line no documentation run holds is E-TRC-004 at its line, and a raw string's line is
        no link; D-1951 (X-1200): an `implement` block's method is a member of the type the block is for."""
        t = trace_check.Traced(self.rec, 'conformance/trace/stray/')
        stray = sorted((r['line'], r['column'], r['fields']['item']) for r in t.errors if r['code'] == 'E-TRC-004')
        self.assertEqual(stray, [(4, 6, 'BOX-02'), (13, 6, 'BOX-03'), (17, 4, 'BOX-04'), (21, 6, 'BOX-04')])
        self.assertEqual([d['declaration'] for d in t.spec_view('BOX-06')['implemented_by']], ['things.Box.open'])
        self.assertEqual(t.why('conformance/trace/stray/src/things.ft', 35)['declaration'], 'things.Box')

    def test_a_refused_manifest_gives_its_record(self):
        lines, status = trace_check.oracle_trace(self.rec, 'conformance/packages/v09.trace.duplicate-feature/')
        self.assertEqual((json.loads(lines[0])['code'], status), ('E-NAM-001', 1))


if __name__ == '__main__':
    unittest.main()
