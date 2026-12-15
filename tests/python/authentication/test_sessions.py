"""Session rotation, expiry and signed double-submit CSRF at the host boundary."""
from pathlib import Path
import tempfile
import unittest
from interpreter import data, sessions


class Sessions(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(); self.addCleanup(self.tmp.cleanup)
        self.db = data.open(str(Path(self.tmp.name) / 'sessions.db'))
        conn = self.db.connect(); conn.execute(sessions.TABLE, []); conn.close()
        self.config = sessions.configure(self.db, 'k' * 32, 2_000_000_000, '/login')
        self.addCleanup(sessions.CONFIGS.pop, self.config)

    def test_rotation_end_and_expiry(self):
        req = sessions.Request(self.config, [], 10)
        req.start('{"name":"A"}')
        first = req.id
        self.assertIn('HttpOnly; Secure; SameSite=Lax; Path=/', req.cookies[-1])
        req.start('{"name":"B"}')
        second = req.id; self.assertNotEqual(first, second)
        self.assertIsNone(sessions.Request(self.config, [('Cookie', sessions.SESSION + '=' + first)], 10).caller)
        self.assertIsNotNone(sessions.Request(self.config, [('Cookie', sessions.SESSION + '=' + second)], 11).caller)
        self.assertIsNone(sessions.Request(self.config, [('Cookie', sessions.SESSION + '=' + second)], 12).caller)
        req.end(); self.assertIn('Max-Age=0', req.cookies[-1])

    def test_prelogin_csrf_and_binding(self):
        req = sessions.Request(self.config, [], 10)
        headers = [('Cookie', sessions.CSRF + '=' + req.token), ('X-CSRF-Token', req.token)]
        got = sessions.Request(self.config, headers, 10)
        self.assertTrue(got.check('POST', headers, ''))
        self.assertFalse(got.check('POST', headers + [('Sec-Fetch-Site', 'cross-site')], ''))
        self.assertFalse(got.check('POST', headers + [('Origin', 'https://evil.test')], ''))
        self.assertFalse(got.check('POST', headers[:1], ''))
        got.start('{}')
        bound = [('Cookie', sessions.SESSION + '=' + got.id + '; ' + sessions.CSRF + '=' + req.token)]
        self.assertFalse(sessions.Request(self.config, bound, 10).valid)

    def test_escaping_and_local_redirect(self):
        self.assertEqual(sessions.markup('&<>\0\r"\''), '<input type="hidden" name="_csrf" value="&amp;&lt;&gt;\ufffd&#13;&quot;&#39;">')
        req = sessions.Request(self.config, [], 10)
        self.assertEqual(req.redirect('/orders?a=1'), '/login?next=%2Forders%3Fa%3D1')
        self.assertEqual(req.redirect('//evil'), '/login?next=%2F')

    def test_origins_use_connection_scheme_and_default_ports(self):
        for origin, host, secure, expected in [
            ('https://example.test', 'example.test:443', True, True),
            ('http://example.test:80', 'example.test', False, True),
            ('http://example.test', 'example.test', True, False),
            ('https://example.test:444', 'example.test', True, False),
            ('null', 'example.test', True, False),
            ('https://evil.test@example.test', 'example.test', True, False),
            ('https://example.test/', 'example.test', True, False),
        ]:
            self.assertEqual(sessions.same_origin(origin, host, secure), expected)

    def test_form_token_duplicates_and_fetch_metadata_precedence(self):
        first = sessions.Request(self.config, [], 0)
        headers = [('Cookie', sessions.CSRF + '=' + first.token), ('Content-Type', 'application/x-www-form-urlencoded')]
        request = sessions.Request(self.config, headers, 0)
        body = '_csrf=' + first.token
        self.assertTrue(request.check('POST', headers, '', head_only=True))
        self.assertFalse(request.check('POST', headers + [('Origin','https://evil.test')], '', head_only=True))
        self.assertTrue(request.check('POST', headers, body))
        self.assertFalse(request.check('POST', headers, body + '&' + body))
        self.assertFalse(request.check('POST', headers + [('X-CSRF-Token', first.token)] * 2, body))
        self.assertTrue(request.check('POST', headers + [('Sec-Fetch-Site', 'same-origin'), ('Origin', 'https://different.test')], body))
        self.assertFalse(request.check('POST', headers + [('Sec-Fetch-Site', 'same-origin')] * 2, body))

    def test_malformed_stored_csrf_secret_is_a_storage_failure(self):
        request = sessions.Request(self.config, [], 0)
        request.start('{}')
        conn = self.db.connect()
        try: conn._conn.execute("UPDATE fortis_sessions SET csrf='☃'")
        finally: conn.close()
        with self.assertRaises(data.DataError) as got:
            sessions.Request(self.config, [('Cookie', sessions.SESSION + '=' + request.id)], 0)
        self.assertEqual(got.exception.kind, 'Unavailable')

    def test_page_redirect_and_non_get_refusal(self):
        from interpreter.dispatch import Request
        sessions.LOCAL.request = sessions.Request(self.config, [], 0)
        self.addCleanup(setattr, sessions.LOCAL, 'request', None)
        for method in ('GET', 'HEAD'):
            answer = sessions.auth_answer(Request(method, '/orders?a=1'), 401)
            self.assertEqual(answer.status, 303)
            self.assertIn(('Location', '/login?next=%2Forders%3Fa%3D1'), answer.extra)
        self.assertEqual(sessions.auth_answer(Request('POST', '/orders'), 401).status, 401)
        self.assertEqual(sessions.auth_answer(Request('GET', '/orders'), 403).status, 403)


def check_fields(test, case, expected):
    first = sessions.Request(test.config, [], 0)
    # a multipart form's `_csrf` part is read as a URL-encoded field is (Platform 4.2, 8.2; X-1408)
    headers = [('Cookie', sessions.CSRF + '=' + first.token), ('Content-Type', case.get('contentType', 'application/x-www-form-urlencoded'))]
    if case['header']: headers.append(('X-CSRF-Token', first.token))
    request = sessions.Request(test.config, headers, 0)
    body = case['body'].replace('TOKEN', first.token)
    test.assertEqual(request.check('POST', headers, body.encode() if 'contentType' in case else body), expected)
    if not case['header']:
        test.assertTrue(request.check('POST', headers, b'' if 'contentType' in case else '', head_only=True))


from support import table_tests
table_tests(Sessions, 'security/csrf_fields.json', check_fields)
