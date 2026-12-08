"""The same SQLite values and transaction scenarios run in Rust's data_values test."""
import gc
import os
import json
from pathlib import Path
import sqlite3
import tempfile
import time
import unittest
from unittest.mock import patch

from support import ROOT, databases_closed, table_tests
from interpreter import data


def stmt(sql, params=(), columns=()):
    return '/*fortis.data ' + json.dumps({'params':list(params), 'columns':list(columns)}) + '*/ ' + sql


class SqlMetadata(unittest.TestCase):
    pass


table_tests(SqlMetadata, 'data/sql_metadata.json',
            lambda test, sql, expected: test.assertEqual(data.statement(sql)[0], expected))


class SwapDuringOpen(unittest.TestCase):
    """D-2106, the reviewer's probe made deterministic, as fortis-runtime's data.rs test of the same name: with `sub` a
    real directory inside the root, `sub` (or the database's own name) becomes a link to a directory outside it just
    before SQLite's open. Nothing outside is made, opened for writing or changed, and the open fails Unavailable."""

    @unittest.skipUnless(os.name == 'posix', 'the swap needs Unix links (X-1241)')
    def test_a_link_swapped_in_during_the_open_makes_and_writes_nothing_outside(self):
        real_connect = sqlite3.connect
        cases = (('parent, nothing outside', False, False, False), ('parent, a database outside', True, False, False),
                 ('last name, a database outside', True, True, False), ('parent, later connect', True, False, True))
        for case, planted, swap_last, later in cases:
            with self.subTest(case), tempfile.TemporaryDirectory() as directory, databases_closed():
                directory = Path(os.path.realpath(directory))
                sub, outside = directory / 'root' / 'sub', directory / 'outside'
                sub.mkdir(parents=True)
                outside.mkdir()
                target, path = outside / 'db', sub / 'db'
                if planted:
                    c = real_connect(target)
                    c.executescript('PRAGMA journal_mode=DELETE; CREATE TABLE marker(v); INSERT INTO marker VALUES(1);')
                    c.close()
                before = target.read_bytes() if planted else None
                database = data.open(str(path)) if later else None

                def connect(*args, **kwargs):
                    if swap_last:
                        path.unlink()
                        path.symlink_to(target)
                    else:
                        sub.rename(sub.with_suffix('.real'))
                        sub.symlink_to(outside, target_is_directory=True)
                    return real_connect(*args, **kwargs)
                with patch.object(sqlite3, 'connect', side_effect=connect), self.assertRaises(data.DataError) as caught:
                    database.connect() if later else data.open(str(path))
                self.assertEqual(caught.exception.kind, 'Unavailable')
                self.assertEqual(sorted(os.listdir(outside)), ['db'] if planted else [], 'nothing made outside')
                self.assertEqual(target.read_bytes() if planted else None, before, 'the database outside is unchanged')
                if later:
                    self.assertFalse(database.reachable())

    @unittest.skipUnless(os.name == 'posix', 'links')
    def test_the_database_file_is_made_by_the_walk_alone(self):
        with tempfile.TemporaryDirectory() as directory, databases_closed():
            directory = Path(os.path.realpath(directory))
            path = directory / 'made.db'
            database = data.open(str(path))
            self.assertTrue(path.is_file() and not path.is_symlink())
            path.unlink()
            with self.assertRaises(data.DataError):
                database.connect()
            self.assertFalse(path.exists(), 'connect never makes the file')
            path.symlink_to(directory / 'elsewhere.db')
            with self.assertRaises(data.DataError):
                data.open(str(path))
            self.assertFalse((directory / 'elsewhere.db').exists(), 'a link is refused, never followed')


class Values(unittest.TestCase):
    def check(self, row, expect):
        self.expected = expect
        if row.get('scenario') == 'engine_error':
            engine = sqlite3.OperationalError(row['message'])
            engine.sqlite_errorcode = int(row['code'])
            e = data.failure(engine)
            self.assertEqual((e.kind, e.column), (expect['error'], expect['column']))
            self.assertEqual(e.detail, expect['message'])
            return
        with tempfile.TemporaryDirectory() as directory, databases_closed():
            if row.get('scenario') == 'open_failure':
                Path(directory, 'invalid.db').write_text('not a database', encoding='utf-8', newline='')
                self.error('Unavailable', lambda:data.open(str(Path(directory) / row['path'])))
                return
            if row.get('scenario') == 'replacement':
                if os.name != 'posix' and row['replacement'] not in ('missing', 'directory'):
                    # as fortis-runtime's data_values.rs: the other replacements are Unix links and FIFOs
                    self.skipTest(f"SQLite replacement {row['replacement']} requires Unix links or FIFOs (X-1241)")
                inside = Path(directory, 'inside'); inside.mkdir()
                outside = Path(directory, 'outside'); outside.mkdir()
                path, target = inside / 'test.db', outside / 'test.db'
                database = data.open(str(path))
                database.connect().close()
                target.write_bytes(b'untouched')
                replacement = row['replacement']
                if replacement in ('wal_symlink', 'shm_symlink'):
                    Path(str(path) + '-' + replacement[:3]).symlink_to(target)
                else: path.unlink()
                if replacement == 'symlink': path.symlink_to(target)
                elif replacement == 'directory': path.mkdir()
                elif replacement == 'fifo': os.mkfifo(path)
                elif replacement == 'parent_symlink':
                    inside.rename(Path(directory, 'old'))
                    inside.symlink_to(outside, target_is_directory=True)
                self.error('Unavailable', database.connect)
                self.assertFalse(database.reachable())
                self.assertEqual(target.read_bytes(), b'untouched')
                if replacement == 'missing': self.assertFalse(path.exists())
                return
            database = data.open(str(Path(directory) / 'test.db'))
            db = database.connect()
            if row.get('scenario') == 'statement_failure':
                for sql in row['setup']: db.execute(sql, [])
                with self.assertRaises(data.DataError) as caught:
                    getattr(db, row['operation'])(row['statement'], [])
                self.assertEqual((caught.exception.kind, caught.exception.column, caught.exception.detail), (expect['error'], expect['column'], expect['message']))
                return
            if row.get('scenario') == 'transaction_abort':
                db.execute('CREATE TABLE items(id INTEGER PRIMARY KEY, value TEXT NOT NULL) STRICT', [])
                if row['cause'] == 'trigger':
                    db.execute("CREATE TRIGGER stop BEFORE INSERT ON items WHEN NEW.id=1 BEGIN SELECT RAISE(ROLLBACK, 'hostile rollback'); END", [])
                    sql = "INSERT INTO items VALUES(1, 'tea')"
                else:
                    pages = db._conn.execute('PRAGMA page_count').fetchone()[0]
                    db._conn.execute('PRAGMA max_page_count=' + str(pages))
                    sql = "INSERT INTO items VALUES(1, hex(zeroblob(100000)))"
                tx = db.begin()
                tx.execute("INSERT INTO items VALUES(0, 'before')", [])
                if row['operation'] == 'query': sql += ' RETURNING id,value'
                self.error('Unavailable', lambda:getattr(tx,row['operation'])(sql, []))
                self.assertFalse(db._conn.in_transaction)
                self.expected = dict(error='Unavailable',column='',message=expect['later_message'])
                self.error('Unavailable', lambda:tx.execute("INSERT INTO items VALUES(2, 'after')", []))
                self.error('Unavailable', lambda:tx.query('SELECT * FROM items', []))
                with self.assertRaises(data.DataError) as caught: db.begin()
                self.assertEqual(caught.exception.kind, 'Busy')
                if row['cleanup'] == 'commit': self.error('Unavailable', tx.commit)
                else: getattr(tx,row['cleanup'])()
                self.assertEqual(tx.cleanup_errors, [])
                self.assertTrue(tx._done)
                self.assertEqual(db.query('SELECT * FROM items', []), [])
                db.begin().rollback()
                return
            if 'scenario' in row:
                self.scenario(row['scenario'], database, db)
                return
            db.execute('CREATE TABLE items(value ' + row['storage'] + ') STRICT', [])
            sql = stmt('INSERT INTO items VALUES (?)', [row['type']])
            if 'error' in expect:
                with self.assertRaises(data.DataError) as e:
                    db.execute(sql, [row['value']])
                self.assertEqual((e.exception.kind,e.exception.column), (expect['error'],expect['column']))
                self.assertEqual(e.exception.detail, expect['message'])
            else:
                self.assertEqual(db.execute(sql, [row['value']]), 1)
                got = db.query(stmt('SELECT value FROM items', columns=[row['type']]), [])
                self.assertEqual(got, ['{"value":' + expect['value'] + '}'])

    def scenario(self, name, database, db):
        create = 'CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY, value TEXT NOT NULL) STRICT'
        db.execute(create, [])
        if name.startswith('transaction_'):
            tx = db.begin()
            tx.execute('INSERT INTO items VALUES (1, ?)', ['"tea"'])
            self.assertEqual(tx.query('SELECT value FROM items', []), ['{"value":"tea"}'])
            if name.endswith('commit'): tx.commit()
            elif name.endswith('rollback'): tx.rollback()
            else:
                del tx
                gc.collect()
            self.assertEqual(len(db.query('SELECT * FROM items', [])), int(name.endswith('commit')))
        elif name == 'generated_key':
            self.assertEqual(db.query('INSERT INTO items(value) VALUES (?) RETURNING id,value', ['"tea"']), ['{"id":1,"value":"tea"}'])
        elif name == 'live_db_busy':
            tx = db.begin()
            for call in [lambda:db.query('SELECT 1', []), lambda:db.execute(create, []), db.begin]:
                self.error('Busy', call)
            tx.rollback()
            self.assertEqual(db.query('SELECT 1 AS n', []), ['{"n":1}'])
        elif name == 'writer_busy':
            other = database.connect()
            tx = db.begin()
            start = time.monotonic()
            self.error('Busy', other.begin)
            self.assertGreaterEqual(time.monotonic()-start, 4.5)
            self.assertEqual(other.query('SELECT * FROM items', []), [])
            tx.rollback()
            other.begin().rollback()
        elif name == 'schema_mismatch':
            db.execute(create, [])
            self.error('BadRow', lambda:db.execute(create.replace('value TEXT', 'value INTEGER'), []), 'value')
            self.assertEqual(db.query('SELECT * FROM items', []), [])
        elif name == 'schema_check_mismatch':
            self.error('BadRow', lambda:db.execute(create.replace('value TEXT NOT NULL', "value TEXT NOT NULL CHECK(value IN ('a'))"), []), 'value')
        elif name == 'strict_required':
            self.error('BadRow', lambda:db.execute('CREATE TABLE loose(value TEXT)', []))
        elif name == 'conflict':
            db.execute('INSERT INTO items VALUES (1, ?)', ['"tea"'])
            self.error('Conflict', lambda:db.execute('INSERT INTO items VALUES (1, ?)', ['"tea"']))
        elif name == 'foreign_key_conflict':
            db.execute('CREATE TABLE child(id INTEGER REFERENCES items(id)) STRICT', [])
            self.error('Conflict', lambda:db.execute('INSERT INTO child VALUES (99)', []))
        elif name == 'bad_row_bool':
            self.error('BadRow', lambda:db.query(stmt('SELECT 2 AS active',columns=['Bool']), []), 'active')
        elif name == 'bad_row_blob':
            self.error('BadRow', lambda:db.query("SELECT x'80' AS value", []), 'value')
        elif name == 'connection_hardening':
            for connection in (db, database.connect()):
                self.assertEqual(connection.query('PRAGMA trusted_schema', []), ['{"trusted_schema":0}'])
                self.assertTrue(connection._conn.getconfig(sqlite3.SQLITE_DBCONFIG_DEFENSIVE))
                self.assertEqual(connection.query('PRAGMA cell_size_check', []), ['{"cell_size_check":1}'])
                self.assertEqual(connection._conn.getlimit(sqlite3.SQLITE_LIMIT_LENGTH), 1_000_000_000)
                self.assertEqual(connection._conn.getlimit(sqlite3.SQLITE_LIMIT_TRIGGER_DEPTH), 1000)
                connection.execute('PRAGMA writable_schema=ON', [])
                with self.assertRaises(data.DataError): connection.execute("DELETE FROM sqlite_schema", [])
                self.assertEqual(connection.query('SELECT * FROM items', []), [])
        elif name == 'wal':
            self.assertEqual(db.query('PRAGMA journal_mode', []), ['{"journal_mode":"wal"}'])
            self.assertEqual(db.query('PRAGMA busy_timeout', []), ['{"timeout":5000}'])
        elif name == 'reachable':
            self.assertTrue(database.reachable())
        elif name == 'closed_tx':
            tx = db.begin(); tx.rollback()
            self.error('Unavailable', lambda:tx.query('SELECT 1', []))
        elif name == 'commit_failure':
            db.execute('CREATE TABLE child(id INTEGER REFERENCES items(id) DEFERRABLE INITIALLY DEFERRED) STRICT', [])
            tx = db.begin(); tx.execute('INSERT INTO child VALUES (99)', [])
            self.error('Conflict', tx.commit)
            self.assertEqual(db.query('SELECT * FROM child', []), [])
        else:
            self.fail(name)

    def error(self, kind, call, column=None):
        with self.assertRaises(data.DataError) as e: call()
        self.assertEqual(e.exception.kind, kind)
        if hasattr(self, 'expected') and 'message' in self.expected:
            self.assertEqual((e.exception.kind,e.exception.column,e.exception.detail), (self.expected['error'],self.expected['column'],self.expected['message']))
        if column and (kind != 'BadRow' or column == 'STRICT'): self.assertIn(column, str(e.exception))
        if kind == 'BadRow' and column and column != 'STRICT': self.assertEqual(e.exception.column, column)

    def test_old_host_refused(self):
        with patch.object(sqlite3, 'sqlite_version_info', (3, 36, 0)):
            self.error('Unavailable', lambda:data.open('unused.db'), '3.37')

    def test_database_is_shared_connections_stay_on_their_threads(self):
        from concurrent.futures import ThreadPoolExecutor
        with tempfile.TemporaryDirectory() as directory, databases_closed() as opened:
            path = str(Path(directory) / 'test.db')
            database = data.open(path)
            database.connect().execute('CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT', [])
            def insert(worker):
                db = database.connect()
                for i in range(5):
                    tx = db.begin()
                    tx.execute('INSERT INTO items VALUES (?)', [str(worker*5+i)])
                    tx.commit()
            with ThreadPoolExecutor(max_workers=4) as pool:
                list(pool.map(insert, range(4)))
            reopened = data.open(path)
            self.assertEqual(reopened.connect().query('SELECT count(*) AS n FROM items', []), ['{"n":20}'])
            for conn in opened:                 # Windows moves no file a connection holds open (D-2216)
                conn.close()
            Path(path).rename(Path(directory) / 'moved.db')
            Path(path).mkdir()
            self.assertFalse(database.reachable())

    def test_failed_rollback_disables_connection(self):
        with tempfile.TemporaryDirectory() as directory, databases_closed():
            db = data.open(str(Path(directory) / 'test.db')).connect()
            tx = db.begin()
            db._conn.set_authorizer(lambda action, op, *rest: sqlite3.SQLITE_DENY if action == sqlite3.SQLITE_TRANSACTION and op == 'ROLLBACK' else sqlite3.SQLITE_OK)
            self.error('Unavailable', tx.rollback)
            self.error('Unavailable', lambda:db.query('SELECT 1', []), 'unusable')

    def test_external_rollback_is_detected_before_operations(self):
        for operation in ('query', 'execute', 'commit', 'rollback', 'abandon'):
            with self.subTest(operation), tempfile.TemporaryDirectory() as directory, databases_closed():
                db = data.open(str(Path(directory) / 'test.db')).connect()
                tx = db.begin()
                db._conn.execute('ROLLBACK')
                if operation == 'commit': self.error('Unavailable', tx.commit, 'transaction aborted by SQLite')
                elif operation in ('query', 'execute'):
                    self.error('Unavailable', lambda:getattr(tx,operation)('SELECT 1', []), 'transaction aborted by SQLite')
                    tx.rollback()
                else: getattr(tx,operation)()
                self.assertTrue(tx._done)
                self.assertEqual(tx.cleanup_errors, [])
                self.assertEqual(db.query('SELECT 1 AS n', []), ['{"n":1}'])

    def test_statement_failure_that_keeps_transaction_can_be_recovered(self):
        with tempfile.TemporaryDirectory() as directory, databases_closed():
            db = data.open(str(Path(directory) / 'test.db')).connect()
            db.execute('CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT', [])
            tx = db.begin()
            tx.execute('INSERT INTO items VALUES(1)', [])
            self.error('Conflict', lambda:tx.execute('INSERT INTO items VALUES(1)', []))
            self.assertTrue(db._conn.in_transaction)
            tx.execute('INSERT INTO items VALUES(2)', [])
            tx.rollback()
            self.assertEqual(db.query('SELECT * FROM items', []), [])

    def test_memory_errors_at_connection_and_transaction_boundaries(self):
        from unittest.mock import Mock
        with patch.object(data, 'connect_sqlite', side_effect=MemoryError()):
            self.error('Unavailable', lambda:data.Database('unused.db').connect())
            self.assertFalse(data.Database('unused.db').reachable())
        engine = Mock()
        engine.execute.side_effect = MemoryError()
        db = data.Db(engine)
        for operation in [db.begin, lambda:db.query('SELECT 1', []), lambda:db.execute('DELETE FROM items', [])]:
            self.error('Unavailable', operation, 'out of memory')
        db._live = True
        tx = data.Tx(db)
        self.error('Unavailable', tx.commit, 'out of memory')
        self.assertTrue(tx._done)
        self.assertTrue(db._broken)
        self.assertEqual([(e.kind,e.detail) for e in tx.cleanup_errors], [('Unavailable','out of memory')])


table_tests(Values, 'data/values.json', Values.check)
