"""D-285: manifest refusals have one record and status, including command entry points."""
import contextlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest
from support import ROOT, table_tests
import project, resolve


def write_manifest(folder, data):
    path = Path(folder) / 'project.yaml'
    if isinstance(data, str):
        path.write_text(data, encoding='utf-8', newline='')
    elif data is not None:
        path.write_bytes(bytes(data['bytes']) if 'bytes' in data else (data['repeat'] * data['count']).encode())
    return path


def shown_path(path):
    return (path.relative_to(ROOT) if path.is_relative_to(ROOT) else path).as_posix()   # as a record names it (D-2200)


def expected(expect, path):
    return json.loads(json.dumps(expect).replace('{manifest}', shown_path(path)))


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        path = write_manifest(folder, data['manifest'])
        with test.assertRaises(project.ManifestError) as raised:
            project.read_manifest(str(path))
        record = resolve.manifest_record(raised.exception, str(path))
        test.assertEqual(record, expected(expect, path))


class PackageLoad(unittest.TestCase): pass
table_tests(PackageLoad, 'diagnostics/package_load.json', check)


class PackageLoadCommands(unittest.TestCase):
    def test_successful_module_check_keeps_its_text_acknowledgement(self):
        from unittest.mock import patch
        command = runpy.run_path(str(ROOT / 'bin/fortis'))['package_file']
        out = io.StringIO()
        with patch.dict(command.__globals__, _package_file_records=lambda *_: []), \
             contextlib.redirect_stdout(out):
            self.assertEqual(command('/package', '/package/src/main.ft', False), 0)
        self.assertEqual(out.getvalue(), '/package/src/main.ft: no findings\n')

    def test_check_run_test_and_strict_share_manifest_refusal(self):
        command = runpy.run_path(str(ROOT / 'bin/fortis'))['main']
        with tempfile.TemporaryDirectory() as folder:
            path = write_manifest(folder, 'name: acme.bad\nversion: 1.0.0\npolicy: strict\n')
            (Path(folder) / 'src').mkdir()
            module = Path(folder) / 'src/main.ft'
            module.write_text('func main() {}\n', encoding='utf-8', newline='')
            reference = None
            for target in [folder, str(module)]:
                for cmd, flags in [('check', []), ('check', ['--lint-level', 'strict']), ('run', []), ('test', [])]:
                    out, err = io.StringIO(), io.StringIO()
                    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                        status = command([cmd, '--format', 'json', target] + flags)
                    test_result = (status, out.getvalue(), err.getvalue())
                    self.assertEqual(status, 1, test_result)
                    # `run` writes the refusal where it writes its records, on standard error (D-2311)
                    written, quiet = (err, out) if cmd == 'run' else (out, err)
                    records = [json.loads(line) for line in written.getvalue().splitlines() if line.startswith('{')]
                    self.assertEqual(len(records), 1, test_result)
                    self.assertFalse([line for line in quiet.getvalue().splitlines() if line.startswith('{')], test_result)
                    self.assertEqual(records[0]['file'], shown_path(path))
                    if reference is None:
                        reference = records
                    self.assertEqual(records, reference)
