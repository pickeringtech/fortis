"""The intrinsics of fortis.data (X-969, X-976), independent of backend value representations, on SQLite and on
PostgreSQL (X-1407; the wire client is postgres.py). The engine is a run-time property of a `Database`, fixed by the
call that made it (`open` or `open_postgres`); a `Db` and a `Tx` run each statement on their database's engine, and
a statement pair (`choose`) runs the text for theirs.

Callers pass an authorised host path and canonical text parameters. The model codec validates returned rows.
The SQL metadata contract is in docs/delivery/v0.3.1-R-runtime.md. There is no user-facing raw SQL API.
"""
from __future__ import annotations

from contextlib import closing
import json
import hashlib
import time
import math
import os
from pathlib import Path
import re
import sqlite3
import stat
import threading
from urllib.parse import quote

from .codec import float_text, json_string

BUSY_SECONDS = 5.0
# Rust str::trim uses Unicode White_Space, unlike Python's str.strip which also
# removes the four C0 separators U+001C..U+001F. Metadata-prefixed SQL must agree.
UNICODE_WHITESPACE = ' \t\n\r\v\f\u0085\u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000'


def trace_labels(text):
    """Only the operation and generated identifier, never SQL or bound values."""
    if text.startswith('/*fortis.data '):
        text = text.partition('*/')[2]
    # Quoted string literals are deliberately replaced before finding an identifier.
    text = re.sub(r"'(?:''|[^'])*(?:'|$)", "?", text)
    tokens = re.findall(r'"(?:""|[^"])*"|[A-Za-z_][A-Za-z_0-9]*|[^\s]', text)
    if not tokens: return ('OTHER', '')
    operation = tokens[0].upper()
    if operation not in ('SELECT','INSERT','UPDATE','DELETE','CREATE'): return ('OTHER','')
    words = [t.upper() for t in tokens]
    keyword = {'SELECT':'FROM','INSERT':'INTO','UPDATE':'UPDATE','DELETE':'FROM','CREATE':'TABLE'}[operation]
    if keyword not in words: return (operation,'')
    at = words.index(keyword)+1
    if words[at:at+3] == ['IF','NOT','EXISTS']: at += 3
    table = tokens[at] if at < len(tokens) else ''
    if table.startswith('"'): table=table[1:-1].replace('""','"')
    if re.fullmatch(r'[A-Za-z_][A-Za-z_0-9]*',table) is None: table=''
    return operation,table


SQLITE, POSTGRES = 'sqlite', 'postgresql'      # OpenTelemetry's `db.system.name` of each engine (Platform 6.6)


class Operation:
    def __init__(self, operation, collection='', engine=SQLITE):
        from interpreter import tracing
        self.operation,self.collection,self.engine=operation,collection,engine
        self.begun=time.monotonic_ns()
        attrs = {'db.system.name':engine, 'db.operation.name':operation}
        if collection: attrs['db.collection.name'] = collection
        self.span=tracing.start(f'{operation} {collection}' if collection else operation,3,attrs)

    def __enter__(self): return self

    def __exit__(self, *_):
        from interpreter import tracing, metrics
        metrics.REGISTRY.record_db_system(self.engine,self.operation,self.collection,time.monotonic_ns()-self.begun)
        tracing.finish(self.span)


def instrument(operation):
    """Keep instrumentation outside data checks, so refused operations count too."""
    from functools import wraps
    def wrap(function):
        @wraps(function)
        def run(*args, **kwargs):
            labels = trace_labels(args[1]) if operation == 'SQL' else (operation,'')
            with Operation(*labels, engine=getattr(args[0], 'engine', SQLITE)): return function(*args,**kwargs)
        return run
    return wrap


class DataError(Exception):
    def __init__(self, kind, detail, column=""):
        self.kind, self.detail, self.column = kind, detail, column
        super().__init__(f'{kind}: {detail}')


# Fixed payloads, independent of SQLite version and wrapper display text (X-988).
SQLITE_MESSAGES = (
    'database unavailable',
    'SQL logic error',
    'internal logic error',
    'access permission denied',
    'query aborted',
    'database is locked',
    'database table is locked',
    'out of memory',
    'attempt to write a readonly database',
    'interrupted',
    'disk I/O error',
    'database disk image is malformed',
    'unknown operation',
    'database or disk is full',
    'unable to open database file',
    'locking protocol',
    'database is empty',
    'database schema has changed',
    'string or blob too big',
    'constraint failed',
    'datatype mismatch',
    'bad parameter or other API misuse',
    'large file support is disabled',
    'authorization denied',
    'auxiliary database format error',
    'column index out of range',
    'file is not a database',
    'notification message',
    'warning message',
)
CONSTRAINT_MESSAGES = {
    1555: 'PRIMARY KEY constraint failed',
    2067: 'UNIQUE constraint failed',
    787: 'FOREIGN KEY constraint failed',
    2579: 'rowid constraint failed',
    275: 'CHECK constraint failed',
    1299: 'NOT NULL constraint failed',
    3091: 'datatype constraint failed',
}


def request_deadline(conn=None):
    from interpreter import request_limits as rl
    left = rl.remaining_ns()
    if left is not None and left <= 0: raise DataError('Busy', 'request deadline passed')
    if conn is not None:
        try:
            conn.set_progress_handler(lambda: rl.remaining_ns() == 0, 100)
            conn.execute('PRAGMA busy_timeout=' + str(min(5000, max(1, (left + 999999) // 1000000)) if left is not None else 5000))
        except (sqlite3.Error, MemoryError) as e: raise failure(e) from e


def cleanup_deadline(conn):
    conn.set_progress_handler(None, 0)
    conn.execute('PRAGMA busy_timeout=5000')


def failure(error):
    from interpreter import request_limits as rl
    if rl.remaining_ns() == 0: return DataError("Busy", "request deadline passed")
    code = getattr(error, 'sqlite_errorcode', 0)
    primary = code & 255
    kind = 'Unavailable'
    if primary in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED): kind = 'Busy'
    elif code in (1555, 2067, 787, 2579): kind = 'Conflict'  # primary key, unique, foreign key, rowid
    elif code in (275, 1299, 3091, 20): kind = 'BadRow'  # CHECK, NOT NULL, STRICT datatype, mismatch
    detail = CONSTRAINT_MESSAGES.get(code, SQLITE_MESSAGES[primary] if primary < len(SQLITE_MESSAGES) else 'database unavailable')
    if isinstance(error, MemoryError): detail = 'out of memory'
    return DataError(kind, detail)


def bad(column, detail):
    raise DataError('BadRow', detail, column)


def unavailable(detail):
    raise DataError('Unavailable', detail)


HINTS = ('Int','Float','Bool','String','Int?','Float?','Bool?','String?')
# A block's header adds `dialect`, `fields` (each result label's field), `hints` (a raw block's field hints),
# `scalar` (rows of one column) and `raw` (LR 16.3; X-1406); a model's statement has `params` and `columns` only.
HEADER_KEYS = {'params', 'columns', 'dialect', 'fields', 'hints', 'scalar', 'raw'}


def statement(text, meta_out=None):
    params, columns = [], []
    if text.startswith('/*fortis.data '):
        end = text.find('*/')
        if end < 0: unavailable('unterminated data metadata')
        try:
            meta = json.loads(text[14:end])
            if not isinstance(meta, dict) or set(meta) - HEADER_KEYS: unavailable('invalid data metadata')
            params, columns = meta.get('params', []), meta.get('columns', [])
            for types in (params, columns):
                if not isinstance(types, list) or any(t not in HINTS for t in types):
                    unavailable('invalid data type hint')
            if not isinstance(meta.get('dialect', ''), str) or any(not isinstance(meta.get(k, False), bool) for k in ('scalar', 'raw')):
                unavailable('invalid data metadata')
            for k in ('fields', 'hints'):
                m = meta.get(k, {})
                if not isinstance(m, dict) or any(not isinstance(v, str) for v in m.values()):
                    unavailable('invalid data metadata')
            if any(h not in HINTS for h in meta.get('hints', {}).values()):
                unavailable('invalid data type hint')
        except (ValueError, TypeError) as e:
            unavailable('invalid data metadata')
        if meta_out is not None: meta_out.update(meta)
        text = text[end+2:].strip(UNICODE_WHITESPACE)
    return text, params, columns


def block_row(names, row, columns, meta):
    """One row of a block's statement as canonical JSON: its one value for a scalar row, else an object keyed by
    the field each label names (`fields`, without regard to ASCII case for a raw block's labels)."""
    if meta.get('scalar'):
        if len(names) != 1: unavailable('a scalar row has one column')
        return cell(row[0], columns[0] if columns else '', names[0])
    fields, hints = meta.get('fields', {}), meta.get('hints')
    folded = {k.lower(): v for k, v in fields.items()}
    parts, seen = [], set()
    for i, (n, v) in enumerate(zip(names, row)):
        field = fields.get(n, folded.get(n.lower()))
        if field is None: bad(n, 'the column matches no field')
        if field in seen: unavailable('duplicate result column')
        seen.add(field)
        hint = hints.get(field, '') if hints is not None else (columns[i] if columns else '')
        parts.append(json_string(field) + ':' + cell(v, hint, n))
    return '{' + ','.join(parts) + '}'


def bind(text, hint, name):
    def invalid(): bad(name, 'invalid ' + (hint or 'scalar') + ' value')
    try:
        value = json.loads(text, parse_constant=lambda _: invalid())
    except (ValueError, TypeError, RecursionError):
        invalid()
    if value is None:
        if hint and not hint.endswith('?'): invalid()
        return None
    kind = hint.rstrip('?')
    if kind == 'Float':
        if isinstance(value, str) and value in ('NaN','Infinity','-Infinity'):
            value = float(value)
        if type(value) not in (int, float): invalid()
        try: value = float(value)
        except OverflowError: invalid()
    elif kind == 'Bool' and type(value) is not bool: invalid()
    elif kind == 'Int' and type(value) is not int: invalid()
    elif kind == 'String' and type(value) is not str: invalid()
    if type(value) is int and not -(1<<63) <= value < (1<<63): bad(name, 'integer outside SQLite Int64 range')
    if type(value) is float and math.isnan(value): bad(name, 'NaN is not a SQLite value')
    if type(value) is str:
        try: value.encode('utf-8')
        except UnicodeError: invalid()
    if type(value) not in (int,float,bool,str): invalid()
    return value


def cell(value, hint, name):
    def invalid(): bad(name, 'invalid SQLite storage value for ' + hint)
    kind = hint.rstrip('?')
    if value is None:
        if hint and not hint.endswith('?'): invalid()
        return 'null'
    if kind == 'Bool':
        if type(value) is not int or value not in (0,1): invalid()
        return 'true' if value else 'false'
    if kind == 'Int' and type(value) is not int: invalid()
    if kind == 'String' and type(value) is not str: invalid()
    if kind == 'Float':
        if type(value) not in (int,float): invalid()
        value = float(value)
    if type(value) is int: return str(value)
    if type(value) is float:
        if math.isnan(value): invalid()
        return float_text(value)
    if type(value) is str: return json_string(value)
    invalid()


# Tokenise only schema text returned by SQLite, retaining string literals and normalising identifier quoting.
TOKEN = re.compile(r"'(?:''|[^'])*'|\"(?:\"\"|[^\"])*\"|`(?:``|[^`])*`|\[[^]]*\]|[A-Za-z_][A-Za-z_0-9]*|\d+(?:\.\d+)?|[^\s]", re.S)


def definitions(sql):
    tokens = TOKEN.findall(sql)
    tokens = [t if t.startswith("'") else (t[1:-1].replace(t[0]*2,t[0]).lower() if t[0] in '\"`[' else t.lower()) for t in tokens]
    start = tokens.index('(')
    out, part, depth = [], [], 0
    for t in tokens[start+1:]:
        if t == ')' and depth == 0:
            if part: out.append(part)
            break
        if t == ',' and depth == 0:
            out.append(part); part=[]
            continue
        if t == '(': depth += 1
        if t == ')': depth -= 1
        part.append(t)
    return out


def schema(conn, table):
    sql = conn.execute("SELECT sql FROM sqlite_schema WHERE name=? AND type='table'", (table,)).fetchone()
    if not sql: unavailable(table + ': expected a table')
    columns = conn.execute('SELECT * FROM pragma_table_xinfo(?)', (table,)).fetchall()
    strict = conn.execute('SELECT strict FROM pragma_table_list WHERE name=? AND schema=\'main\'', (table,)).fetchone()
    return columns, definitions(sql[0]), strict and strict[0] == 1


def create_table(conn, sql, params):
    if params: unavailable('createTable takes no parameters')
    with closing(sqlite3.connect(':memory:', isolation_level=None)) as expected:
        harden(expected)
        expected.execute(sql)
        tables = expected.execute("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'").fetchall()
        if len(tables) != 1: unavailable('createTable requires one table')
        table = tables[0][0]
        want, defs, strict = schema(expected, table)
    if not strict: bad('', 'expected STRICT table')
    # Always IF NOT EXISTS, including a direct intrinsic caller. Never replace or alter an existing table.
    safe = re.sub(r'^\s*CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?', 'CREATE TABLE IF NOT EXISTS ', sql, count=1, flags=re.I)
    conn.execute(safe)
    actual, actual_defs, strict = schema(conn, table)
    for i in range(max(len(want),len(actual))):
        name = (want[i] if i < len(want) else actual[i])[1]
        if i >= len(want) or i >= len(actual) or want[i] != actual[i]: bad(name, 'schema mismatch')
        if i >= len(defs) or i >= len(actual_defs) or defs[i] != actual_defs[i]: bad(name, 'constraint mismatch')
    if defs != actual_defs or not strict: bad('', 'schema mismatch (constraints or STRICT)')
    return 0


def sqlite_text(raw):
    try: return raw.decode('utf-8')
    except UnicodeDecodeError: return raw


def harden(conn):
    conn.execute('PRAGMA trusted_schema=OFF')
    conn.execute('PRAGMA cell_size_check=ON')
    conn.setlimit(sqlite3.SQLITE_LIMIT_LENGTH, 1_000_000_000)
    conn.setlimit(sqlite3.SQLITE_LIMIT_TRIGGER_DEPTH, 1000)
    conn.setconfig(sqlite3.SQLITE_DBCONFIG_DEFENSIVE, True)


def regular_path(path):
    # path was canonicalised by FileSystem. Do not accept a new symlink in any component.
    try:
        return stat.S_ISREG(Path(path).lstat().st_mode) and str(Path(path).resolve(strict=True)) == path
    except (OSError, RuntimeError):
        return False


def windows_host():
    """Whether files are made through Windows's calls (winfs) rather than POSIX directory handles."""
    return os.name == "nt"


def create_file(path):
    """Create only in the authorised directory, without following raced-in symlinks.

    SQLite will use mode=rw even on the first open: its rwc would permit creating
    an outside file before database_list could detect the race.
    Windows has no dir_fd or O_NOFOLLOW: there winfs walks from the volume's root
    holding each directory and refusing reparse points, then creates the file as
    itself (D-1791, X-1233). Its refusal is an OSError, as here.
    """
    if windows_host():
        from . import winfs
        try:
            winfs.create_new(path)
        except winfs.Refused as refused:
            raise OSError(refused.code) from None
        return
    parts = Path(path).parts
    directory = os.open(parts[0], os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in parts[1:-1]:
            child = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
            os.close(directory)
            directory = child
        try:
            fd = os.open(parts[-1], os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                         0o666, dir_fd=directory)
        except FileExistsError:
            pass  # The regular-file check below still refuses a planted symlink.
        else:
            os.close(fd)
    finally:
        os.close(directory)


def identity(path):
    """(st_dev, st_ino) of the regular file at the path, reached through no link as FileSystem's opens reach one. On
    POSIX the file itself is never opened: closing a descriptor of it would drop every lock this process's SQLite
    connections hold on it, so it is read with stat relative to the walk's held directory. Windows's locks belong to
    their handle, so there the file is opened as the walk opens one (D-2106)."""
    from interpreter import intrinsics
    if intrinsics._fs_windows():
        fd = intrinsics._fs_open_read(path)
        try:
            st = os.fstat(fd)
        finally:
            os.close(fd)
        return st.st_dev, st.st_ino
    names = intrinsics._fs_names(path)
    if not names:
        raise intrinsics._Refused('fs.not_a_file')
    parent = intrinsics._fs_walk(names[:-1])
    try:
        st = os.stat(names[-1], dir_fd=parent, follow_symlinks=False)
    finally:
        os.close(parent)
    if not stat.S_ISREG(st.st_mode):
        raise intrinsics._Refused('fs.not_a_file')
    return st.st_dev, st.st_ino


def hold(path, create):
    """The identity of the database file, reached through no link, a regular file only; when `create` and nothing is
    there, the file is first made there, exclusively (D-2106)."""
    from interpreter import intrinsics
    try:
        if create:
            create_file(path)
        return identity(path)
    except (OSError, intrinsics._Refused):
        unavailable('unable to open database file')


def same_file(held, path):
    """Whether the path still reaches the held file through no link, after another open of it (SQLite's): a link
    left in its way is seen here, one put in and taken out again within that open is not (D-2107)."""
    from interpreter import intrinsics
    try:
        return identity(path) == held
    except (OSError, intrinsics._Refused):
        return False


def connect_sqlite(path, create=False):
    request_deadline()
    # SQLite opens by path, and with mode=rw never makes the file: only Sqlite.open does, through the walk, so a link
    # swapped into the path during SQLite's open cannot make one outside the root. The file's identity is taken first,
    # and after the open the path must still reach that file, through no link, before anything is read or written
    # (D-2106).
    held = hold(path, create)
    # An owned task result can return to the awaiting task on another evaluator thread. Source ownership and
    # the executor baton keep access serial; sqlite3's host-thread check must not reject that hand-off.
    conn = sqlite3.connect(f'file:{quote(path)}?mode=rw', uri=True, timeout=BUSY_SECONDS,
                           isolation_level=None, check_same_thread=False)
    conn.text_factory = sqlite_text
    try:
        main = next((row[2] for row in conn.execute('PRAGMA database_list') if row[1] == 'main'), None)
        if main != path or not same_file(held, path): unavailable('unable to open database file')
        request_deadline(conn)
        harden(conn)
        conn.execute('PRAGMA foreign_keys=ON')
        mode = conn.execute('PRAGMA journal_mode=WAL').fetchone()[0]
        if mode.lower() != 'wal': unavailable('database does not support WAL mode')
        return conn
    except BaseException:
        conn.close()
        raise


NAME_LONG = "name longer than PostgreSQL's 63 bytes"


def choose(engine, sqlite_text, postgres_text):
    """The text of a statement pair for an engine. An empty PostgreSQL text is a model whose storage name PostgreSQL
    would truncate (P-D5); an empty SQLite text beside a PostgreSQL one is a statement for PostgreSQL alone. Both fail
    before anything is sent (X-1407)."""
    if engine == POSTGRES:
        if not postgres_text: unavailable(NAME_LONG)
        return postgres_text
    if not sqlite_text and postgres_text: unavailable('statement for PostgreSQL on a SQLite database')
    return sqlite_text


def deadline_passed():
    from interpreter import request_limits as rl
    return rl.remaining_ns() == 0


class Database:
    def display(self): return "Database()"

    def __init__(self, path=None, pool=None):
        self.path, self.pool = path, pool
        self.engine = SQLITE if pool is None else POSTGRES
        self._lock = threading.Lock()

    def __del__(self):
        # destroying the Database closes its idle connections (1.4.6)
        pool = getattr(self, 'pool', None)
        if pool is not None: pool.close_idle()

    def connect(self): return self._connect(False)

    @instrument("CONNECT")
    def _connect(self, create):
        if self.engine == POSTGRES:
            from . import postgres
            if deadline_passed(): raise DataError('Busy', 'request deadline passed')
            return Db(None, POSTGRES, postgres.Session(self.pool))
        try:
            with self._lock: return Db(connect_sqlite(self.path, create))
        except (sqlite3.Error, MemoryError, OSError, ValueError) as e: raise failure(e) from e

    @instrument("MIGRATE")
    def migrate(self, directory):
        return migrate(self, directory)

    @instrument("REACHABLE")
    def reachable(self):
        if self.engine == POSTGRES:
            # every wait of the check ends within five seconds (Platform 2.3)
            from interpreter import request_limits as rl
            five = time.monotonic_ns() + int(BUSY_SECONDS * 1e9)
            current = getattr(rl.LOCAL, 'deadline', None)
            with rl.activate(five if current is None else min(current, five)):
                try:
                    db = self.connect()
                    try: db.query('SELECT 1 AS ready', [])
                    finally: db.close()
                    return True
                except DataError: return False
        try:
            db = self.connect()
            db.query('SELECT 1 AS ready', [])
            db._conn.close()
            return True
        except DataError: return False


def open(path):
    if sqlite3.sqlite_version_info < (3, 37, 0): unavailable('fortis.data requires host SQLite 3.37 or later')
    if not path or path == ':memory:' or '\x00' in path: unavailable('expected a file path for a WAL database')
    database = Database(str(Path(path).absolute()))
    db = database._connect(True)
    db._conn.close()
    return database


def open_postgres(url, pool_size, certificates, hosts, loopback):
    """`Postgres.open(network, url:, poolSize:, certificates:)` (X-1407): `url` is the secret URL, `hosts` the list the
    `Network` was narrowed to and `loopback` whether it is a test's. The host is checked before anything is looked up;
    then one connection proves the server and the credentials (P-D2), and stays in the pool."""
    from . import postgres
    with Operation('CONNECT', engine=POSTGRES):
        if deadline_passed(): raise DataError('Busy', 'request deadline passed')
        config = postgres.Config(url, pool_size, certificates, hosts, loopback)
        return Database(pool=postgres.Pool.start(config))


# Transaction control is an intrinsic: these first words are never run as a statement (on PostgreSQL also START,
# ABORT and PREPARE, as fortis-runtime's postgres_data.rs refuses them).
CONTROL = ('BEGIN', 'COMMIT', 'END', 'ROLLBACK', 'SAVEPOINT', 'RELEASE', 'ATTACH', 'DETACH')
WHITESPACE_SPLIT = re.compile('[' + re.escape(UNICODE_WHITESPACE) + ']+')


def words(sql, n):
    """The first `n` words, split at Unicode White_Space as Rust's split_whitespace splits."""
    return [w for w in WHITESPACE_SPLIT.split(sql) if w][:n]


class Db:
    def display(self): return "Db()"

    def __init__(self, conn, engine=SQLITE, session=None):
        self._conn, self.engine, self._session = conn, engine, session
        self._live, self._broken = False, False
        self._close_requested = False

    def choose(self, sqlite_text, postgres_text): return choose(self.engine, sqlite_text, postgres_text)

    def close(self):
        self._close_requested = True
        if not self._live:
            if self._session is not None: self._session.close()
            else: self._conn.close()

    def in_transaction(self):
        return self._session.in_transaction() if self._session is not None else self._conn.in_transaction

    def _check(self, tx=False):
        if self._session is not None:
            if deadline_passed(): raise DataError('Busy', 'request deadline passed')
        else:
            request_deadline(self._conn)
        if self._broken: unavailable('connection unusable after failed rollback')
        if self._live and not tx: raise DataError('Busy', 'Db has a live Tx')

    def _run(self, sql, params, query, tx=False):
        self._check(tx)
        if self._session is not None:
            return (pg_query if query else pg_execute)(self._session, sql, params, tx)
        meta = {}
        sql, types, columns = statement(sql, meta)
        if meta.get('dialect', 'sqlite') != 'sqlite': unavailable('statement for PostgreSQL on a SQLite database')
        if types and len(types) != len(params): unavailable('parameter type hint count differs')
        values = [bind(p, types[i] if types else '', '') for i,p in enumerate(params)]
        block = 'fields' in meta or meta.get('scalar', False)
        raw = meta.get('raw', False)
        try:
            if not raw and re.match(r'^\s*CREATE\s+TABLE\b',sql,re.I):
                if query: unavailable('createTable is an execute operation')
                return create_table(self._conn,sql,values)
            if re.match(r'^\s*(BEGIN|COMMIT|END|ROLLBACK|SAVEPOINT|RELEASE|ATTACH|DETACH)\b',sql,re.I):
                unavailable('transaction control is an intrinsic, not a statement')
            # a raw block runs under the migration authorizer: no transaction control, ATTACH, pragma or kit table (16.3)
            if raw: self._conn.set_authorizer(migration_authorizer)
            try:
                cursor = self._conn.execute(sql,values)
                if not query:
                    if cursor.description: unavailable('execute statement returns rows')
                    return max(0,cursor.rowcount)
                names = [d[0] for d in cursor.description or []]
                if not names: unavailable('query statement returns no columns')
                if not block and len(names) != len(set(names)): unavailable('duplicate result column')
                if columns and len(columns) != len(names): unavailable('column type hint count differs')
                out = []
                for row in cursor:
                    if block:
                        out.append(block_row(names, row, columns, meta))
                    else:
                        out.append('{' + ','.join(json_string(n)+':'+cell(v,columns[i] if columns else '',n) for i,(n,v) in enumerate(zip(names,row))) + '}')
                return out
            finally:
                if raw: self._conn.set_authorizer(None)
        except (sqlite3.Error, MemoryError, UnicodeError, ValueError, OverflowError) as e: raise failure(e) from e

    @instrument("SQL")
    def query(self, statement, params): return self._run(statement,params,True)
    @instrument("SQL")
    def execute(self, statement, params): return self._run(statement,params,False)

    def create_sessions(self):
        """`Sessions.createTable(db)`: the session table for this connection's engine."""
        from . import sessions
        self.execute(self.choose(sessions.TABLE, sessions.POSTGRES_TABLE), [])

    @instrument("BEGIN")
    def begin(self):
        self._check()
        if self._session is not None:
            pg_begin(self._session)
        else:
            try: self._conn.execute('BEGIN IMMEDIATE')
            except (sqlite3.Error, MemoryError) as e: raise failure(e) from e
        self._live = True
        return Tx(self)


class Tx:
    def display(self): return "Tx()"

    def __init__(self, db):
        self._db, self._done, self._aborted = db, False, False
        self.engine = db.engine
        self.cleanup_errors = []

    def choose(self, sqlite_text, postgres_text): return choose(self.engine, sqlite_text, postgres_text)

    def _aborted_message(self):
        return 'transaction aborted by PostgreSQL' if self.engine == POSTGRES else 'transaction aborted by SQLite'

    def _check(self):
        if self.engine == POSTGRES:
            if deadline_passed(): raise DataError('Busy', 'request deadline passed')
        else:
            request_deadline(self._db._conn)
        if self._done: unavailable('Tx has been consumed')
        if not self._db.in_transaction(): self._aborted = True
        if self._aborted: unavailable(self._aborted_message())

    def _run(self, statement, params, query):
        self._check()
        try:
            return self._db._run(statement,params,query,True)
        except BaseException:
            # Retain the primary failure, including one raised while stepping RETURNING rows.
            if not self._db.in_transaction(): self._aborted = True
            raise

    @instrument("SQL")
    def query(self, statement, params): return self._run(statement,params,True)
    @instrument("SQL")
    def execute(self, statement, params): return self._run(statement,params,False)

    def _finish(self):
        self._done, self._db._live = True, False
        if self._db._close_requested: self._db.close()

    @instrument("COMMIT")
    def commit(self):
        if self._done: unavailable('Tx has been consumed')
        try:
            self._check()
            if self.engine == POSTGRES: pg_commit(self._db._session)
            else: self._db._conn.execute('COMMIT')
        except (sqlite3.Error, MemoryError, DataError) as e:
            primary = e if isinstance(e, DataError) else failure(e)
            self.abandon()
            raise primary from e
        self._finish()

    @instrument("ROLLBACK")
    def rollback(self):
        if self._done: unavailable('Tx has been consumed')
        if self.engine == POSTGRES:
            session = self._db._session
            try:
                if not session.open_transaction(): self._aborted = True
                if session.open_transaction(): pg_rollback(session)
            except DataError:
                self._db._broken = True
                raise
            finally:
                self._finish()
            return
        if not self._db._conn.in_transaction: self._aborted = True
        try:
            cleanup_deadline(self._db._conn)
            if not self._aborted: self._db._conn.execute('ROLLBACK')
        except (sqlite3.Error, MemoryError) as e:
            self._db._broken = True
            raise failure(e) from e
        finally:
            self._finish()

    def abandon(self):
        if not self._done:
            try: self.rollback()
            except DataError as e: self.cleanup_errors.append(e)

    def __del__(self): self.abandon()


# ---- PostgreSQL's statements (fortis-runtime's data/postgres_data.rs) ------------------------------------------------

def pg_values(params, hints):
    from . import postgres
    if hints and len(params) != len(hints): unavailable('parameter type hint count differs')
    texts = [postgres.param_text(p, hints[i] if i < len(hints) else '') for i, p in enumerate(params)]
    return [postgres.hint_oid(h) for h in hints], texts


def pg_statement(text):
    """The statement and its hints, refused as fortis-runtime refuses one: transaction control is an intrinsic, and a
    block's statement runs on its own engine alone (LR 16.3): a `sqlite` block's is refused on PostgreSQL, as a
    PostgreSQL one is on SQLite; a model's names no dialect."""
    meta = {}
    sql, types, columns = statement(text, meta)
    if meta.get('dialect', 'postgres') != 'postgres': unavailable('statement for SQLite on a PostgreSQL database')
    first = (words(sql, 1) or [''])[0].upper()
    if first in CONTROL or first in ('START', 'ABORT', 'PREPARE'):
        unavailable('transaction control is an intrinsic, not a statement')
    return sql, types, columns


def is_create(sql):
    return [w.upper() for w in words(sql, 2)] == ['CREATE', 'TABLE']


def pg_execute(session, text, params, tx):
    sql, types, _ = pg_statement(text)
    oids, values = pg_values(params, types)
    if is_create(sql):
        if values: unavailable('createTable takes no parameters')
        return pg_create_table(session, sql, tx)
    answer = session.run(sql, oids, values, tx)
    if answer.columns: unavailable('execute statement returns rows')
    return answer.affected


def pg_query(session, text, params, tx):
    from . import postgres
    sql, types, hints = pg_statement(text)
    oids, values = pg_values(params, types)
    answer = session.run(sql, oids, values, tx)
    columns = answer.columns
    if not columns: unavailable('query statement returns no columns')
    if len({n for n, _ in columns}) != len(columns): unavailable('duplicate result column')
    if hints and len(hints) != len(columns): unavailable('column type hint count differs')
    out = []
    for row in answer.rows:
        out.append('{' + ','.join(json_string(name) + ':' + postgres.cell_text(row[i], oid, hints[i] if i < len(hints) else '', name)
                                  for i, (name, oid) in enumerate(columns)) + '}')
    return out


def pg_begin(session):
    """Every PostgreSQL transaction is serialisable, so read-check-write inside a `Tx` cannot lose an update, as it
    cannot under SQLite's one writer; a conflicting transaction fails `Busy` (the owner's decision of 9 December,
    P-Q2)."""
    from . import postgres
    session.simple('BEGIN ISOLATION LEVEL SERIALIZABLE')
    if not session.in_transaction(): unavailable(postgres.UNAVAILABLE)


def pg_commit(session):
    """PostgreSQL answers COMMIT of a transaction it had already failed with the tag ROLLBACK."""
    from . import postgres
    if session.simple('COMMIT').tag != 'COMMIT': unavailable(postgres.ABORTED)


def pg_rollback(session):
    """Cleanup's rollback has five seconds, as SQLite's busy timeout gives it; after that the connection closes, and
    the server rolls the transaction back itself."""
    session.simple_within('ROLLBACK', BUSY_SECONDS)


def pg_table_name(sql):
    """The table a `CREATE TABLE` statement names, as PostgreSQL would read it: a quoted name unquoted, a bare one in
    lower case; and where the name ends."""
    upper = sql.upper()
    at = upper.find('TABLE')
    if at < 0: unavailable('invalid CREATE')
    at += 5
    rest = upper[at:].lstrip()
    at = len(sql) - len(rest)
    if rest.startswith('IF NOT EXISTS'):
        at += len('IF NOT EXISTS')
        at += len(sql[at:]) - len(sql[at:].lstrip())
    s = sql[at:]
    if s.startswith('"'):
        name, i = '', 1
        while i < len(s):
            if s[i] == '"':
                if s[i + 1:i + 2] == '"':
                    name += '"'; i += 2; continue
                return name, at + i + 1
            name += s[i]; i += 1
        unavailable('invalid CREATE')
    end = next((i for i, c in enumerate(s) if not (c.isascii() and (c.isalnum() or c == '_'))), len(s))
    if end == 0: unavailable('invalid CREATE')
    return s[:end].lower(), at + end


PG_DESCRIBE_COLUMNS = ("SELECT a.attname AS name, format_type(a.atttypid, a.atttypmod) AS type, a.attnotnull AS notnull, "
    "pg_get_expr(d.adbin, d.adrelid) AS default, a.attidentity::text AS identity, a.attgenerated::text AS generated, "
    "co.collname::text AS collation FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum "
    "LEFT JOIN pg_collation co ON co.oid = a.attcollation AND a.attcollation <> 0 "
    "WHERE a.attrelid = $1::oid AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum")
PG_DESCRIBE_CONSTRAINTS = ("SELECT c.contype::text AS kind, pg_get_constraintdef(c.oid) AS definition FROM pg_constraint c "
    "WHERE c.conrelid = $1::oid AND c.contype <> 'n' ORDER BY 1, 2")


def pg_describe(session, oid):
    columns = session.run(PG_DESCRIBE_COLUMNS, [25], [oid], True).rows
    constraints = session.run(PG_DESCRIBE_CONSTRAINTS, [25], [oid], True).rows
    return columns, constraints


def pg_relation(session, name):
    rows = session.run('SELECT to_regclass($1)::oid::text AS oid', [25], [name], True).rows
    cell = rows[0][0] if rows and rows[0] else None
    return None if cell is None else cell.decode('utf-8', 'replace')


# How PostgreSQL reports that another connection made the same table while this CREATE TABLE IF NOT EXISTS ran, where
# SQLite would have serialised the two: the relation exists (42P07), a catalogue key of the table's is taken (23505,
# on the name of its row type, itself or its sequence, once the other has committed), or its row type exists (42710,
# when the other commits between this statement's look for the relation and its making of the type; D-3171). Each
# means the other's table is committed, so the statement, run once more, finds it and goes on to the comparison. A
# refusal with another cause (a type of the name that is no table's, say) fails again, and that failure is the
# answer. fortis-runtime's CONCURRENT_CREATE is the same.
PG_CONCURRENT_CREATE = ('42P07', '23505', '42710')


def pg_create_table(session, sql, tx):
    """`Model.createTable` (Platform 5.2, 5.4; X-966): `CREATE TABLE IF NOT EXISTS`, then the existing table compared
    with the model's by asking PostgreSQL to describe both: inside a transaction (or a savepoint of the caller's) that
    rolls back, the expected table is made as a temporary table from the same statement, and the two are compared
    column by column and by their constraints (P-D12). A difference is `BadRow` naming the column, as on SQLite. It
    never alters a table."""
    from . import postgres
    table, after = pg_table_name(sql)
    if 'IF NOT EXISTS' in sql[:after].upper():
        create = sql
    else:
        at = sql.upper().find('TABLE') + 5
        create = 'CREATE TABLE IF NOT EXISTS' + sql[at:]
    try:
        session.run(create, [], [], tx)
    except DataError as e:
        if getattr(e, 'sqlstate', None) not in PG_CONCURRENT_CREATE: raise
        session.run(create, [], [], tx)
    quoted = '"' + table.replace('"', '""') + '"'
    temporary = 'CREATE TEMPORARY TABLE ' + quoted + sql[after:]
    if tx:
        session.simple('SAVEPOINT fortis_compare'); opened = False
    else:
        session.simple('BEGIN'); opened = True
    problem = None
    try:
        real = pg_relation(session, quoted)
        if real is None: unavailable(table + ': expected a table')
        session.run(temporary, [], [], True)
        expected = pg_relation(session, 'pg_temp.' + quoted)
        if expected is None: unavailable(postgres.UNAVAILABLE)
        want, want_constraints = pg_describe(session, expected)
        got, got_constraints = pg_describe(session, real)
        name = lambda row: None if row is None or row[0] is None else row[0].decode('utf-8', 'replace')
        for i in range(max(len(want), len(got))):
            w = want[i] if i < len(want) else None
            g = got[i] if i < len(got) else None
            if w != g:
                bad(name(w) or name(g) or table, 'schema mismatch')
        if want_constraints != got_constraints: bad('', 'constraint mismatch')
    except DataError as e:
        problem = e
    undone = None
    try:
        session.simple('ROLLBACK' if opened else 'ROLLBACK TO SAVEPOINT fortis_compare; RELEASE SAVEPOINT fortis_compare')
    except DataError as e:
        undone = e
    if problem is not None: raise problem
    if undone is not None: raise undone
    if tx and not session.in_transaction(): raise DataError('Busy', postgres.BUSY)
    return 0


MIGRATIONS = "CREATE TABLE IF NOT EXISTS fortis_migrations(number INTEGER PRIMARY KEY, name TEXT NOT NULL, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL) STRICT"
_KIT_TABLES = None


def kit_tables():
    """The tables the kit keeps in an application's database, each read from where it is declared (the ledger here,
    sessions.py's and openid.py's tables), so that every protection names them all: no migration on either engine and
    no raw block changes one (Platform 5.3; deep review P1-5). fortis-runtime's `data::kit_tables` reads the same
    declarations."""
    global _KIT_TABLES
    if _KIT_TABLES is None:
        from . import openid, sessions
        _KIT_TABLES = tuple(re.match(r'CREATE TABLE IF NOT EXISTS (\w+)\(', sql)[1]
                            for sql in (MIGRATIONS, sessions.TABLE, openid.TABLE))
    return _KIT_TABLES


def mismatch():
    raise DataError('MigrationMismatch', '')


def migration_file_name(name):
    """A migration file's name: its number, its name without an engine, and the engine it is for (None: both).
    `NNNN_name.sql`, `NNNN_name.postgres.sql` or `NNNN_name.sqlite.sql`, the name of ASCII letters, digits and `_`
    (Platform 5.3; P-Q3, the owner's decision of 9 December). None for any other name."""
    if not name.endswith('.sql'): return None
    stem, engine = name[:-4], None
    if stem.endswith('.postgres'): stem, engine = stem[:-9], POSTGRES
    elif stem.endswith('.sqlite'): stem, engine = stem[:-7], SQLITE
    if (len(stem) < 6 or not stem.isascii() or not stem[:4].isdigit() or stem[4] != '_'
            or not all(c.isalnum() or c == '_' for c in stem[5:])):
        return None
    return int(stem[:4]), stem + '.sql', engine


def select_migrations(names, engine):
    """Which file of a folder's names runs on `engine` for each number, in order: for each number the folder holds
    either one plain file, or one or two engine files that share one name; the number's file is its own engine's if
    there is one, else the plain one, and a number with only the other engine's file is a gap. Anything else, and a
    gap, is a mismatch on every engine. For each number from 1: the file's name in the folder and the name the ledger
    records (without the engine). fortis-runtime's `migrations::select` is the same rule
    (tests/cases/data/migration_files.json)."""
    numbers = {}
    for name in names:
        if not name.endswith('.sql'): continue
        parsed = migration_file_name(name)
        if parsed is None: mismatch()
        number, ledger, for_engine = parsed
        plain, engines = numbers.setdefault(number, ([], []))
        if for_engine is None: plain.append(name)
        else: engines.append((for_engine, ledger, name))
    out = []
    for i, number in enumerate(sorted(numbers), 1):
        if number != i: mismatch()
        plain, engines = numbers[number]
        if len(plain) == 1 and not engines:
            out.append((plain[0], plain[0]))
        elif not plain and len(engines) == 1:
            if engines[0][0] != engine: mismatch()
            out.append((engines[0][2], engines[0][1]))
        elif not plain and len(engines) == 2 and engines[0][0] != engines[1][0] and engines[0][1] == engines[1][1]:
            mine = engines[0] if engines[0][0] == engine else engines[1]
            out.append((mine[2], mine[1]))
        else:
            mismatch()
    return out


def migration_files(directory, engine=SQLITE):
    """The numbered migrations for `engine`, listed and read through no link (D-1785): the directory is reached by
    FileSystem's walk and held, listed through its handle, and each `.sql` file opened relative to it, a regular file
    only, so a link another process swaps into the path after the FileSystem check cannot make migrate read files
    outside the root. Each entry is (number, the name the ledger records, its checksum, its text)."""
    from interpreter import intrinsics

    def select(name):
        if not name.endswith('.sql'): return False
        if migration_file_name(name) is None: mismatch()
        return True
    try:
        raw = dict(intrinsics._fs_read_directory(os.path.abspath(os.fspath(directory)), select))
    except (OSError, ValueError, intrinsics._Refused): unavailable('migration file unavailable')
    result = []
    for number, (file, ledger) in enumerate(select_migrations(sorted(raw), engine), 1):
        try: text = raw[file].decode('utf-8')
        except UnicodeError: unavailable('migration file unavailable')
        result.append((number, ledger, hashlib.sha256(raw[file]).hexdigest(), text))
    return result


def migration_authorizer(action, first, second, database, trigger):
    # SQLite's action-specific arguments, as in rusqlite AuthAction and the Rust runtime.
    # https://www.sqlite.org/c3ref/c_alter_table.html
    if action in (sqlite3.SQLITE_TRANSACTION, sqlite3.SQLITE_SAVEPOINT, sqlite3.SQLITE_ATTACH,
                  sqlite3.SQLITE_DETACH, sqlite3.SQLITE_PRAGMA): return sqlite3.SQLITE_DENY
    if action in (sqlite3.SQLITE_CREATE_INDEX, sqlite3.SQLITE_CREATE_TEMP_INDEX,
                  sqlite3.SQLITE_CREATE_TRIGGER, sqlite3.SQLITE_CREATE_TEMP_TRIGGER,
                  sqlite3.SQLITE_DROP_INDEX, sqlite3.SQLITE_DROP_TEMP_INDEX,
                  sqlite3.SQLITE_DROP_TRIGGER, sqlite3.SQLITE_DROP_TEMP_TRIGGER, sqlite3.SQLITE_ALTER_TABLE):
        table = second
    elif action in (sqlite3.SQLITE_CREATE_TABLE, sqlite3.SQLITE_CREATE_TEMP_TABLE,
                    sqlite3.SQLITE_CREATE_VIEW, sqlite3.SQLITE_CREATE_TEMP_VIEW,
                    sqlite3.SQLITE_DELETE, sqlite3.SQLITE_DROP_TABLE, sqlite3.SQLITE_DROP_TEMP_TABLE,
                    sqlite3.SQLITE_DROP_VIEW, sqlite3.SQLITE_DROP_TEMP_VIEW,
                    sqlite3.SQLITE_INSERT, sqlite3.SQLITE_UPDATE, sqlite3.SQLITE_ANALYZE,
                    sqlite3.SQLITE_CREATE_VTABLE, sqlite3.SQLITE_DROP_VTABLE):
        table = first
    elif action in (sqlite3.SQLITE_READ, sqlite3.SQLITE_SELECT, sqlite3.SQLITE_REINDEX,
                    sqlite3.SQLITE_FUNCTION, sqlite3.SQLITE_RECURSIVE):
        table = None
    else:
        return sqlite3.SQLITE_DENY
    return sqlite3.SQLITE_DENY if (table or '').lower() in kit_tables() else sqlite3.SQLITE_OK


def kit_schema(conn):
    """What a migration may not add to the schema, as the schema shows it: the kit tables there are, and the triggers
    and views whose SQL names one, compared case-insensitively whether quoted or not. SQLite authorises a trigger's
    body only when a statement that fires it is prepared, and gives an `ALTER TABLE ... RENAME TO` its old name, so the
    authorizer sees neither (X-1021; deep review P1-5). fortis-runtime's `migrations::kit_schema` is the same."""
    kit = kit_tables()
    rows = conn.execute("SELECT type, lower(name), lower(coalesce(sql, '')) FROM (SELECT type,name,sql FROM sqlite_master "
                        "UNION ALL SELECT type,name,sql FROM sqlite_temp_master) WHERE type IN ('table','trigger','view')")
    return {(kind, name, sql) for kind, name, sql in rows
            if (name in kit if kind == 'table' else any(k in sql for k in kit))}


def migration_script(conn, sql):
    # complete_statement recognises trigger bodies, strings and comments. execute never implicitly commits.
    conn.set_authorizer(migration_authorizer)
    try:
        pending = ''
        for char in sql:
            pending += char
            if char == ';' and sqlite3.complete_statement(pending):
                conn.execute(pending)
                pending = ''
        # SQLite's tokenizer CC_SPACE: space, tab, LF, CR and form feed only.
        # Python's Unicode strip would silently accept invalid SQL after a statement.
        if pending.strip(' \t\n\r\f'): conn.execute(pending)
    finally:
        conn.set_authorizer(None)


POSTGRES_MIGRATIONS = ("CREATE TABLE IF NOT EXISTS fortis_migrations(number bigint PRIMARY KEY, name text NOT NULL, "
                       "checksum text NOT NULL, applied_at bigint NOT NULL)")
# The advisory lock every migrator of a PostgreSQL database takes, so two cannot apply a file twice ("fortismg").
POSTGRES_LOCK = 0x666f72746973_6d67


def migrate_postgres(database, files):
    """Each file in its own transaction (read committed: DDL needs no more) that first takes the advisory lock and
    compares the applied prefix again; the file is split and checked before anything of it runs, its statements run
    in turn, each leaving the file's transaction open, and a failing statement rolls the file back alone (Platform
    5.3; P-D11)."""
    from . import postgres
    db = database.connect()
    session = db._session
    text = lambda cell: '' if cell is None else cell.decode('utf-8', 'replace')
    applied = 0
    try:
        while True:
            try:
                session.simple('BEGIN')
                session.simple(f'SELECT pg_advisory_xact_lock({POSTGRES_LOCK})')
                pg_execute(session, POSTGRES_MIGRATIONS, [], True)
                rows = session.run('SELECT number::text, name, checksum FROM fortis_migrations ORDER BY number', [], [], False).rows
                if len(rows) > len(files) or any((text(r[0]), text(r[1]), text(r[2])) != (str(f[0]), f[1], f[2]) for r, f in zip(rows, files)):
                    mismatch()
                more = len(rows) < len(files)
                if more:
                    number, name, checksum, sql = files[len(rows)]
                    try: statements = postgres.split(number, sql)
                    except postgres.Refused as refused: unavailable(str(refused))
                    for statement_text in statements:
                        session.run(statement_text, [], [], False)
                        if not session.in_transaction(): unavailable(f'migration {number:04}: ended the transaction')
                    session.run('INSERT INTO fortis_migrations VALUES($1, $2, $3, $4)', [20, 25, 25, 20],
                                [str(number), name, checksum, str(int(time.time()))], False)
                pg_commit(session)
            except DataError as problem:
                if session.open_transaction():
                    try: pg_rollback(session)
                    except DataError: pass
                if problem.kind not in ('Busy', 'MigrationMismatch'): problem.kind = 'Unavailable'
                raise
            if not more: return applied
            applied += 1
    finally:
        db.close()


def migrate(database, directory):
    files = migration_files(directory, database.engine)
    if database.engine == POSTGRES: return migrate_postgres(database, files)
    db = database.connect()
    conn = db._conn
    applied = 0
    try:
        while True:
            conn.execute('BEGIN IMMEDIATE')
            try:
                create_table(conn, MIGRATIONS, [])
                rows = conn.execute('SELECT number,name,checksum FROM fortis_migrations ORDER BY number').fetchall()
                if len(rows) > len(files) or any(tuple(row) != files[i][:3] for i, row in enumerate(rows)): mismatch()
                if len(rows) == len(files):
                    conn.execute('COMMIT')
                    return applied
                number, name, checksum, sql = files[len(rows)]
                before = kit_schema(conn)
                migration_script(conn, sql)
                if not kit_schema(conn) <= before:
                    unavailable('migration schema names a kit table')
                conn.execute('INSERT INTO fortis_migrations VALUES(?,?,?,?)', (number, name, checksum, int(time.time())))
                conn.execute('COMMIT')
                applied += 1
            except BaseException:
                if conn.in_transaction: conn.execute('ROLLBACK')
                raise
    except DataError as problem:
        if problem.kind not in ('Busy', 'MigrationMismatch'): problem.kind = 'Unavailable'
        raise
    except (sqlite3.Error, MemoryError) as e:
        problem = failure(e)
        if problem.kind != 'Busy': problem.kind = 'Unavailable'
        raise problem from e
    finally:
        db.close()
