"""D-1482/D-1487: package walks reject special entries before reading them."""
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from support import ROOT
import package_lock
import project
import resolve


@unittest.skipUnless(os.name == "posix", "POSIX special entries: device links, FIFOs and mode bits (X-1241)")
class PackageWalk(unittest.TestCase):
    def test_special_files_are_refused_before_open(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            for kind in ('null', 'zero', 'fifo'):
                with self.subTest(kind=kind):
                    entry = p / 'special'
                    if kind == 'fifo':
                        os.mkfifo(entry)
                    else:
                        entry.symlink_to('/dev/' + kind)
                    try:
                        with patch('builtins.open', side_effect=AssertionError('special entry was opened')):
                            with self.assertRaisesRegex(project.ManifestError, 'cannot read package entry'):
                                project.package_files(p)
                    finally:
                        entry.unlink()

    def test_a_pipe_in_a_files_place_is_refused_and_never_waited_for(self):
        """The second review of X-1366: what the walk took for a file may be a pipe by the time it is opened, and an open that
        waited for the pipe's other end hung the command. fortis-names' package_pins.rs is the same for Rust."""
        import subprocess
        import sys
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            os.mkfifo(base / 'pipe')
            (base / 'file').write_bytes(b'text')
            (base / 'link').symlink_to('file')
            code = ("import sys; sys.path.insert(0, sys.argv[1]); import project\n"
                    "try: project.open_regular(sys.argv[2])\nexcept OSError as e: print('refused')")
            done = subprocess.run([sys.executable, '-I', '-c', code, str(ROOT / 'conformance' / 'tools'), str(base / 'pipe')],
                                  capture_output=True, encoding='utf-8', timeout=30)
            self.assertEqual(done.stdout, 'refused\n', done.stderr)
            for special in ('/dev/null', str(base)):
                with self.assertRaises(OSError):
                    project.open_regular(special)
            for name in ('file', 'link'):
                with project.open_regular(base / name) as stream:
                    self.assertEqual(stream.read(), b'text')

    def test_manifest_is_regular_before_reading(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'project.yaml'
            path.symlink_to('/dev/null')
            with patch('builtins.open', side_effect=AssertionError('special manifest was opened')):
                with self.assertRaisesRegex(project.ManifestError, 'cannot read package entry'):
                    project.read_manifest(str(path))

    def test_lock_is_regular_before_reading(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'fortis.lock').symlink_to('/dev/null')
            with patch.object(Path, 'read_bytes', side_effect=AssertionError('special lock was opened')):
                records = package_lock.load_records(base, base, 'packages')
            self.assertEqual([r['code'] for r in records], ['E-NAM-020'])

    def test_lock_writer_refuses_special_destination(self):
        import contextlib
        import io
        import json
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))['lock_command']
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            (base / 'fortis.lock').symlink_to('/dev/null')
            output = io.StringIO()
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(command([tmp], True), 1)
            self.assertEqual([json.loads(line)['code'] for line in output.getvalue().splitlines()], ['E-NAM-020'])

    def test_root_and_dependency_walk_failures(self):
        for dependency in (False, True):
            for kind in ('loop', 'file', 'directory', 'null'):
                with self.subTest(dependency=dependency, kind=kind), tempfile.TemporaryDirectory() as tmp:
                    base = Path(tmp)
                    root, dep = base / 'app', base / 'dep'
                    root.mkdir(); dep.mkdir()
                    (root / 'project.yaml').write_text('name: app\nversion: 1\ndependencies:\n  dep: "1"\n', encoding='utf-8', newline='')
                    (dep / 'project.yaml').write_text('name: dep\nversion: 1\n', encoding='utf-8', newline='')
                    owner = dep if dependency else root
                    entry = owner / 'bad'
                    if kind == 'loop':
                        entry.symlink_to('bad')
                    elif kind == 'null':
                        entry.symlink_to('/dev/null')
                    elif kind == 'directory':
                        entry.mkdir(); entry.chmod(0)
                    else:
                        entry.write_text('value', encoding='utf-8', newline=''); entry.chmod(0)
                    try:
                        if kind in ('file', 'directory') and os.geteuid() == 0:
                            continue  # Root bypasses POSIX mode permissions.
                        for action in (lambda: project.package_files(owner),
                                       lambda: resolve.load_graph(root, base),
                                       lambda: package_lock.Lock.compute(root, base)):
                            with self.assertRaisesRegex(project.ManifestError, str(owner / 'project.yaml')):
                                action()
                    finally:
                        if kind in ('file', 'directory'):
                            entry.chmod(0o700)
