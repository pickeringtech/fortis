"""R4: external SQLite files and engine aborts on the interpreter, VM and native code.

The native quick-gate step calls this after building fortisc. Each child has a deadline and
its own filesystem root. RLIMIT_FSIZE plus an ignored SIGXFSZ causes SQLite IOERR_WRITE
inside an INSERT RETURNING, without exhausting the host disk or changing a process-wide
SQLite heap limit. The parent verifies the database after the child has exited.

A child's deadline separates a hang from a slow machine (D-1795, D-1792): it scales with the
time the interpreter has just taken to check the same source, which starts the same
interpreter and does the same work a run begins with, so a loaded machine slows the
reference with the child, while a child that never finishes still meets a bound.

On Windows (X-1232) the replacement causes make their links as the confinement race tests do
(a link the account cannot make fails the check, never passes it), a rename or replacement
that Windows refuses because the child holds the file open is tried again, and two causes
are left out, each with its reason (`WINDOWS_OMITS`).
"""
from contextlib import closing
import os
import json
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time

sys.path.append(str(Path(__file__).resolve().parent))
import hostcmd  # noqa: E402  (how this host starts the toolchain and bounds a child; D-1789)

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / 'tests/fixtures/data/review'

# A child may run REACH times as long as the interpreter's check of its source took just before, never less than BASE
# seconds (busy's run waits 5 s for its lock whatever the load) and never more than CAP, the bound on a hang. At a load
# of about 15 on 32 cores the interpreter checked these sources in 0.7 to 2.7 s and ran them in 7 to 9 s.
BASE, REACH, CAP = 30, 20, 600

# The causes Windows cannot make, and why; the check states each when it leaves one out there.
WINDOWS_OMITS = {
    'ioerr': 'Windows has no per-process file-size limit (RLIMIT_FSIZE) to make SQLite fail a write, and filling '
             'a volume is not the check\'s to do; the abort fixture\'s trigger cause runs there',
    'replacement_connected': 'Windows refuses to rename a file another process holds open, and SQLite holds its '
                             'database without FILE_SHARE_DELETE, so the replacement under an open connection cannot '
                             'be made there',
}


# Each fixture and the causes it is run with, in order.
FIXTURE_CAUSES = [('abort', ('trigger', 'ioerr')), ('busy', ('busy',)),
                  ('replacement', ('replacement_symlink', 'replacement_symlink_missing', 'replacement_missing', 'replacement_wal', 'replacement_shm')),
                  ('connected_replacement', ('replacement_connected',)),
                  ('race', ('replacement_race', 'replacement_race_missing')),
                  ('messages', ('messages',))]


def omission(cause, host=None):
    """Why this host cannot make `cause` (`WINDOWS_OMITS` on Windows), or None when it can."""
    return WINDOWS_OMITS.get(cause) if hostcmd.windows(host) else None


def child_limit(reference):
    """The seconds a child may run, given `reference`, the seconds the interpreter's check of the same source just
    took on this machine (D-1795)."""
    return min(CAP, max(BASE, REACH * reference))


def attempt(step):
    """Run one step of a replacement: True when it was made. Windows refuses to rename, replace or link a file another
    process holds open, so there a refused step (PermissionError) returns False, for the caller to try again;
    elsewhere every error is raised, as before."""
    try:
        step()
        return True
    except PermissionError:
        if not hostcmd.windows():
            raise
        return False


def links_can_be_made(directory):
    """The replacement causes need symbolic links: where the account cannot make them (Windows without the privilege
    or Developer Mode) the check fails here, saying so, rather than passing without them."""
    probe = directory / 'link-probe'
    try:
        probe.symlink_to(directory / 'link-target', target_is_directory=False)
        probe.unlink()
    except OSError as error:
        raise AssertionError(f'the replacement causes need symbolic links, which this account cannot make: {error}') from error


def file_limit():
    import resource
    resource.setrlimit(resource.RLIMIT_FSIZE, (65536, 65536))
    signal.signal(signal.SIGXFSZ, signal.SIG_IGN)


def prepare(directory, cause):
    if cause == 'messages':
        with closing(sqlite3.connect(directory / 'view.db', isolation_level=None)) as views:
            views.execute('CREATE VIEW items AS SELECT 1 AS id')
        conn = sqlite3.connect(directory / 'messages.db', isolation_level=None)
        conn.execute('CREATE TABLE items(id INTEGER PRIMARY KEY, stock INTEGER, title TEXT)')
        conn.execute("INSERT INTO items VALUES(1,'text','tea'), (2,1,x'80'), (3,1,CAST(x'80' AS TEXT)), (4,200,'tea'), (5,1,'secret-row-value')")
        return conn
    if cause.startswith('replacement'):
        (directory / 'release').write_text('wait', encoding='utf-8', newline='')
        conn = sqlite3.connect(directory.parent / (cause + '-outside.db'), isolation_level=None)
        conn.execute('CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY, stock INTEGER NOT NULL) STRICT')
        if cause.endswith('_missing'):
            # the outside file is removed before the child starts (`run_replacement`, `run_race`), so the parent holds
            # no handle on it: Windows removes no file an open connection holds (WinError 32; D-2216). The count read
            # after the run is of a table as empty as the removed file's
            conn.close()
            conn = sqlite3.connect(':memory:', isolation_level=None)
            conn.execute('CREATE TABLE items(id INTEGER PRIMARY KEY, stock INTEGER NOT NULL) STRICT')
        return conn
    path = directory / ('busy.db' if cause == 'busy' else 'hostile.db')
    conn = sqlite3.connect(path, isolation_level=None)
    conn.execute('PRAGMA journal_mode=WAL')
    conn.execute('CREATE TABLE items(id INTEGER PRIMARY KEY, stock INTEGER NOT NULL) STRICT')
    if cause == 'busy':
        conn.execute('BEGIN IMMEDIATE')
    else:
        if cause == 'trigger':
            action = "SELECT RAISE(ROLLBACK, 'hostile rollback');"
        else:
            conn.execute('CREATE TABLE ballast(value TEXT) STRICT')
            action = 'INSERT INTO ballast VALUES(hex(zeroblob(4000000)));'
        conn.execute('CREATE TRIGGER stop BEFORE INSERT ON items WHEN NEW.id=1 BEGIN ' + action + ' END')
        conn.execute('PRAGMA wal_checkpoint(TRUNCATE)')
    return conn


def run(command, reference=None, **kwargs):
    try:
        return subprocess.run(command, **kwargs)
    except subprocess.TimeoutExpired as error:
        # subprocess.run has killed and waited for this child before raising.
        stdout, stderr = error.stdout or b'', error.stderr or b''
        scaled = '' if reference is None else f' (the check of this source took {reference:.1f}s)'
        raise AssertionError(f'timeout after {error.timeout}s{scaled}; child stopped; stdout_bytes={len(stdout)}, '
                             f'stderr_bytes={len(stderr)}, stdout_tail={stdout[-1000:]!r}, '
                             f'stderr_tail={stderr[-1000:]!r}; command={command!r}') from error


def run_replacement(command, directory, cause, limit, **kwargs):
    """Replace the file between two checked connect calls, with a parent handshake bounded by `limit` seconds."""
    outside = directory.parent / (cause + '-outside.db')
    if cause == 'replacement_symlink_missing': outside.unlink()
    before = outside.read_bytes() if outside.exists() else None
    child = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8', **kwargs)
    try:
        deadline = time.monotonic() + limit
        while not (directory / 'ready').exists() and child.poll() is None and time.monotonic() < deadline:
            time.sleep(.01)
        if not (directory / 'ready').exists():
            raise AssertionError(f'replacement handshake failed after {limit}s: child pid={child.pid}, status={child.poll()}')
        path = directory / 'shop.db'
        if cause in ('replacement_wal', 'replacement_shm'):
            Path(str(path) + '-' + cause.rsplit('_', 1)[1]).symlink_to(outside, target_is_directory=False)
        else:
            path.rename(directory / 'saved.db')
        if cause.startswith('replacement_symlink') or cause == 'replacement_connected': path.symlink_to(outside, target_is_directory=False)
        (directory / 'release').write_text('go', encoding='utf-8', newline='')
        stdout, stderr = child.communicate(timeout=limit)
        assert (outside.read_bytes() if outside.exists() else None) == before, 'outside database changed or created'
        if cause == 'replacement_missing': assert not path.exists(), 'deleted database recreated'
        if cause == 'replacement_connected':
            # SQLite's WAL retains the original pathname. Restore that name after
            # the child closes, then verify the original file and its WAL together.
            path.unlink()
            (directory / 'saved.db').rename(path)
            with closing(sqlite3.connect(path)) as original:
                assert original.execute('SELECT count(*) FROM items').fetchone() == (2,)
        return subprocess.CompletedProcess(command, child.returncode, stdout, stderr)
    finally:
        if child.poll() is None: child.kill()
        stdout, stderr = child.communicate(timeout=5)
        if child.returncode != 0:
            print(f'replacement child stopped: exit={child.returncode}; stdout={stdout[-1000:]!r}; stderr={stderr[-1000:]!r}', flush=True)


def run_race(command, directory, cause, limit, **kwargs):
    """Fable's repeated connect/create race, bounded by the child deadline, `limit` seconds."""
    outside = directory.parent / (cause + '-outside.db')
    if cause == 'replacement_race_missing': outside.unlink()
    before = outside.read_bytes() if outside.exists() else None
    child = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8', **kwargs)
    swaps = 0
    try:
        deadline = time.monotonic() + limit
        while not (directory / 'ready').exists() and child.poll() is None and time.monotonic() < deadline:
            time.sleep(.001)
        assert (directory / 'ready').exists(), f'race handshake failed after {limit}s: pid={child.pid}, status={child.poll()}'
        path, saved, swap = directory / 'shop.db', directory / 'saved.db', directory / 'swap.db'
        # Windows: a step refused while the child holds the file is tried again (`attempt`); elsewhere each runs once
        while not attempt(lambda: os.link(path, saved)) and child.poll() is None and time.monotonic() < deadline:
            time.sleep(.0005)
        while child.poll() is None and time.monotonic() < deadline:
            swap.symlink_to(outside, target_is_directory=False)
            if not attempt(lambda: swap.replace(path)):
                swap.unlink()
                continue
            time.sleep(.0005)
            os.link(saved, swap)
            while not attempt(lambda: swap.replace(path)) and child.poll() is None and time.monotonic() < deadline:
                time.sleep(.0005)
            swaps += 1
        if child.poll() is None:
            raise AssertionError(f'race timeout after {limit}s: pid={child.pid} still alive after {swaps} swaps')
        stdout, stderr = child.communicate(timeout=5)
        assert swaps > 0, 'child finished without racing a replacement'
        assert (outside.read_bytes() if outside.exists() else None) == before, 'outside database changed or created'
        if before is None:
            assert not Path(str(outside) + '-wal').exists(), 'outside WAL created'
            assert not Path(str(outside) + '-shm').exists(), 'outside SHM created'
        print(f'data review race: {swaps} symlink replacements, outside file untouched', flush=True)
        return subprocess.CompletedProcess(command, child.returncode, stdout, stderr)
    finally:
        if child.poll() is None: child.kill()
        stdout, stderr = child.communicate(timeout=5)
        if child.returncode != 0:
            print(f'race child stopped: exit={child.returncode}; stdout={stdout[-1000:]!r}; stderr={stderr[-1000:]!r}', flush=True)


def check(root=ROOT, binary=None):
    root = Path(root)
    binary = hostcmd.command(binary or root / 'compiler/target/release/fortisc')     # fortisc.exe on Windows
    rows = []
    with tempfile.TemporaryDirectory(prefix='fortis-data-review-') as temporary:
        tmp = Path(temporary)
        links_can_be_made(tmp)
        for fixture, causes in FIXTURE_CAUSES:
            source = FIXTURES / (fixture + '.ft')
            native = Path(hostcmd.executable(tmp / fixture))  # by the host's executable name: Windows runs no name without .exe (D-2218)
            # Both checkers judge the exact source before execution; the interpreter's check is the reference
            # the children's deadline scales with (D-1795).
            reference = None
            for command in ([*hostcmd.command(root / 'bin/fortis'), 'check', '--format', 'json', str(source)],
                            [*binary, 'check', str(source)],
                            [*binary, 'build', str(source), '--out', str(native)]):
                started = time.monotonic()
                result = run(command, cwd=root, capture_output=True, timeout=180)
                if reference is None:
                    reference = time.monotonic() - started
                if result.returncode:
                    raise AssertionError(f'{command}: exit={result.returncode}, stdout={result.stdout[-3000:]!r}, stderr={result.stderr[-3000:]!r}')
            limit = child_limit(reference)
            commands = {'interpreter': [sys.executable, '-I', str(root / 'bin/fortis'), 'run', str(source)],
                        'vm': [*binary, 'vm', str(source), '--stdout'], 'native': [str(native)]}
            for cause in causes:
                if omission(cause):
                    print(f'data review {cause}: left out on this host: {omission(cause)}', flush=True)
                    continue
                primary = 'constraint failed' if cause == 'trigger' else 'disk I/O error'
                aborted = 'transaction aborted by SQLite'
                expected = ('database is locked\n' if cause == 'busy' else
                            '\n'.join([primary, aborted, aborted, '0', primary, '0', primary, aborted, '0']) + '\n')
                if cause.startswith('replacement'): expected = 'false\nunable to open database file\ntrue\n'
                if cause.startswith('replacement_race'): expected = 'done\n'
                if cause == 'replacement_connected': expected = '2\nfalse\n'
                if cause == 'messages':
                    expected = ('stock:invalid SQLite storage value for Int\ntrue\n'
                                'title:invalid SQLite storage value for String\ntrue\n'
                                'title:invalid SQLite storage value for String\ntrue\n'
                                'stock:stored column does not decode\ntrue\ntitle:stored column does not decode\ntrue\nitems: expected a table\n')
                for backend, command in commands.items():
                    directory = tmp / (cause + '-' + backend)
                    directory.mkdir()
                    with closing(prepare(directory, cause)) as conn:
                        env = {**os.environ, 'FORTIS_DEV_ROOT': str(directory)}
                        if cause.startswith('replacement_race'):
                            result = run_race(command, directory, cause, limit, cwd=root, env=env)
                        elif cause.startswith('replacement'):
                            result = run_replacement(command, directory, cause, limit, cwd=root, env=env)
                        else:
                            result = run(command, reference, cwd=root, capture_output=True, text=True, encoding='utf-8', timeout=limit,
                                env=env, preexec_fn=file_limit if cause == 'ioerr' else None)
                        diagnostic = result.stderr
                        if backend == 'vm':
                            diagnostic = '\n'.join(line for line in diagnostic.splitlines()
                                                   if not line.startswith(('=== ', 'observed: ', 'trace: ', 'record: ')))
                        if cause == 'messages':
                            reports = [json.loads(line) for line in diagnostic.splitlines() if line.strip()]
                            assert len(reports) == 2, reports
                            assert reports[1]['code'] == 'refinement.out_of_range', reports
                            assert reports[1]['message'] == '', reports
                            assert reports[1]['reported_by'] == 'report', reports
                            assert reports[1]['payload'] == {'detail': 'string of 16 scalars outside 1..4'}, reports
                            assert 'secret-row-value' not in diagnostic, reports
                            assert reports[0]['code'] == 'codec.invalid', reports
                            assert reports[0]['message'] == '', reports
                            assert reports[0]['reported_by'] == 'report', reports
                            assert reports[0]['payload'] == {'detail':'200 does not fit -128..127'}, reports
                            diagnostic = ''
                        if result.returncode != 0 or result.stdout != expected or diagnostic:
                            raise AssertionError(f'{cause}/{backend}: exit={result.returncode}, expected={expected!r}, stdout={result.stdout!r}, stderr={result.stderr[-3000:]!r}')
                        assert conn.execute('SELECT count(*) FROM items').fetchone() == (5 if cause == 'messages' else 0,)
                        if cause == 'ioerr': assert conn.execute('SELECT count(*) FROM ballast').fetchone() == (0,)
                    rows.append({'path': source.relative_to(root).as_posix(), 'kind': f'data-review-{cause}-{backend}',
                                 'agree': True, 'problems': [], 'audit': ''})
                    print(f'data review {cause}/{backend}: payloads and persisted state verified', flush=True)
    return rows


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    check()
