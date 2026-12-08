"""Migration atomicity, immutable prefix and hardening (X-1011)."""
import os
from pathlib import Path
import tempfile
import unittest
from interpreter import data


class Migrations(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.files = self.root / 'migrations'; self.files.mkdir()
        self.database = data.open(str(self.root / 'shop.db'))

    def write(self, name, sql):
        (self.files / name).write_text(sql, encoding='utf-8', newline='')

    def run_migrations(self):
        return self.database.migrate(str(self.files))

    def test_order_once_and_changed(self):
        self.write('0002_insert.sql', 'INSERT INTO items VALUES(1);')
        self.write('0001_create.sql', 'CREATE TABLE items(id INTEGER) STRICT;')
        self.assertEqual(self.run_migrations(), 2)
        self.assertEqual(self.run_migrations(), 0)
        self.write('0001_create.sql', 'CREATE TABLE items(id TEXT) STRICT;')
        with self.assertRaises(data.DataError) as caught: self.run_migrations()
        self.assertEqual(caught.exception.kind, 'MigrationMismatch')

    def test_gap_duplicate_missing_preflight(self):
        self.write('0001_create.sql', 'CREATE TABLE items(id INTEGER) STRICT;')
        self.write('0003_gap.sql', 'SELECT 1;')
        with self.assertRaises(data.DataError): self.run_migrations()
        (self.files / '0003_gap.sql').unlink()
        self.assertEqual(self.run_migrations(), 1)
        self.write('0001_duplicate.sql', 'SELECT 1;')
        with self.assertRaises(data.DataError): self.run_migrations()
        (self.files / '0001_duplicate.sql').unlink()
        (self.files / '0001_create.sql').unlink()
        with self.assertRaises(data.DataError): self.run_migrations()

    def test_failing_file_rolls_back_alone(self):
        self.write('0001_create.sql', 'CREATE TABLE items(id INTEGER) STRICT;')
        self.write('0002_fail.sql', 'INSERT INTO items VALUES(1); SELECT * FROM absent;')
        with self.assertRaises(data.DataError): self.run_migrations()
        db = self.database.connect(); self.addCleanup(db.close)
        self.assertEqual(db.query('SELECT count(*) AS n FROM items', []), ['{"n":0}'])
        self.assertEqual(db.query('SELECT count(*) AS n FROM fortis_migrations', []), ['{"n":1}'])

    def test_sql_cannot_escape_transaction_or_weaken_hardening(self):
        for sql in ('COMMIT;', 'PRAGMA trusted_schema=ON;', "ATTACH ':memory:' AS other;",
                    'DELETE FROM fortis_migrations;', 'DROP TABLE fortis_migrations;'):
            self.write('0001_escape.sql', sql)
            with self.subTest(sql=sql), self.assertRaises(data.DataError): self.run_migrations()


class MigrationLinks(unittest.TestCase):
    """D-1785, as fortis-runtime's migrations.rs tests: the migration directory and its files are reached through no
    link, on the walk FileSystem uses."""

    @staticmethod
    def applied(database, table):
        db = database.connect()
        try:
            return bool(db.query(f"SELECT name FROM sqlite_master WHERE name='{table}'", []))
        finally:
            db._conn.close()

    @unittest.skipUnless(os.name == 'posix', 'Unix links')
    def test_a_link_in_the_migration_path_is_refused(self):
        with tempfile.TemporaryDirectory() as r, tempfile.TemporaryDirectory() as o:
            root, outside = Path(os.path.realpath(r)), Path(os.path.realpath(o))
            (outside / '0001_evil.sql').write_text('CREATE TABLE evil(x)', encoding='utf-8', newline='')
            migrations = root / 'migrations'
            migrations.symlink_to(outside, target_is_directory=True)
            database = data.open(str(root / 'db'))
            for setup in (lambda: None,
                          lambda: (migrations.unlink(), migrations.mkdir(),
                                   (migrations / '0001_evil.sql').symlink_to(outside / '0001_evil.sql')),
                          lambda: ((migrations / '0001_evil.sql').unlink(), (migrations / '0001_dir.sql').mkdir())):
                setup()
                with self.assertRaises(data.DataError) as caught:
                    database.migrate(str(migrations))
                self.assertEqual(caught.exception.kind, 'Unavailable')
            self.assertFalse(self.applied(database, 'evil'))

    @unittest.skipUnless(os.name == 'posix', 'Unix links')
    def test_racing_links_never_apply_an_outside_migration(self):
        """The reproduction of D-1785 under a real race: before the fix, a listing and reads by path after a
        resolve() check, some runs applied the outside migration."""
        import threading
        with tempfile.TemporaryDirectory() as r, tempfile.TemporaryDirectory() as o:
            root, outside = Path(os.path.realpath(r)), Path(os.path.realpath(o))
            migrations, real = root / 'migrations', root / 'migrations.real'
            migrations.mkdir()
            (migrations / '0001_tables.sql').write_text('CREATE TABLE good(x)', encoding='utf-8', newline='')
            (outside / '0001_tables.sql').write_text('CREATE TABLE evil(x)', encoding='utf-8', newline='')
            stop = threading.Event()

            def race():
                while not stop.is_set():
                    try:
                        os.rename(migrations, real)
                    except OSError:
                        continue
                    for step in (lambda: os.symlink(outside, migrations), lambda: os.unlink(migrations),
                                 lambda: os.rename(real, migrations)):
                        try: step()
                        except OSError: pass
            racer = threading.Thread(target=race)
            racer.start()
            evil = 0
            try:
                for i in range(400):
                    database = data.open(str(root / f'db{i}'))
                    try:
                        database.migrate(str(migrations))
                    except data.DataError:
                        pass
                    evil += self.applied(database, 'evil')
            finally:
                stop.set()
                racer.join(timeout=30)
            self.assertEqual(evil, 0, 'an outside migration was applied')
