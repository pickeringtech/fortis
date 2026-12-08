"""D-1305, X-1238: a link another process swaps in after `_fs_resolve` checked a path is refused by the open, never
followed, as in fortis-runtime (the shared table `testing/confinement_races.json`); D-1298: a run removes the
development root it made."""
import support
import os
import threading
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch
from interpreter import intrinsics as host
from interpreter.values import Capability, Failure, FortisError


def swap(root: Path, outside: Path, data: dict):
    entry, target = root / data['entry'], outside / data['target']
    if entry.is_dir() and not entry.is_symlink():
        entry.rename(entry.with_suffix('.moved'))
    elif entry.exists():
        entry.unlink()
    entry.symlink_to(target, target_is_directory=target.is_dir())     # Windows makes a directory link for one


def outcome(call):
    try:
        return 'ok', call()
    except host._Refused as refused:
        return {'fs.outside_root': 'outside', 'fs.not_found': 'not_found', 'fs.not_a_file': 'not_a_file'}[refused.code], None


def plant(at: Path, kind: str):
    """A named pipe at `at` (D-2103): `fifo` with nobody at its other end, `fifo_open` held open by a peer, whose
    descriptor is returned. Windows has no named pipe in a file system, so those rows do not apply there."""
    os.mkfifo(at)
    # O_RDWR on a pipe opens at once (Linux, macOS), as its reader and its writer
    return os.open(at, os.O_RDWR | os.O_NONBLOCK) if kind == 'fifo_open' else None


def bounded(call):
    """The operation, run on its own thread: an open that blocks fails the row instead of hanging the tests."""
    box = {}

    def run():
        try:
            box['value'] = call()
        except BaseException as e:
            box['error'] = e
    worker = threading.Thread(target=run, daemon=True)
    worker.start()
    worker.join(timeout=20)
    if worker.is_alive():
        raise AssertionError('the open blocked (D-2103)')
    if 'error' in box:
        raise box['error']
    return box['value']


def check(self, data, expected):
    if 'plant' in data and not hasattr(os, 'mkfifo'):
        return
    with TemporaryDirectory() as root_dir, TemporaryDirectory() as outside_dir:
        r, outside = Path(os.path.realpath(root_dir)), Path(os.path.realpath(outside_dir))
        (r / 'sub').mkdir()
        (r / 'sub' / 'data').write_text('inside', encoding='utf-8', newline='')
        (r / 'inside').symlink_to(r / 'sub', target_is_directory=True)
        (outside / 'keep').write_text('keep', encoding='utf-8', newline='')
        (outside / 'data').write_text('secret', encoding='utf-8', newline='')
        peer = plant(r / 'sub' / 'pipe', data['plant']) if 'plant' in data else None
        try:
            run_row(self, data, expected, r, outside)
        finally:
            if peer is not None:
                os.close(peer)


def run_row(self, data, expected, r, outside):
    root = str(r / data['root']) if 'root' in data else str(r)
    before = data.get('when') == 'before'
    if 'swap' in data and before:
        swap(r, outside, data['swap'])
    resolved, err = host._fs_resolve(Capability('fileSystem', state={'root': root}), host.PathVal(data['path']))
    if 'swap' in data and not before:
        self.assertIsNone(err, 'the check passes before the swap')
        swap(r, outside, data['swap'])
    if err is not None:
        got = 'outside'
    elif data['op'] == 'write':
        got, fd = outcome(lambda: bounded(lambda: host._fs_open_write(resolved)))
        if fd is not None:
            with open(fd, 'w', encoding='utf-8', newline='') as handle: handle.write('PWNED')
            self.assertTrue(resolved.startswith(str(r)) and Path(resolved).read_text(encoding='utf-8') == 'PWNED')
    elif data['op'] == 'read':
        got, fd = outcome(lambda: bounded(lambda: host._fs_open_read(resolved)))
        if fd is not None:
            with open(fd, encoding='utf-8') as handle: self.assertEqual(handle.read(), 'inside')
    else:
        got, _ = outcome(lambda: bounded(lambda: host._fs_make(root, resolved)))
        if got == 'ok':
            self.assertTrue(resolved.startswith(str(r)) and os.path.isdir(resolved) and not os.path.islink(resolved))
    self.assertEqual(got, expected['result'])
    self.assertEqual(sorted(os.listdir(outside)), ['data', 'keep'], 'nothing was made outside the root')
    self.assertEqual((outside / 'data').read_text(encoding='utf-8'), 'secret')
    self.assertEqual((outside / 'keep').read_text(encoding='utf-8'), 'keep')


class ConfinementRaces(unittest.TestCase):
    def test_racing_links_never_reach_outside(self):
        """The reproduction of D-1305 under a real race: a thread swaps a link in and out of the written path, and a
        directory of the path for a link to the outside, while the operations run; nothing lands outside."""
        with TemporaryDirectory() as root_dir, TemporaryDirectory() as outside_dir:
            r, outside = Path(os.path.realpath(root_dir)), Path(os.path.realpath(outside_dir))
            (r / 'sub').mkdir()
            (r / 'dir').mkdir()
            # the race needs links: where they cannot be made (Windows without the privilege) this fails, not passes
            (outside / 'probe').symlink_to(outside, target_is_directory=True)
            (outside / 'probe').unlink()
            cap = Capability('fileSystem', state={'root': str(r)})
            stop = threading.Event()

            def race():
                while not stop.is_set():
                    for step in (lambda: os.symlink(outside / 'pwn', r / 'sub' / 'new.tmp'),
                                 lambda: os.replace(r / 'sub' / 'new.tmp', r / 'sub' / 'new'),
                                 lambda: os.unlink(r / 'sub' / 'new'),
                                 lambda: os.rename(r / 'dir', r / 'dir.real'),
                                 lambda: os.symlink(outside, r / 'dir', target_is_directory=True),
                                 lambda: os.unlink(r / 'dir'),
                                 lambda: os.rename(r / 'dir.real', r / 'dir')):
                        try: step()
                        except OSError: pass

            racer = threading.Thread(target=race)
            racer.start()
            try:
                for _ in range(400):
                    for path in ('sub/new', 'dir/new'):
                        result = host.fs_write_all(None, cap, [host.PathVal(path), 'PWNED'])
                        self.assertTrue(result is host.VOID or isinstance(result, Failure))
                    sub = host.fs_subtree(None, cap, [host.PathVal('dir/made')])
                    self.assertTrue(sub.state.get('root') is None or sub.state['root'].startswith(str(r)))
            finally:
                stop.set()
                racer.join(timeout=30)
            self.assertEqual(os.listdir(outside), [], 'written outside the root')

    def test_a_root_that_no_longer_resolves_to_itself_confines_nothing(self):
        with TemporaryDirectory() as root_dir:
            r = Path(os.path.realpath(root_dir))
            (r / 'again').symlink_to(r, target_is_directory=True)
            linked = Capability('fileSystem', state={'root': str(r / 'again')})
            self.assertEqual(host.fs_write_all(None, linked, [host.PathVal('x'), 'x']).code, 'fs.outside_root')
            self.assertIs(host.fs_write_all(None, Capability('fileSystem', state={'root': str(r)}), [host.PathVal('x'), 'x']), host.VOID)

    def test_a_host_without_handle_relative_opens_refuses_loudly(self):
        with TemporaryDirectory() as root_dir, patch.object(host, '_fs_nofollow', return_value=False):
            cap = Capability('fileSystem', state={'root': os.path.realpath(root_dir)})
            for call in (lambda: host.fs_write_all(None, cap, [host.PathVal('x'), 'x']),
                         lambda: host.fs_read_text(None, cap, [host.PathVal('x')]),
                         lambda: host.fs_subtree(None, cap, [host.PathVal('x')])):
                with self.assertRaisesRegex(FortisError, 'D-1783'):
                    call()
            self.assertEqual(os.listdir(root_dir), [])

    def test_this_host_opens_without_following_links(self):
        if os.name in ('posix', 'nt'):                  # POSIX's directory handles, Windows's held walk (D-1783)
            self.assertTrue(host._fs_nofollow())


class DevelopmentRoot(unittest.TestCase):
    """D-1298: the run removes the root it made, with what the program wrote there, and never a FORTIS_DEV_ROOT."""

    def test_a_made_root_is_removed_when_the_run_ends(self):
        with TemporaryDirectory() as parent, patch.dict(os.environ, {'TMPDIR': parent, 'FORTIS_DEV_ROOT': ''}):
            it = SimpleNamespace()
            root = host._dev_root(it)
            cap = Capability('fileSystem', state={'root': root})
            self.assertIs(host.fs_write_all(None, cap, [host.PathVal('written'), 'x']), host.VOID)
            host.fs_subtree(None, cap, [host.PathVal('deeper/still')])
            host.release_dev_root(it)
            self.assertEqual(os.listdir(parent), [])
            host.release_dev_root(it)

    def test_an_explicit_root_is_kept(self):
        with TemporaryDirectory() as explicit, patch.dict(os.environ, {'FORTIS_DEV_ROOT': explicit}):
            it = SimpleNamespace()
            self.assertEqual(host._dev_root(it), os.path.realpath(explicit))
            Path(explicit, 'kept').write_text('x', encoding='utf-8', newline='')
            host.release_dev_root(it)
            self.assertEqual(os.listdir(explicit), ['kept'])

    def signal_ends_the_run(self, source: str, command: str = 'run'):
        """`fortis run` (or `test`) of `source`, which writes top.txt and then computes for ever: SIGTERM and SIGINT
        each end it, the process dying of the signal, after the run's cleanup has removed the development root (or
        the test's folder) it made, and with no traceback."""
        import signal
        import subprocess
        import sys
        import time
        for sig in (signal.SIGTERM, signal.SIGINT):
            with TemporaryDirectory() as parent, TemporaryDirectory() as code:
                program = Path(code, 'spin.ft')
                program.write_text(source, encoding='utf-8', newline='')
                env = dict(os.environ, TMPDIR=parent, FORTIS_DEV_ROOT='')
                child = subprocess.Popen([sys.executable, str(support.ROOT / 'bin' / 'fortis'), command, str(program)],
                                         env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8')
                try:
                    deadline = time.monotonic() + 120
                    while not os.listdir(parent) or not any(Path(parent, d, 'top.txt').exists() for d in os.listdir(parent)):
                        self.assertLess(time.monotonic(), deadline, 'the program did not start')
                        self.assertIsNone(child.poll(), 'the program ended early')
                        time.sleep(0.05)
                    child.send_signal(sig)
                    out, err = child.communicate(timeout=60)
                finally:
                    if child.poll() is None:
                        child.kill()
                        child.communicate()
                self.assertEqual(child.returncode, -sig, err)
                self.assertNotIn('Traceback', err)
                self.assertEqual(os.listdir(parent), [], f'{sig.name} left the development root behind')

    @unittest.skipUnless(os.name == 'posix', 'POSIX signals')
    def test_a_signal_ends_the_run_after_its_cleanup(self):
        """D-2109: SIGTERM and SIGINT end `fortis run` as they end the VM and native code."""
        self.signal_ends_the_run('import fortis.host { Console, FileSystem, Path }\n'
                                 'try func main(console: Console, files: FileSystem) {\n'
                                 '  files.writeAll(Path.parse("top.txt") or fail, "written") or fail\n'
                                 '  console.print("written")\n'
                                 '  let mut i = 0\n'
                                 '  while i >= 0 {\n'
                                 '    i = Int.wrappingAdd(i, 1)\n'
                                 '  }\n'
                                 '}\n')

    @unittest.skipUnless(os.name == 'posix', 'POSIX signals')
    def test_a_signal_ends_the_run_while_blocking_tasks_compute(self):
        """D-2174: the signal reaches the main task while it awaits blocking tasks that are still computing. Unwinding
        it joined the scope, so the process waited on them, then failed `executor: no runnable task` and hung."""
        self.signal_ends_the_run('import fortis.host { Console, FileSystem, Path }\n'
                                 'try func write(files: FileSystem) Int {\n'
                                 '  files.writeAll(Path.parse("top.txt") or fail, "written") or fail\n'
                                 '  return 0\n'
                                 '}\n'
                                 'func spin(n: Int) Int {\n'
                                 '  let mut i = 0\n'
                                 '  while i < n {\n'
                                 '    i = Int.wrappingAdd(i, 1)\n'
                                 '  }\n'
                                 '  return i\n'
                                 '}\n'
                                 'async try func main(console: Console, files: FileSystem) {\n'
                                 '  scope tasks {\n'
                                 '    let w = tasks.launchBlocking(fn once[move files]() Outcome[Int] => write(files))\n'
                                 '    discard await w or fail\n'
                                 '    let a = tasks.launchBlocking(fn once() Int => spin(1000000000))\n'
                                 '    let b = tasks.launchBlocking(fn once() Int => spin(1000000000))\n'
                                 '    discard await a\n'
                                 '    discard await b\n'
                                 '  }\n'
                                 '}\n')

    @unittest.skipUnless(os.name == 'posix', 'POSIX thread-directed signals (pthread_kill)')
    def test_a_signal_another_thread_takes_ends_the_run_while_the_main_task_waits(self):
        """D-2214: Python runs a signal's handler on the main thread only. On macOS its locks are condition variables,
        and an untimed wait for one is not interrupted by a signal the system gives another thread, so the main task,
        awaiting a blocking task that computes, never ran the handler, and the run went on. Sent to another thread
        of the process (here a watcher's own), the signal does the same on every POSIX host."""
        import signal
        import subprocess
        import sys
        watcher = (
            'import os, runpy, signal, sys, threading, time\n'
            'fortis, program, parent, sig = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])\n'
            'def waiting():\n'
            '    f = sys._current_frames().get(threading.main_thread().ident)\n'
            '    return f is not None and f.f_code.co_filename.endswith("threading.py") and f.f_code.co_name == "wait"\n'
            'def watch():\n'
            '    deadline = time.monotonic() + 120\n'
            '    while time.monotonic() < deadline and not (os.listdir(parent) and waiting()):\n'
            '        time.sleep(0.05)\n'
            '    time.sleep(0.5)\n'
            '    signal.pthread_kill(threading.get_ident(), sig)\n'
            'threading.Thread(target=watch, daemon=True).start()\n'
            'sys.argv = [fortis, "run", program]\n'
            'runpy.run_path(fortis, run_name="__main__")\n')
        source = ('import fortis.host { Console, FileSystem, Path }\n'
                  'try func write(files: FileSystem) Int {\n'
                  '  files.writeAll(Path.parse("top.txt") or fail, "written") or fail\n'
                  '  return 0\n'
                  '}\n'
                  'func spin(n: Int) Int {\n'
                  '  let mut i = 0\n'
                  '  while i < n {\n'
                  '    i = Int.wrappingAdd(i, 1)\n'
                  '  }\n'
                  '  return i\n'
                  '}\n'
                  'async try func main(console: Console, files: FileSystem) {\n'
                  '  scope tasks {\n'
                  '    let w = tasks.launchBlocking(fn once[move files]() Outcome[Int] => write(files))\n'
                  '    discard await w or fail\n'
                  '    let a = tasks.launchBlocking(fn once() Int => spin(1000000000))\n'
                  '    discard await a\n'
                  '  }\n'
                  '}\n')
        for sig in (signal.SIGTERM, signal.SIGINT):
            with TemporaryDirectory() as parent, TemporaryDirectory() as code:
                program = Path(code, 'spin.ft')
                program.write_text(source, encoding='utf-8', newline='')
                env = dict(os.environ, TMPDIR=parent, FORTIS_DEV_ROOT='')
                child = subprocess.Popen([sys.executable, '-I', '-c', watcher, str(support.ROOT / 'bin' / 'fortis'),
                                          str(program), parent, str(int(sig))],
                                         env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                         encoding='utf-8', errors='replace')
                try:
                    out, err = child.communicate(timeout=60)
                except subprocess.TimeoutExpired:
                    child.kill()
                    out, err = child.communicate()
                    self.fail(f'{sig.name}, taken by another thread, never ended the run: {err[-2000:]}')
                self.assertEqual(child.returncode, -sig, err)
                self.assertNotIn('Traceback', err)
                self.assertEqual(os.listdir(parent), [], f'{sig.name} left the development root behind')

    @unittest.skipUnless(os.name == 'posix', 'POSIX signals')
    def test_a_signal_ends_a_test_while_blocking_tasks_compute(self):
        """D-2174: `fortis test` too, the test's folder removed."""
        self.signal_ends_the_run('import fortis.host { FileSystem, Path }\n'
                                 'func spin(n: Int) Int {\n'
                                 '  let mut i = 0\n'
                                 '  while i < n {\n'
                                 '    i = Int.wrappingAdd(i, 1)\n'
                                 '  }\n'
                                 '  return i\n'
                                 '}\n'
                                 'test "spins" (files: FileSystem) {\n'
                                 '  let p = Path.parse("top.txt") or fail\n'
                                 '  files.writeAll(p, "written") or fail\n'
                                 '  scope tasks {\n'
                                 '    let a = tasks.launchBlocking(fn once() Int => spin(1000000000))\n'
                                 '    let b = tasks.launchBlocking(fn once() Int => spin(1000000000))\n'
                                 '    expect await a == await b\n'
                                 '  }\n'
                                 '}\n', 'test')

    def test_run_main_releases_the_root(self):
        from interpreter.eval import Interpreter
        source = ('import fortis.host { Console, FileSystem, Path }\n'
                  'try func main(console: Console, files: FileSystem) {\n'
                  '  files.writeAll(Path.parse("written") or fail, "x") or fail\n'
                  '  console.print("done")\n'
                  '}\n')
        with TemporaryDirectory() as parent, patch.dict(os.environ, {'TMPDIR': parent, 'FORTIS_DEV_ROOT': ''}):
            it = Interpreter(source, 'release.ft')
            with patch('sys.stdout'):
                self.assertEqual(it.run_main([]), 0)
            self.assertTrue(it.dev_root.startswith(os.path.realpath(parent)))
            self.assertEqual(os.listdir(parent), [])


support.table_tests(ConfinementRaces, 'testing/confinement_races.json', check)
