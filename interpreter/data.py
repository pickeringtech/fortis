"""SQLite intrinsics of fortis.data (X-969, X-976), independent of backend value representations.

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


class Operation:
    def __init__(self, operation, collection=''):
        from interpreter import tracing
        self.operation,self.collection=operation,collection
        self.begun=time.monotonic_ns()
        attrs = {'db.system.name':'sqlite', 'db.operation.name':operation}
        if collection: attrs['db.collection.name'] = collection
        self.span=tracing.start(f'{operation} {collection}' if collection else operation,3,attrs)

    def __enter__(self): return self

    def __exit__(self, *_):
        from interpreter import tracing, metrics
        metrics.REGISTRY.record_db(self.operation,self.collection,time.monotonic_ns()-self.begun)
        tracing.finish(self.span)


def instrument(operation):
    """Keep instrumentation outside data checks, so refused operations count too."""
    from functools import wraps
    def wrap(function):
        @wraps(function)
        def run(*args, **kwargs):
            labels = trace_labels(args[1]) if operation == 'SQL' else (operation,'')
            with Operation(*labels): return function(*args,**kwargs)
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


def statement(text):
    params, columns = [], []
    if text.startswith('/*fortis.data '):
        end = text.find('*/')
        if end < 0: unavailable('unterminated data metadata')
        try:
            meta = json.loads(text[14:end])
            if not isinstance(meta, dict) or set(meta) - {'params', 'columns'}: unavailable('invalid data metadata')
            params, columns = meta.get('params', []), meta.get('columns', [])
            for types in (params, columns):
                if not isinstance(types, list) or any(t not in ('Int','Float','Bool','String','Int?','Float?','Bool?','String?') for t in types):
                    unavailable('invalid data type hint')
        except (ValueError, TypeError) as e:
            unavailable('invalid data metadata')
        text = text[end+2:].strip(UNICODE_WHITESPACE)
    return text, params, columns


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


class Database:
    def display(self): return "Database()"

    def __init__(self, path):
        self.path = path
        self._lock = threading.Lock()

    def connect(self): return self._connect(False)

    @instrument("CONNECT")
    def _connect(self, create):
        try:
            with self._lock: return Db(connect_sqlite(self.path, create))
        except (sqlite3.Error, MemoryError, OSError, ValueError) as e: raise failure(e) from e

    @instrument("MIGRATE")
    def migrate(self, directory):
        return migrate(self, directory)

    @instrument("REACHABLE")
    def reachable(self):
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


class Db:
    def display(self): return "Db()"

    def __init__(self, conn):
        self._conn, self._live, self._broken = conn, False, False
        self._close_requested = False

    def close(self):
        self._close_requested = True
        if not self._live: self._conn.close()

    def _check(self, tx=False):
        request_deadline(self._conn)
        if self._broken: unavailable('connection unusable after failed rollback')
        if self._live and not tx: raise DataError('Busy', 'Db has a live Tx')

    def _run(self, sql, params, query, tx=False):
        self._check(tx)
        sql, types, columns = statement(sql)
        if types and len(types) != len(params): unavailable('parameter type hint count differs')
        values = [bind(p, types[i] if types else '', '') for i,p in enumerate(params)]
        try:
            if re.match(r'^\s*CREATE\s+TABLE\b',sql,re.I):
                if query: unavailable('createTable is an execute operation')
                return create_table(self._conn,sql,values)
            if re.match(r'^\s*(BEGIN|COMMIT|END|ROLLBACK|SAVEPOINT|RELEASE|ATTACH|DETACH)\b',sql,re.I):
                unavailable('transaction control is an intrinsic, not a statement')
            cursor = self._conn.execute(sql,values)
            if not query:
                if cursor.description: unavailable('execute statement returns rows')
                return max(0,cursor.rowcount)
            names = [d[0] for d in cursor.description or []]
            if not names: unavailable('query statement returns no columns')
            if len(names) != len(set(names)): unavailable('duplicate result column')
            if columns and len(columns) != len(names): unavailable('column type hint count differs')
            out = []
            for row in cursor:
                out.append('{' + ','.join(json_string(n)+':'+cell(v,columns[i] if columns else '',n) for i,(n,v) in enumerate(zip(names,row))) + '}')
            return out
        except (sqlite3.Error, MemoryError, UnicodeError, ValueError, OverflowError) as e: raise failure(e) from e

    @instrument("SQL")
    def query(self, statement, params): return self._run(statement,params,True)
    @instrument("SQL")
    def execute(self, statement, params): return self._run(statement,params,False)

    @instrument("BEGIN")
    def begin(self):
        self._check()
        try: self._conn.execute('BEGIN IMMEDIATE')
        except (sqlite3.Error, MemoryError) as e: raise failure(e) from e
        self._live = True
        return Tx(self)


class Tx:
    def display(self): return "Tx()"

    def __init__(self, db):
        self._db, self._done, self._aborted = db, False, False
        self.cleanup_errors = []

    def _check(self):
        request_deadline(self._db._conn)
        if self._done: unavailable('Tx has been consumed')
        if not self._db._conn.in_transaction: self._aborted = True
        if self._aborted: unavailable('transaction aborted by SQLite')

    def _run(self, statement, params, query):
        self._check()
        try:
            return self._db._run(statement,params,query,True)
        except BaseException:
            # Retain the primary failure, including one raised while stepping RETURNING rows.
            if not self._db._conn.in_transaction: self._aborted = True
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
            self._db._conn.execute('COMMIT')
        except (sqlite3.Error, MemoryError, DataError) as e:
            primary = e if isinstance(e, DataError) else failure(e)
            self.abandon()
            raise primary from e
        self._finish()

    @instrument("ROLLBACK")
    def rollback(self):
        if self._done: unavailable('Tx has been consumed')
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


MIGRATIONS = "CREATE TABLE IF NOT EXISTS fortis_migrations(number INTEGER PRIMARY KEY, name TEXT NOT NULL, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL) STRICT"
MIGRATION_NAME = re.compile(r"([0-9]{4})_([A-Za-z0-9_]+)\.sql")


def mismatch():
    raise DataError('MigrationMismatch', '')


def migration_files(directory):
    """The numbered migrations, listed and read through no link (D-1785): the directory is reached by FileSystem's walk
    and held, listed through its handle, and each `.sql` file opened relative to it, a regular file only, so a link
    another process swaps into the path after the FileSystem check cannot make migrate read files outside the root."""
    from interpreter import intrinsics

    def select(name):
        if not name.endswith('.sql'): return False
        if not MIGRATION_NAME.fullmatch(name): mismatch()
        return True
    result = []
    try:
        for name, raw in intrinsics._fs_read_directory(os.path.abspath(os.fspath(directory)), select):
            match = MIGRATION_NAME.fullmatch(name)
            result.append((int(match[1]), name, hashlib.sha256(raw).hexdigest(), raw.decode('utf-8')))
    except (OSError, UnicodeError, ValueError, intrinsics._Refused): unavailable('migration file unavailable')
    result.sort()
    if any(row[0] != i for i, row in enumerate(result, 1)): mismatch()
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
    return sqlite3.SQLITE_DENY if (table or '').lower() == 'fortis_migrations' else sqlite3.SQLITE_OK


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


def migrate(database, directory):
    files = migration_files(directory)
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
                migration_script(conn, sql)
                # SQLite defers authorising trigger bodies until a firing statement is prepared.
                if conn.execute("SELECT 1 FROM (SELECT type,sql FROM sqlite_master UNION ALL SELECT type,sql FROM sqlite_temp_master) WHERE type IN ('trigger','view') AND (instr(lower(sql),'fortis_migrations') > 0 OR instr(lower(sql),'fortis_sessions') > 0) LIMIT 1").fetchone():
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
