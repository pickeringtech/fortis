"""D-1544 to D-1547: source commands refuse ambiguous and nonregular operands."""
import contextlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from support import ROOT
import hostcmd


@unittest.skipUnless(os.name == "posix", "POSIX source operands: /dev/stdin, devices, FIFOs and Unix sockets (X-1241)")
class SourceOperands(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.command = runpy.run_path(str(ROOT / 'bin/fortis'))

    def test_effects_ambiguous_path_has_one_record_in_both_formats(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'real/sub').mkdir(parents=True)
            (base / 'alias').mkdir()
            (base / 'alias/link').symlink_to(base / 'real/sub', target_is_directory=True)
            for folder in ('real', 'alias'):
                (base / folder / 'main.ft').write_text('func main() {}\n', encoding='utf-8', newline='')
            path = str(base / 'alias/link/../main.ft')
            expected = self.command['path_refusal'](path)
            for as_json in (False, True):
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    self.assertEqual(self.command['effects']([path], as_json), 1)
                if as_json:
                    self.assertEqual([json.loads(x) for x in out.getvalue().splitlines()], [expected])
                else:
                    self.assertEqual(out.getvalue(), self.command['render'](expected) + '\n')

    def test_nonregular_inputs_refused_before_warning_or_effect_analysis(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for kind in ('null', 'zero', 'directory'):
                path = base / (kind + '.ft')
                if kind == 'directory':
                    path.mkdir()
                else:
                    path.symlink_to('/dev/' + kind)
                for cmd in ('check', 'run', 'test', 'effects'):
                    with self.subTest(kind=kind, command=cmd):
                        out = io.StringIO()
                        with patch.dict(self.command['main'].__globals__,
                                        warning_records=lambda *_: self.fail('warning analysis read input'),
                                        effect_rows=lambda *_: self.fail('effect analysis read input')), \
                             contextlib.redirect_stdout(out):
                            status = self.command['main']([cmd, str(path), '--format', 'json'])
                        self.assertEqual(status, 1)
                        records = [json.loads(x) for x in out.getvalue().splitlines()]
                        self.assertEqual(records, [self.command['source_refusal'](str(path))])
                        self.assertEqual(records[0]['message'], 'cannot read source: not a regular file')

    def test_stdin_device_is_refused_before_reading(self):
        expected = {'class': 'Names and modules', 'code': 'E-NAM-001', 'column': 1,
                    'fields': {'candidates': [], 'name': ''}, 'file': '/dev/stdin', 'line': 1,
                    'message': 'cannot read source: not a regular file', 'rule': 'LANG-04-01',
                    'severity': 'error', 'status': 'violated'}
        for command in ('check', 'test', 'run'):
            for kind in ('device',):
                with self.subTest(command=command, kind=kind), open('/dev/zero', 'rb') as device:
                    process = subprocess.Popen([str(ROOT / 'bin/fortis'), command, '/dev/stdin',
                                                '--format', 'json'],
                                               stdin=subprocess.PIPE if kind == 'pipe' else device,
                                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8')
                    pipe, process.stdin = process.stdin, None
                    try:
                        # Hold the empty pipe open; attempting to read must hit this deadline.
                        out, err = process.communicate(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.communicate(timeout=5)
                        self.fail('stdin was read before the nonregular-source refusal')
                    finally:
                        if pipe is not None:
                            pipe.close()
                    self.assertEqual(process.returncode, 1)
                    self.assertEqual(err, '')
                    self.assertEqual([json.loads(line) for line in out.splitlines()], [expected])

    def test_piped_source_is_retained_for_check_tests_and_warnings(self):
        cases = [(['check'], 'func main() {}\n', 0, ''),
                 (['check', '--lint-level', 'strict'], 'func main() { missing() }\n', 1, 'missing'),
                 (['test'], 'test "fails" { expect false }\n', 1, '"failed": 1'),
                 (['run'], 'import fortis.host { Console }\nfunc main(console: Console) { console.print("retained") }\n', 0, 'retained')]
        for args, source, status, output in cases:
            with self.subTest(args=args):
                # These positive commands run the full checker or interpreter. Under the parallel unit
                # runner, ten seconds can expire during ordinary startup (D-1626), and a loaded machine needs
                # more than a minute (D-1777); the refused-device test above keeps its short deadline to detect
                # an attempted read.
                result = subprocess.run([str(ROOT / 'bin/fortis'), *args, '/dev/stdin', '--format', 'json'],
                                        input=source, text=True, capture_output=True, timeout=120, encoding='utf-8')
                self.assertEqual(result.returncode, status, result)
                self.assertIn(output, result.stdout)

    def test_pipe_limit_and_read_once_cache(self):
        read = self.command['read_source']
        limit = self.command['MAX_STREAM_SOURCE_BYTES']
        for size in (limit, limit + 1):
            with self.subTest(size=size), tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / 'source.ft'
                path.write_bytes(b' ' * size)
                # Exercise the stream branch without a producer; the byte boundary is independent of decoding.
                import stat
                fake = type('Stat', (), {'st_mode': stat.S_IFIFO})()
                with patch('os.stat', return_value=fake):
                    if size == limit:
                        self.assertEqual(len(read(str(path))), limit)
                        self.assertEqual(read(str(path)), ' ' * limit)
                    else:
                        with self.assertRaisesRegex(self.command['SourceReadError'], 'too large'):
                            read(str(path))
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'source.ft'
            path.write_text('first', encoding='utf-8', newline='')
            self.assertEqual(read(str(path)), 'first')
            path.write_text('second', encoding='utf-8', newline='')
            self.assertEqual(read(str(path)), 'first')

    def test_oversize_pipe_is_a_source_record(self):
        result = subprocess.run([str(ROOT / 'bin/fortis'), 'check', '/dev/stdin', '--format', 'json'],
                                input=b' ' * (16 * 1024 * 1024 + 1), capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 1, result)
        record = json.loads(result.stdout)
        self.assertEqual(record['code'], 'E-NAM-001')
        self.assertEqual(record['message'], 'cannot read source: source is too large (limit 16777216 bytes)')

    def test_fifo_and_linked_fifo_on_both_frontends(self):
        binaries = [ROOT / 'bin/fortis', ROOT / 'compiler/target/release/fortisc']
        for binary in binaries:
            if not binary.exists():
                continue
            for linked in (False, True):
                with self.subTest(binary=binary, linked=linked), tempfile.TemporaryDirectory() as tmp:
                    pipe = Path(tmp) / 'pipe.ft'
                    os.mkfifo(pipe)
                    source = Path(tmp) / 'link.ft' if linked else pipe
                    if linked:
                        source.symlink_to(pipe)
                    writer = subprocess.Popen([*hostcmd.deadline('10s'), 'python3', '-c',
                        'import sys; open(sys.argv[1], "w").write("func main() {}\\n")', str(pipe)],
                        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                    hostcmd.watch(writer, 10)
                    try:
                        result = subprocess.run([str(binary), 'check', str(source), '--format', 'json'],
                                                capture_output=True, timeout=60)
                        self.assertEqual(result.returncode, 0, result)
                        writer.communicate(timeout=60)
                        self.assertEqual(writer.returncode, 0)
                    finally:
                        if writer.poll() is None:
                            writer.kill()
                            writer.communicate(timeout=5)

    def test_socket_terminal_and_block_kind_are_refused(self):
        import stat
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'socket.ft'
            # The gate's private TMPDIR can exceed AF_UNIX's path limit. Bind relative to it in a child.
            subprocess.run(['python3', '-c', "import socket; socket.socket(socket.AF_UNIX).bind('socket.ft')"],
                           cwd=tmp, check=True, capture_output=True, timeout=5)
            self.assertEqual(self.command['source_refusal'](str(path))['code'], 'E-NAM-001')
            with self.assertRaises(self.command['SourceReadError']):
                self.command['read_source'](str(path))
        for kind in (stat.S_IFCHR, stat.S_IFBLK, stat.S_IFSOCK, stat.S_IFDIR):
            fake = type('Stat', (), {'st_mode': kind})()
            with patch('os.stat', return_value=fake), patch('builtins.open', side_effect=AssertionError('read refused kind')):
                self.assertEqual(self.command['source_refusal']('device.ft')['code'], 'E-NAM-001')
                with self.assertRaises(self.command['SourceReadError']):
                    self.command['read_source']('device.ft')

    def test_source_guard_accepts_regular_file_and_package_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'main.ft').write_text('func main() {}\n', encoding='utf-8', newline='')
            for path in (base, base / 'main.ft', base / 'missing.ft'):
                self.assertIsNone(self.command['source_refusal'](str(path)))

    def test_round_three_harness_record_selftests(self):
        for name in ('round3_check.py', 'round3_walk_check.py'):
            harness = runpy.run_path(str(ROOT / 'conformance/lock' / name))
            harness['self_test']()

    def test_walk_fifo_snapshots_and_broken_readers(self):
        harness = runpy.run_path(str(ROOT / 'conformance/lock/round3_walk_check.py'))
        run = harness['run_snapshot']
        source = 'func main() {}\ntest "snapshot" { expect true }\n'
        reader = ('import pathlib,sys; p=pathlib.Path(sys.argv[1]); '
                  f'source=p.read_text(); assert source == {source!r}; ')
        for linked in (False, True):
            with tempfile.TemporaryDirectory() as tmp:
                path = Path(tmp) / 'source.ft'
                # A correct reader consumes exactly one snapshot. A second read or a regular-only rule must fail.
                run(['python3', '-c', reader, str(path)], path, linked=linked)
                with self.assertRaises(AssertionError):
                    run(['python3', '-c', reader + 'p.read_text()', str(path)], path, linked=linked)
                with self.assertRaises(AssertionError):
                    run(['python3', '-c', 'import pathlib,sys; assert pathlib.Path(sys.argv[1]).is_file()',
                         str(path)], path, linked=linked)
