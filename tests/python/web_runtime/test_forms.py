import support
import unittest
from interpreter import web
from support import table_tests


class Forms(unittest.TestCase):
    def test_escaping(self):
        self.assertEqual(web.escape('&<>\0\r"\'😀'), '&amp;&lt;&gt;�&#13;"\'😀')
        self.assertEqual(web.escape('&<>\0\r"\'😀', True), '&amp;&lt;&gt;�&#13;&quot;&#39;😀')

    def test_runtime_escaping_matches_checked_html_elaboration(self):
        from html_binding.test_rendered_html import render
        hostile = "\"' <tag> & </script>\0\r😀"
        text = web.escape(hostile)
        attribute = web.escape(hostile, True)
        self.assertTrue(render('injection').startswith(f'<div title="{attribute}"><p>{text}</p>'))
        self.assertIn(f'<title>{text}</title>', web.document('', hostile))
        self.assertIn(f'<p>{text}</p>', web.error_document(404, hostile))

    def test_malformed_encoding(self):
        for body in ['x=%', 'x=%GG', 'x=%ff', '%ff=x']:
            with self.subTest(body=body), self.assertRaises(ValueError):
                web.decode([], body)

    def test_input(self):
        fields = [dict(name='x', kind='string', lo='1', hi='80')]
        got = web.decode(fields, 'x=')
        self.assertEqual(web.input_markup(got['state'], 'x', 'Name <&'),
            '<label for="x">Name &lt;&amp;</label><input id="x" name="x" type="text" value="" required aria-invalid="true" aria-describedby="x-error"><span id="x-error">Enter 1 to 80 characters</span>')

    def test_redirect_location(self):
        self.assertEqual(web.location("/café/東京?x=%2f"), "/caf%C3%A9/%E6%9D%B1%E4%BA%AC?x=%2f")

    def test_urls(self):
        for url in ['/a?x=1#b', 'https://example.test', 'HTTP://example.test', 'mailto:a@b', './a', '?a', '#a', '//example.test']:
            self.assertTrue(web.safe_url(url), url)
        for url in ['javascript:alert(1)', 'JaVaScRiPt:alert(1)', ' data:x', 'java\nscript:x', 'vbscript:x', 'ftp://a', '/\\a', '\0/a', '/bad%']:
            self.assertFalse(web.safe_url(url), url)
        for url in ['/', '/a?b#c', '/%2fexample.test']:
            self.assertTrue(web.local_path(url), url)
        for url in ['//evil', '/\\evil', 'https://a', ' /x', '/x\r\nLocation:x']:
            self.assertFalse(web.local_path(url), url)


def parts(rows):
    """A table's parts (X-1408): a text field, or a file with its name, declared type and content."""
    from interpreter.multipart import Part
    return [Part(r['name'], None, None, r['text'].encode(), r['text']) if 'text' in r else
            Part(r['name'], r['fileName'], r.get('contentType'), r['content'].encode()) for r in rows]


def check(self, inp, expected):
    if 'parts' in inp:
        got = web.decode_parts(inp['fields'], parts(inp['parts']), inp.get('fileLimit'))
        got['values'] = [dict(name=v['name'], mediaType=v['mediaType'], content=v['bytes'].decode()) if isinstance(v, dict) else v for v in got['values']]
    else:
        got = web.decode(inp['fields'], inp['body'])
    if 'markup' in expected:
        got['markup'] = web.input_markup(got['state'], 'x', 'Field')
    self.assertEqual({k: got[k] for k in expected}, expected)
    for f in inp['fields']:
        if f['kind'] == 'secret':
            self.assertNotIn('unrepeatable', got['state'])


table_tests(Forms, 'forms/decode.json', check)


class Responses(unittest.TestCase):
    def test_documents_and_errors_escape_only_the_public_code(self):
        self.assertEqual(web.document('<p>body</p>', '<&\0\r'), '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>&lt;&amp;�&#13;</title></head><body><p>body</p></body></html>')
        self.assertIn('<h1>404</h1><p>bad.&lt;&amp;</p>', web.error_document(404, 'bad.<&'))

    def test_media_types(self):
        for value in ['application/x-www-form-urlencoded', 'Application/X-Www-Form-Urlencoded; charset=UTF-8', 'application/x-www-form-urlencoded; charset="UTF-8"']:
            self.assertTrue(web.media_type([('Content-Type', value)]))
        for headers in [[], [('Content-Type', 'application/json')], [('Content-Type', 'application/x-www-form-urlencoded; charset=latin1')], [('Content-Type', 'application/x-www-form-urlencoded')]*2]:
            self.assertFalse(web.media_type(headers))


def check_path(self, inp, expected):
    self.assertEqual(web.local_path(inp['text']), expected['local'])
    self.assertEqual(web.safe_url(inp['text']), expected['safe'])


table_tests(Forms, 'http/local_paths.json', check_path)


def check_media_type(self, value, expected):
    self.assertEqual(web.media_type([('Content-Type', value)]), expected)


table_tests(Responses, 'forms/media_types.json', check_media_type)


def check_download(self, inp, expected):
    self.assertEqual([f'{k}: {v}' for k, v in web.download_headers(inp['mediaType'], inp['name'])], expected)


class Downloads(unittest.TestCase):
    pass


table_tests(Downloads, 'http/downloads.json', check_download)       # Platform 4.2, Downloads (X-1408)
