"""X-1226, X-1297: every command reads a user's file through the one judgement `check` gives it, and refuses what it
refuses with `check`'s first record: the reference's `check` and `effects` here (the production commands in
fortisc/tests/command_reading.rs). The judgement's first finding is the first in source order, and a correction inside
a string's hole is given only when the whole file holds it (X-1298) (tests/cases/syntax/command_reading.json)."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from support import ROOT, table_tests


def first_record(command, path):
    result = subprocess.run([sys.executable, '-I', str(ROOT / 'bin/fortis'), command, path, '--format', 'json'],
                            capture_output=True, text=True, timeout=120, encoding='utf-8')
    records = [json.loads(line) for line in (result.stdout + '\n' + result.stderr).splitlines() if line.startswith('{')]
    record = next((r for r in records if r.get('code')), None)
    shown = None if record is None else {'code': record['code'], 'line': record['line'], 'column': record['column'],
                                         'correction': bool(record.get('correction'))}
    return shown, result.returncode


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        path = str(Path(folder) / 'probe.ft')
        Path(path).write_bytes(data['source'].encode('utf-8'))
        for command in ('check', 'effects'):
            record, status = first_record(command, path)
            test.assertEqual(record, expect['check'], command)
            test.assertEqual(status, 0 if expect['check'] is None else 1, command)


class CommandReading(unittest.TestCase):
    pass


table_tests(CommandReading, 'syntax/command_reading.json', check)


class SourceReadWording(unittest.TestCase):
    """X-1298: a source that is not UTF-8, or cannot be read, is worded by its place or its kind, as fortisc words it,
    never in the host's own text."""

    def test_not_utf8_names_its_place(self):
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))
        with tempfile.TemporaryDirectory() as folder:
            path = str(Path(folder) / 'bad.ft')
            Path(path).write_bytes(b'func main() {\n  let a = 1\xff\n}\n')
            with self.assertRaises(command['SourceReadError']) as raised:
                command['read_source'](path)
            self.assertEqual(raised.exception.record['message'], 'cannot read source: not UTF-8 at line 2, column 12')

    def test_read_failures_are_worded_by_kind(self):
        import runpy
        words = runpy.run_path(str(ROOT / 'bin/fortis'))['read_error_text']
        self.assertEqual(words(FileNotFoundError()), 'no such file')
        self.assertEqual(words(PermissionError()), 'permission denied')
        self.assertEqual(words(InterruptedError()), 'the file cannot be read')


class LockfileReading(unittest.TestCase):
    """X-1297, D-2039: the reference's `effects` is not stopped by a lockfile's pins, and is stopped by a lockfile whose
    text cannot be read; `check` verifies the pins all the same."""

    def run_command(self, command, path):
        result = subprocess.run([sys.executable, '-I', str(ROOT / 'bin/fortis'), command, path, '--format', 'json'],
                                capture_output=True, text=True, timeout=120, encoding='utf-8')
        return result.returncode, result.stdout + result.stderr

    def test_pins_stop_no_reading_and_text_stops_every_one(self):
        lock = 'schema: fortis.lock/v1\nroot: shop@1.0.0\n{}compiler: c\nstdlib: s\nrust: r\npackages:\n'
        for repeated in (False, True):
            with tempfile.TemporaryDirectory() as folder:
                directory = Path(folder)
                (directory / 'src').mkdir()
                (directory / 'project.yaml').write_text('name: shop\nversion: 1.0.0\nentry: main\n', encoding='utf-8', newline='')
                (directory / 'src' / 'main.ft').write_text('func main() {\n}\n', encoding='utf-8', newline='')
                (directory / 'fortis.lock').write_text(lock.format('root: shop@1.0.0\n' if repeated else ''), encoding='utf-8', newline='')
                for target in (str(directory), str(directory / 'src' / 'main.ft')):
                    status, out = self.run_command('effects', target)
                    self.assertEqual((status, 'E-NAM-02' in out), (1, True) if repeated else (0, False), out)
                status, out = self.run_command('check', str(directory))
                self.assertEqual(status, 1)
                self.assertIn('the lockfile cannot be read' if repeated else 'E-NAM-021', out)


class ReadFailureFormat(unittest.TestCase):
    """X-1296, D-2040: a read failure before a run is written in the format `--format` names."""

    def test_format_text_is_kept(self):
        with tempfile.TemporaryDirectory() as folder:
            path = str(Path(folder) / 'bad.ft')
            Path(path).write_bytes(b'func main() {\n  let a = 1\xff\n}\n')
            for wanted, json_line in (('text', False), ('json', True)):
                result = subprocess.run([sys.executable, '-I', str(ROOT / 'bin/fortis'), 'run', path, '--format', wanted],
                                        capture_output=True, text=True, timeout=120, encoding='utf-8')
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout.startswith('{'), json_line, result.stdout)
                self.assertIn('not UTF-8 at line 2, column 12', result.stdout)
