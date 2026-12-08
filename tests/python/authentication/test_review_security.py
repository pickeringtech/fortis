"""v0.4 security review regressions shared with fortis-runtime (D-1268..1276)."""
import unittest
from pathlib import Path
from unittest.mock import Mock
from support import table_tests
from authentication import test_sessions
from interpreter import data, sessions, dispatch


class ReviewSecurity(unittest.TestCase):
    setUp = test_sessions.Sessions.setUp


def origins(test, case, expected):
    first = sessions.Request(test.config, [], 10)
    headers = [('Cookie', sessions.CSRF + '=' + first.token), ('X-CSRF-Token', first.token),
               ('Host', case['host'])] + [('Origin', s) for s in case['origins']]
    req = sessions.Request(test.config, headers, 10)
    test.assertEqual(req.check('POST', headers, '', case['secure']), expected)


def responses(test, case, expected):
    sessions.LOCAL.request = None
    test.addCleanup(setattr, sessions.LOCAL, 'request', None)
    kind = case['kind']
    if kind == 'redirect':
        req = sessions.Request(test.config, [], 10)
        req.login = case['login']
        test.assertEqual(req.redirect(case['target']), expected)
        return
    headers = [('Cookie', sessions.SESSION + '=' + '0' * 64)] if case.get('stale') else []
    req = sessions.Request(test.config, headers, case.get('now', 10))
    sessions.LOCAL.request = req
    if kind == 'page':
        answer = sessions.page(case['status'], case['code'])
        sessions.finish(answer)
        test.assertEqual(answer.body, expected['body'])
        test.assertIn(('Cache-Control', expected['cache']), answer.extra)
    elif kind == 'finish':
        if not case['session']: sessions.LOCAL.request = None
        if case.get('action') == 'start': req.start('{}')
        if case.get('action') == 'end': req.end()
        answer = dispatch.Answer(303 if case['content'] is None else 200, case['content'], '', [], None)
        sessions.finish(answer)
        test.assertEqual(dict(answer.extra).get('Cache-Control'), expected)
    elif kind == 'start':
        req.start('{}')
        cookies = [c for c in req.cookies if c.startswith(sessions.SESSION + '=')]
        test.assertEqual(len(cookies), expected)
        test.assertTrue(cookies[0].startswith(sessions.SESSION + '=' + req.id + ';'))
    elif kind == 'expiry':
        conn = test.db.connect()
        try: conn._conn.execute('INSERT INTO fortis_sessions VALUES(?,?,?,?)', ('unpresented', '{}', 'a'*64, case['expiry']))
        finally: conn.close()
        req.start('{}')
        conn = test.db.connect()
        try: count = conn._conn.execute("SELECT count(*) FROM fortis_sessions WHERE id='unpresented'").fetchone()[0]
        finally: conn.close()
        test.assertEqual(count, expected)
    elif kind == 'failed_load':
        host = dispatch.Host([], Mock())
        handler = Mock(session_error=True)
        handler.now_ns.return_value = 0
        answer = dispatch.dispatch(host, dispatch.Request('GET', '/'), None, 'test', handler)
        test.assertIn(expected, answer.response.body)


def migrations(test, sql, accepted):
    directory = Path(test.tmp.name) / 'migrations'; directory.mkdir()
    (directory / '0001_a.sql').write_text(sql, encoding='utf-8', newline='')
    if accepted:
        test.assertEqual(data.migrate(test.db, directory), 1)
        conn = test.db.connect()
        try:
            conn._conn.execute('INSERT INTO t VALUES(1)')
            test.assertEqual(conn._conn.execute('SELECT count(*) FROM fortis_migrations').fetchone()[0], 1)
            if 'CREATE TABLE audit' in sql: test.assertEqual(conn._conn.execute('SELECT a FROM audit').fetchone()[0], 1)
        finally: conn.close()
    else:
        with test.assertRaises(data.DataError) as error: data.migrate(test.db, directory)
        test.assertEqual(error.exception.kind, 'Unavailable')
        conn = test.db.connect()
        try: test.assertEqual(conn._conn.execute("SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' AND name != 'fortis_sessions'").fetchall(), [])
        finally: conn.close()


table_tests(ReviewSecurity, 'security/csrf_origins.json', origins)
table_tests(ReviewSecurity, 'security/session_responses.json', responses)
table_tests(ReviewSecurity, 'security/migrations.json', migrations)
