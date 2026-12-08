"""Data intrinsics through the interpreter's real registry, including cleanup reporting."""
import json
from pathlib import Path
import tempfile
import unittest
from support import ROOT
from interpreter import intrinsics as i, data
from interpreter.values import Capability, Failure, ListVal, VOID

class Reporter:
    def __init__(self): self.reports = []
    def emit_report(self, failure, where): self.reports.append((failure, where))

class Adapters(unittest.TestCase):
    def test_declared_failure_metadata_is_available(self):
        from interpreter.eval import Interpreter
        runtime = Interpreter('func main() {}')
        for name, code in [('Busy','busy'), ('Conflict','conflict'), ('Unavailable','unavailable'), ('BadRow','bad_row')]:
            error = runtime.errors[name]
            self.assertEqual(error.code, 'data.' + code)
            self.assertEqual(error.identity, '')
            self.assertEqual(error.payload, ['column','message'] if name == 'BadRow' else ['message'])
            self.assertEqual(error.message, '${column}: ${message}' if name == 'BadRow' else '${message}')

    def test_generated_private_calls_resolve_to_the_runtime_registry(self):
        from interpreter.eval import Interpreter, ModuleRef, BoundMember, TypeRefVal
        runtime = Interpreter('func main() {}')
        for operation in ('execute', 'query'):
            for member in (runtime.module_member(ModuleRef('fortis.data'), operation),
                           runtime.library_name('data', operation)):
                self.assertIsInstance(member, BoundMember)
                self.assertIsInstance(member.receiver, TypeRefVal)
                self.assertEqual(member.member, 'fortis.data.' + operation)
                self.assertIn(member.member, i.FUNCS)

    def test_declared_connection_without_host_handle_is_unavailable(self):
        for operation in ('execute', 'query'):
            result = i.FUNCS['fortis.data.' + operation](None, [object(), 'SELECT 1', ListVal([])])
            self.assertIsInstance(result, Failure)
            self.assertEqual(result.code, 'data.unavailable')
            self.assertEqual(result.payload, {'message': 'connection has no database adapter'})

    def test_values_through_registry(self):
        rows = json.loads((Path(ROOT) / 'tests/cases/data/values.json').read_text(encoding='utf-8'))
        for row in rows:
            v, expected = row['input'], row['expect']
            if 'scenario' in v: continue
            with self.subTest(row['name']), tempfile.TemporaryDirectory() as root:
                files = Capability('fileSystem', state={'root': root})
                database = i.ASSOC['Sqlite', 'open'](Reporter(), [files, 'values.db'])
                db = i.METHODS['Database', 'connect'](None, database, [])
                def execute(sql, params=()):
                    return i.FUNCS['fortis.data.execute'](None, [db, sql, ListVal(list(params))])
                self.assertEqual(execute('CREATE TABLE items(value ' + v['storage'] + ') STRICT'), 0)
                sql = '/*fortis.data ' + json.dumps({'params':[v['type']]}) + '*/ INSERT INTO items VALUES (?)'
                result = execute(sql, [v['value']])
                if 'error' in expected:
                    self.assertIsInstance(result, Failure)
                    self.assertEqual(result.code, 'data.bad_row')
                    self.assertEqual(set(result.payload), {'column','message'})
                    self.assertEqual(result.payload, {'column':expected['column'],'message':expected['message']})
                else:
                    self.assertEqual(result, 1)
                    sql = '/*fortis.data ' + json.dumps({'columns':[v['type']]}) + '*/ SELECT value FROM items'
                    result = i.FUNCS['fortis.data.query'](None, [db, sql, ListVal([])])
                    self.assertEqual(result.items, ['{"value":' + expected['value'] + '}'])
                if 'codec_message' in expected:
                    from interpreter import codec
                    with self.assertRaises(codec.Invalid) as caught:
                        codec.from_text(('int', -128, 127), v['value'], None)
                    self.assertEqual(caught.exception.code, 'codec.invalid')
                    self.assertEqual(caught.exception.detail, expected['codec_message'])
                db.close()

    def test_path_and_cleanup(self):
        with tempfile.TemporaryDirectory() as root:
            files = Capability('fileSystem', state={'root': root})
            reporter = Reporter()
            for path in [':memory:', '../escape.db', '/absolute.db', '', '\0']:
                f = i.ASSOC['Sqlite','open'](reporter, [files,path])
                code, field = ('fs.outside_root', 'path') if path.startswith(('../','/')) else ('path.invalid', 'text')
                self.assertEqual((f.code, f.payload), (code, {field:path}))
            db = i.ASSOC['Sqlite','open'](reporter, [files,'a.db']).connect()
            tx = db.begin()
            import sqlite3
            db._conn.set_authorizer(lambda action, op, *rest: sqlite3.SQLITE_DENY if action == sqlite3.SQLITE_TRANSACTION and op == 'ROLLBACK' else sqlite3.SQLITE_OK)
            self.assertIs(i.METHODS['Tx','abandon'](reporter, tx, []), VOID)
            self.assertEqual(len(reporter.reports), 1)
            self.assertEqual(reporter.reports[0][1], 'cleanup')
            self.assertEqual(reporter.reports[0][0].code, 'data.unavailable')
            db.close()

    def test_transaction_outlives_its_connection_owner_and_failure_unwind_removes_row(self):
        from interpreter.eval import Interpreter
        with tempfile.TemporaryDirectory() as root:
            database = data.open(str(Path(root) / 'a.db'))
            db = database.connect()
            db.execute('CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT', [])
            tx = db.begin()
            tx.execute('INSERT INTO items VALUES (1)', [])
            db.close()  # the Tx keeps its connection alive after the Db owner's scope ends
            tx.commit()
            db = database.connect()
            tx = db.begin()
            tx.execute('INSERT INTO items VALUES (2)', [])
            reporter = Reporter()
            try:
                try: raise data.DataError('Conflict', 'primary')
                finally: Interpreter.destroy(reporter, tx)
            except data.DataError as primary:
                self.assertEqual(primary.detail, 'primary')
            self.assertEqual(db.query('SELECT id FROM items', []), ['{"id":1}'])
            db.close()

    def test_statement_failure_payloads(self):
        for row in json.loads((Path(ROOT) / 'tests/cases/data/values.json').read_text(encoding='utf-8')):
            v, expected = row['input'], row['expect']
            if v.get('scenario') != 'statement_failure': continue
            with self.subTest(row['name']), tempfile.TemporaryDirectory() as root:
                files = Capability('fileSystem', state={'root':root})
                database = i.ASSOC['Sqlite','open'](Reporter(), [files,'failure.db'])
                db = i.METHODS['Database','connect'](None, database, [])
                for sql in v['setup']:
                    self.assertNotIsInstance(i.FUNCS['fortis.data.execute'](None,[db,sql,ListVal([])]), Failure)
                f = i.FUNCS['fortis.data.'+v['operation']](None,[db,v['statement'],ListVal([])])
                code = 'data.bad_row' if expected['error'] == 'BadRow' else 'data.unavailable'
                self.assertEqual(f.code, code)
                self.assertEqual(set(f.payload), {'column','message'} if code == 'data.bad_row' else {'message'})
                self.assertEqual(f.payload, {'column':expected['column'],'message':expected['message']} if code == 'data.bad_row' else {'message':expected['message']})
                db.close()

    def test_open_failures_and_symlink_preserve_filesystem_failure(self):
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as outside:
            files = Capability('fileSystem', state={'root':root})
            Path(root,'escape').symlink_to(outside, target_is_directory=True)
            f = i.ASSOC['Sqlite','open'](Reporter(), [files,'escape/data.db'])
            _, expected = i._fs_resolve(files,i.PathVal('escape/data.db'))
            self.assertEqual((f.code,f.payload),(expected.code,expected.payload))
            Path(root,'invalid.db').write_text('not a database', encoding='utf-8', newline='')
            for path in ['.','invalid.db']:
                f = i.ASSOC['Sqlite','open'](Reporter(),[files,path])
                self.assertEqual(f.code,'data.unavailable')
                self.assertEqual(f.payload,{'message':'unable to open database file' if path == '.' else 'file is not a database'})

    def test_real_sqlite_nomem_is_unavailable(self):
        # SQLite's hard heap limit is process-wide: never set it in the test worker.
        import subprocess
        import sys
        source = r"""
import sys, tempfile
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from interpreter import data, intrinsics
with tempfile.TemporaryDirectory() as root:
    db = data.open(str(Path(root) / 'nomem.db')).connect()
    try: db._conn.execute('PRAGMA hard_heap_limit=1')
    except MemoryError: pass
    result = intrinsics.data_call(None, lambda:db.query('SELECT hex(zeroblob(1000000)) AS value', []))
    assert result.code == 'data.unavailable', result
    assert result.payload == {'message':'out of memory'}, result.payload
"""
        result = subprocess.run([sys.executable, '-I', '-c', source, str(ROOT)], capture_output=True, text=True, timeout=30, encoding='utf-8')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
