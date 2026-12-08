"""HTML parser oracle for actual core elaboration, with no public markup accessor.

The host harness inspects the private field of a returned value. Fortis programs
still cannot construct or read that field. The same corpus feeds the Rust harness.
"""
import unittest
from html.parser import HTMLParser

from support import ROOT
from interpreter.eval import Interpreter
from checker.check import check_source
import names
import parser

LIBRARY = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))


class Page(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.tags = []
        self.attributes = []
        self.text = []

    def handle_starttag(self, tag, attrs):
        self.tags.append(tag)
        self.attributes.extend(attrs)

    def handle_data(self, data):
        self.text.append(data)


def render(name):
    path = ROOT / 'conformance' / 'programs' / ('html_b2_' + name + '.ft')
    source = path.read_text(encoding='utf-8')
    records = check_source(LIBRARY, source, str(path))
    if records:
        raise AssertionError(records)
    it = Interpreter(source, str(path))
    head, body = it.funcs['render']
    result = it.call(head, body, [], None, None)
    return result.fields['content']


class RenderedHtml(unittest.TestCase):
    def test_each_category_has_a_rendering_corpus(self):
        expected = {
            'phrasing': '<span>&lt;em&gt; &amp; "quoted" 😀</span>',
            'flow': '<main><h1>a &lt; b &amp; c &gt; d</h1><p>Flow</p></main>',
            'body': '<form method="post" action="/submit"><label>Name<input name="name" value="&quot; autofocus onfocus=&quot;alert(1)"></label><button type="submit">Save</button></form>',
            'items': '<li>&lt;img src=x&gt; &amp; 😀</li><li>second</li>',
            'rows': '<tr><td></td><td>42</td></tr>',
            'order': '<p>start:&lt;first&gt;:startadded:once</p>',
        }
        for name, markup in expected.items():
            with self.subTest(category=name):
                actual = render(name)
                self.assertEqual(actual, markup)
                page = Page()
                page.feed(actual)
                self.assertNotIn('script', page.tags)
                self.assertNotIn('img', page.tags)
                self.assertTrue(all(not key.startswith('on') for key, _ in page.attributes))

    def test_hostile_values_are_text_and_attribute_values(self):
        markup = render('injection')
        hostile = '\"\' <tag> & </script>\ufffd\r😀'
        page = Page()
        page.feed(markup)
        self.assertEqual(page.tags, ['div', 'p', 'pre', 'textarea'])
        self.assertEqual(page.attributes, [('title', hostile)])
        self.assertIn(hostile, page.text)
        self.assertEqual(page.text.count('\n\n<hostile>&'), 2)
        # html.parser does not implement HTML tree construction's first-LF removal;
        # the renderer must write two LFs for a browser to preserve the input's one.
        self.assertIn('<pre>\n\n&lt;hostile&gt;&amp;</pre>', markup)
        self.assertIn('<textarea>\n\n&lt;hostile&gt;&amp;</textarea>', markup)
        self.assertNotIn('\0', markup)
        self.assertNotIn('\r', markup)
        self.assertIn('&#13;', markup)
