"""Confinement through the standard sqlite3 module, including raced path changes."""
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch
from support import ROOT, databases_closed
from interpreter import data


class Connections(unittest.TestCase):
    def refused(self, call):
        with self.assertRaises(data.DataError) as caught: call()
        self.assertEqual((caught.exception.kind, caught.exception.detail),
                         ('Unavailable', 'unable to open database file'))

    def test_symlink_swapped_after_lstat_is_refused_before_setup(self):
        for create in (True, False):
            for exists in (True, False):
                with self.subTest(create=create, exists=exists), tempfile.TemporaryDirectory() as folder, databases_closed():
                    root = Path(folder) / 'root'
                    root.mkdir()
                    path, outside = root / 'shop.db', Path(folder) / 'outside.db'
                    if exists: sqlite3.connect(outside).close()
                    before = outside.read_bytes() if exists else None
                    if not create: data.open(str(path))
                    connect = sqlite3.connect
                    traced = []
                    def raced_connect(database_uri, **kwargs):
                        self.assertTrue(database_uri.endswith('?mode=rw'))
                        path.unlink()
                        path.symlink_to(outside)
                        conn = connect(database_uri, **kwargs)
                        conn.set_trace_callback(traced.append)
                        return conn
                    with patch.object(sqlite3, 'connect', side_effect=raced_connect):
                        self.refused(lambda: data.Database(str(path))._connect(create))
                    self.assertEqual(outside.read_bytes() if outside.exists() else None, before)
                    self.assertTrue(all(sql == 'PRAGMA database_list' for sql in traced), traced)
                    self.assertFalse(Path(str(outside) + '-wal').exists())

    def test_initial_creation_refuses_raced_parent_symlink(self):
        with tempfile.TemporaryDirectory() as folder, databases_closed():
            parent, outside = Path(folder) / 'root', Path(folder) / 'outside'
            parent.mkdir(); outside.mkdir()
            path = parent / 'shop.db'
            create_file = data.create_file
            def raced_create(value):
                parent.rename(Path(folder) / 'saved')
                parent.symlink_to(outside, target_is_directory=True)
                create_file(value)
            with patch.object(data, 'create_file', side_effect=raced_create):
                self.refused(lambda: data.open(str(path)))
            self.assertEqual(list(outside.iterdir()), [])

    # the connection's file moved away beneath it: Windows moves no file a connection holds open (WinError 32), as
    # data_review_check.py's replacement_connected cause leaves out there (D-2216)
    @unittest.skipIf(os.name == 'nt', 'POSIX renames a file an open connection holds')
    def test_connection_keeps_its_file_after_path_replacement(self):
        with tempfile.TemporaryDirectory() as folder, databases_closed():
            path, outside = Path(folder) / 'shop.db', Path(folder) / 'outside.db'
            outside.write_bytes(b'untouched')
            database = data.open(str(path))
            db = database.connect()
            db.execute('CREATE TABLE items(id INTEGER) STRICT', [])
            db.execute('INSERT INTO items VALUES(1)', [])
            path.rename(Path(folder) / 'saved.db')
            path.symlink_to(outside)
            tx = db.begin()
            tx.execute('INSERT INTO items VALUES(2)', [])
            tx.commit()
            self.assertEqual(db.query('SELECT count(*) AS n FROM items', []), ['{"n":2}'])
            self.refused(database.connect)
            self.assertFalse(database.reachable())
            db.close()
            self.assertEqual(outside.read_bytes(), b'untouched')
            path.unlink()
            (Path(folder) / 'saved.db').rename(path)
            with sqlite3.connect(path) as reopened:
                self.assertEqual(reopened.execute('SELECT count(*) FROM items').fetchone(), (2,))

    def test_lstat_failure_has_the_same_payload_as_sqlite_open_failure(self):
        for error in (PermissionError(), NotADirectoryError()):
            with self.subTest(error=error), patch.object(Path, 'lstat', side_effect=error):
                self.refused(lambda: data.connect_sqlite('unreachable.db'))

    def test_file_path_is_quoted_and_values_keep_embedded_nuls(self):
        with tempfile.TemporaryDirectory() as folder, databases_closed():
            # every character a `file:` URI must escape that the host's names may hold: Windows refuses `?` (D-2203)
            path = Path(folder) / ('tea #%é.db' if os.name == 'nt' else 'tea ?#%é.db')
            connection = data.open(str(path)).connect()
            connection.execute('CREATE TABLE items(value TEXT) STRICT', [])
            connection.execute('INSERT INTO items VALUES(?)', ['"a\\u0000b"'])
            self.assertEqual(connection.query('SELECT value FROM items', []), ['{"value":"a\\u0000b"}'])
            connection.close()
            self.assertTrue(path.is_file())

    def test_owned_transaction_can_return_from_a_blocking_task_and_roll_back(self):
        from concurrent.futures import ThreadPoolExecutor
        with tempfile.TemporaryDirectory() as folder, databases_closed():
            path = Path(folder) / 'task.db'
            database = data.open(str(path))
            def begin():
                db = database.connect()
                db.execute('CREATE TABLE items(id INTEGER) STRICT', [])
                tx = db.begin()
                tx.execute('INSERT INTO items VALUES(1)', [])
                db.close()  # the transaction retains its connection until its own exit
                return tx
            with ThreadPoolExecutor(max_workers=1) as pool:
                tx = pool.submit(begin).result(timeout=5)
            tx.abandon()
            with sqlite3.connect(path) as connection:
                self.assertEqual(connection.execute('SELECT count(*) FROM items').fetchone(), (0,))
