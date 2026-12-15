"""Cookie sessions and signed double-submit CSRF (Platform 8.2; X-1012)."""
import hashlib
import ipaddress
import re
import hmac
import secrets
import sqlite3
import threading
from urllib.parse import quote
from . import data, web

TABLE = ('CREATE TABLE IF NOT EXISTS fortis_sessions('
         'id TEXT PRIMARY KEY NOT NULL, caller TEXT NOT NULL, csrf TEXT NOT NULL, expiry INTEGER NOT NULL) STRICT')
# The same table on PostgreSQL (X-1407), compared like a model's table; fortis-runtime's sessions.rs spells it alike.
POSTGRES_TABLE = ('CREATE TABLE IF NOT EXISTS fortis_sessions(id text PRIMARY KEY, caller text NOT NULL, '
                  'csrf text NOT NULL, expiry bigint NOT NULL)')
SESSION = '__Host-fortis-session'
CSRF = '__Host-fortis-csrf'
ATTRS = '; HttpOnly; Secure; SameSite=Lax; Path=/'
CONFIGS = {}
LOCAL = threading.local()


def escape(text):
    return (text.replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')
            .replace('\0', '\ufffd').replace('\r', '&#13;').replace('"', '&quot;').replace("'", '&#39;'))


def markup(token):
    return '<input type="hidden" name="_csrf" value="' + escape(token) + '">'


def configure(database, key, lifetime_ns, login):
    if len(key.encode()) < 32 or lifetime_ns <= 0:
        raise ValueError('session key requires 32 bytes and lifetime must be positive')
    handle = secrets.token_hex(32)
    CONFIGS[handle] = (database, key.encode(), max(1, lifetime_ns // 1_000_000_000), login)
    return handle


def header(headers, name):
    values = [v for k, v in headers if k.lower() == name.lower()]
    return values[0] if len(values) == 1 else None


def cookie(headers, name):
    values = [v.strip() for k, value in headers if k.lower() == 'cookie'
              for part in value.split(';') for k, sep, v in [part.strip().partition('=')] if k == name and sep]
    return values[0] if len(values) == 1 else None


def pg_text(cell):
    return '' if cell is None else cell.decode('utf-8', 'replace')


def pg_load(session, ident, now):
    """The stored session on PostgreSQL: (caller, csrf), or None when there is none or it expired (and is deleted)."""
    rows = session.run('SELECT caller, csrf, expiry::text FROM fortis_sessions WHERE id = $1', [25], [ident], False).rows
    if not rows: return None
    try: expiry = int(pg_text(rows[0][2]))
    except ValueError: data.unavailable('invalid session expiry')
    if expiry <= now:
        session.run('DELETE FROM fortis_sessions WHERE id = $1', [25], [ident], False)
        return None
    return pg_text(rows[0][0]), pg_text(rows[0][1])


def pg_start(session, old, ident, caller, csrf, expiry, now):
    session.simple('BEGIN')
    try:
        session.run('DELETE FROM fortis_sessions WHERE expiry <= $1', [20], [str(now)], False)
        if old is not None: session.run('DELETE FROM fortis_sessions WHERE id = $1', [25], [old], False)
        session.run('INSERT INTO fortis_sessions VALUES($1, $2, $3, $4)', [25, 25, 25, 20], [ident, caller, csrf, str(expiry)], False)
        data.pg_commit(session)
    except data.DataError:
        if session.open_transaction():
            try: data.pg_rollback(session)
            except data.DataError: pass
        raise


def hex32(value):
    return isinstance(value, str) and len(value) == 64 and all(c in '0123456789abcdef' for c in value)


class Request:
    def __init__(self, config, headers, now, load=True):
        self.config, self.now = config, now
        self.database, self.key, self.lifetime, self.login = CONFIGS[config]
        self.handle = secrets.token_hex(32)
        self.id = self.caller = self.secret = None
        self.cookies = []
        ident = cookie(headers, SESSION)
        if load and hex32(ident):
            db = self.database.connect()
            try:
                if db.engine == data.POSTGRES:
                    # an expired row is deleted by pg_load, which then finds none
                    found = pg_load(db._session, self.digest(ident), now)
                    row = None if found is None else (found[0], found[1], now + 1)
                else:
                    row = db._conn.execute('SELECT caller,csrf,expiry FROM fortis_sessions WHERE id=?', (self.digest(ident),)).fetchone()
                if row is not None:
                    if row[2] <= now:
                        db._conn.execute('DELETE FROM fortis_sessions WHERE id=?', (self.digest(ident),))
                        self.cookies.append(SESSION + '=' + ATTRS + '; Max-Age=0')
                    else:
                        if not hex32(row[1]): data.unavailable('invalid session row')
                        self.id, self.caller, self.secret = ident, row[0], row[1]
                else: self.cookies.append(SESSION + '=' + ATTRS + '; Max-Age=0')
            except sqlite3.Error as e: raise data.failure(e) from e
            finally: db.close()
        self.presented = cookie(headers, CSRF)
        self.valid = self.valid_token(self.presented)
        self.token = self.presented if self.valid else self.new_token()

    @staticmethod
    def digest(ident): return hashlib.sha256(ident.encode('ascii')).hexdigest()

    def signature(self, nonce):
        message = 'fortis.csrf.v1\n' + (self.id or '') + '\n' + (self.secret or '') + '\n' + nonce
        return hmac.new(self.key, message.encode('ascii'), hashlib.sha256).hexdigest()

    def new_token(self):
        nonce = secrets.token_hex(32)
        return nonce + '.' + self.signature(nonce)

    def valid_token(self, token):
        if token is None: return False
        nonce, sep, signature = token.partition('.')
        return bool(sep and hex32(nonce) and hex32(signature) and hmac.compare_digest(signature, self.signature(nonce)))

    def check(self, method, headers, body, secure=False, *, head_only=False):
        if method not in ('POST', 'PUT', 'PATCH', 'DELETE'): return True
        sites = [v for k, v in headers if k.lower() == 'sec-fetch-site']
        if sites:
            if sites != ['same-origin']: return False
        else:
            origins = [v for k, v in headers if k.lower() == 'origin']
            if origins and (len(origins) != 1 or not same_origin(origins[0], header(headers, 'host') or '', secure)): return False
        tokens = [v for k, v in headers if k.lower() == 'x-csrf-token']
        if len(tokens) > 1: return False
        kind = (header(headers, 'content-type') or '').split(';')[0].strip().lower()
        if kind == 'application/x-www-form-urlencoded':
            if head_only and not tokens: return self.valid
            from .dispatch import query_pairs
            pairs = query_pairs(body.replace('+', ' ')) if isinstance(body, str) else None
            fields = [v for k, v in (pairs or []) if k == '_csrf']
            if len(fields) > 1: return False
            if not tokens: tokens = fields
        elif kind == 'multipart/form-data':
            # an upload form's `_csrf` part, read as a URL-encoded field is (Platform 4.2, 8.2; X-1408)
            if head_only and not tokens: return self.valid
            from .multipart import csrf_fields
            fields = csrf_fields(headers, body if isinstance(body, bytes) else body.encode('utf-8')) or []
            if len(fields) > 1: return False
            if not tokens: tokens = fields
        return self.valid and len(tokens) == 1 and hmac.compare_digest(tokens[0].encode(), self.token.encode())

    def start(self, caller):
        ident, secret = secrets.token_hex(32), secrets.token_hex(32)
        db = self.database.connect()
        try:
            if db.engine == data.POSTGRES:
                pg_start(db._session, self.digest(self.id) if self.id else None, self.digest(ident), caller, secret,
                         self.now + self.lifetime, self.now)
                return self.started(ident, secret, caller)
            conn = db._conn
            conn.execute('BEGIN IMMEDIATE')
            conn.execute('DELETE FROM fortis_sessions WHERE expiry<=?', (self.now,))
            if self.id: conn.execute('DELETE FROM fortis_sessions WHERE id=?', (self.digest(self.id),))
            conn.execute('INSERT INTO fortis_sessions VALUES(?,?,?,?)', (self.digest(ident), caller, secret, self.now + self.lifetime))
            conn.execute('COMMIT')
        except sqlite3.Error as e:
            if conn.in_transaction: conn.execute('ROLLBACK')
            raise data.failure(e) from e
        finally: db.close()
        self.started(ident, secret, caller)

    def started(self, ident, secret, caller):
        self.id, self.secret, self.caller = ident, secret, caller
        self.token = self.new_token()
        self.cookies = [c for c in self.cookies if not c.startswith(SESSION + '=')]
        self.cookies.append(SESSION + '=' + ident + ATTRS)

    def end(self):
        db = self.database.connect()
        try:
            if self.id and db.engine == data.POSTGRES:
                db._session.run('DELETE FROM fortis_sessions WHERE id = $1', [25], [self.digest(self.id)], False)
            elif self.id: db._conn.execute('DELETE FROM fortis_sessions WHERE id=?', (self.digest(self.id),))
        except sqlite3.Error as e: raise data.failure(e) from e
        finally: db.close()
        self.id = self.secret = self.caller = None
        self.token = self.new_token()
        self.cookies.append(SESSION + '=' + ATTRS + '; Max-Age=0')

    def redirect(self, target):
        if not target.startswith('/') or target.startswith('//') or '\\' in target or any(ord(c) < 32 for c in target): target = '/'
        login, fragment, suffix = web.location(self.login).partition("#")
        return login + ('&' if '?' in login else '?') + 'next=' + quote(target, safe='') + (fragment + suffix if fragment else "")


def current(handle=None):
    request = getattr(LOCAL, 'request', None)
    if handle is not None and (request is None or request.handle != handle):
        raise ValueError('session operation requires an active request with a session authenticator')
    return request



def page(status, code):
    from .dispatch import Answer
    return Answer(status, web.HTML, web.error_document(status, code), list(web.HEADERS), code)


def auth_answer(req, status):
    answer = page(status, 'http.unauthorized' if status == 401 else 'http.forbidden')
    if status == 401 and req.method in ('GET', 'HEAD'):
        answer.status, answer.body = 303, ''
        answer.extra.append(('Location', current().redirect(req.target)))
    return answer


def finish(answer):
    request = current()
    LOCAL.request = None
    if request is None: return
    if (answer.content or '').startswith('text/html'):
        request.cookies.append(CSRF + '=' + request.token + ATTRS)
    cached = any(k.lower() == 'cache-control' for k, _ in answer.extra)       # one `Cache-Control` (D-2878)
    if (request.cookies or any(k.lower() == 'set-cookie' for k, _ in answer.extra)) and not cached:
        answer.extra.append(('Cache-Control', 'no-store'))
    answer.extra.extend(('Set-Cookie', c) for c in request.cookies)



def origin_parts(value):
    """The absolute-origin subset of fortis-runtime client::parse_url, without URL repair."""
    if not value or any(not '!' <= c <= '~' for c in value): return None
    match = re.fullmatch(r'(https?)://([^/?#@]+)', value, re.IGNORECASE | re.ASCII)
    if not match: return None
    scheme, authority = match[1].lower(), match[2]
    if authority.startswith('['):
        host, close, tail = authority[1:].partition(']')
        if not close or '%' in host or (tail and not tail.startswith(':')): return None
        try: host = str(ipaddress.IPv6Address(host))
        except ValueError: return None
        port = tail[1:] if tail else None
    else:
        host, colon, port = authority.partition(':')
        if not re.fullmatch(r'[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?', host) or '..' in host: return None
        host = host.lower()
        if not colon: port = None
    if port is not None:
        if not re.fullmatch(r'[0-9]{1,5}', port) or not 1 <= int(port) <= 65535: return None
        port = int(port)
    else: port = 443 if scheme == 'https' else 80
    return scheme, host, port


def same_origin(origin, host, secure):
    expected = origin_parts(('https' if secure else 'http') + '://' + host)
    return expected is not None and origin_parts(origin) == expected
