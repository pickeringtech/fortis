"""Expired requests cannot start data work; SQLite progress interruption retains rollback."""
import sqlite3
import tempfile
import time
import unittest
from pathlib import Path
from support import ROOT
from interpreter import data, request_limits as limits


class Deadlines(unittest.TestCase):
    def test_expired_work_fails_and_cleanup_rolls_back(self):
        with tempfile.TemporaryDirectory() as folder:
            database=data.open(str(Path(folder)/'a.db'));db=database.connect()
            db.execute('CREATE TABLE items(id INTEGER) STRICT',[])
            tx=db.begin();tx.execute('INSERT INTO items VALUES(1)',[])
            with limits.activate(time.monotonic_ns()-1):
                for call in (database.connect,lambda:db.query('SELECT 1',[]),lambda:tx.query('SELECT 1',[]),tx.commit):
                    with self.assertRaises(data.DataError) as caught:call()
                    self.assertEqual(caught.exception.kind,'Busy')
                tx.abandon()
            self.assertEqual(db.query('SELECT count(*) AS n FROM items',[]),['{"n":0}'])
            db.close()

    def test_running_query_is_interrupted(self):
        with tempfile.TemporaryDirectory() as folder:
            db=data.open(str(Path(folder)/'a.db')).connect()
            with limits.activate(time.monotonic_ns()+30_000_000):
                with self.assertRaises(data.DataError) as caught:
                    db.query('WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000000) SELECT sum(x) AS total FROM n',[])
                self.assertEqual((caught.exception.kind,caught.exception.detail),('Busy','request deadline passed'))
            self.assertEqual(db.query('SELECT 1 AS n',[]),['{"n":1}'])
            db.close()

    def test_lock_wait_is_limited_by_request_deadline(self):
        with tempfile.TemporaryDirectory() as folder:
            path=Path(folder)/'a.db';database=data.open(str(path));db=database.connect()
            db.execute('CREATE TABLE items(id INTEGER) STRICT',[])
            locker=sqlite3.connect(path,isolation_level=None);locker.execute('BEGIN EXCLUSIVE')
            try:
                started=time.monotonic()
                with limits.activate(time.monotonic_ns()+40_000_000):
                    with self.assertRaises(data.DataError) as caught:db.execute('INSERT INTO items VALUES(1)',[])
                    self.assertEqual(caught.exception.kind,'Busy')
                self.assertLess(time.monotonic()-started,1)
            finally:locker.execute('ROLLBACK');locker.close();db.close()
