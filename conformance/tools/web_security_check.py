"""v0.4 S1: exercise password and migration adapters on all three backends."""
from contextlib import closing
import os
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile

sys.path.append(str(Path(__file__).resolve().parent))
import hostcmd  # noqa: E402  (how this host starts the toolchain and bounds a child; D-1789)

ROOT = Path(__file__).resolve().parents[2]


def run(command, **kwargs):
    result = subprocess.run(command, capture_output=True, text=True, encoding='utf-8', timeout=180, **kwargs)
    return result


def check(root=ROOT, binary=None):
    binary = str(binary or root / 'compiler/target/release/fortisc')
    rows = []
    with tempfile.TemporaryDirectory(prefix='fortis-web-security-') as temporary:
        tmp = Path(temporary)
        for name, relative in [('passwords', 'tests/fixtures/security/passwords.ft'),
                               ('migrations', 'tests/fixtures/data/migrations/main.ft'),
                               ('authenticator-ownership', 'tests/fixtures/security/authenticator-ownership.ft')]:
            source = root / relative
            native = Path(hostcmd.executable(tmp / name))  # by the host's executable name: Windows runs no name without .exe (D-2218)
            for command in ([*hostcmd.command(root / 'bin/fortis'), 'check', '--format', 'json', str(source)],
                            [binary, 'check', str(source)], [binary, 'build', str(source), '--out', str(native)]):
                result = run(command, cwd=root)
                assert result.returncode == 0, (command, result.stdout[-3000:], result.stderr[-3000:])
            commands = {'interpreter': [sys.executable, '-I', str(root / 'bin/fortis'), 'run', str(source)],
                        'vm': [binary, 'vm', str(source), '--stdout'], 'native': [str(native)]}
            for backend, command in commands.items():
                directory = tmp / (name + '-' + backend); directory.mkdir()
                env = {**os.environ, 'FORTIS_DEV_ROOT': str(directory), 'FORTIS_PASSWORD': 'correct horse 🐴'}
                def invoke(expected=None, code=None):
                    result = run(command, cwd=root, env=env)
                    if code:
                        assert result.returncode != 0 and code in result.stderr + result.stdout, (backend, result)
                    else:
                        assert result.returncode == 0 and result.stdout == expected, (backend, result)
                if name == 'passwords':
                    invoke('true\nfalse\ntrue\n')
                elif name == 'authenticator-ownership':
                    invoke('combined\ndrop1\ndrop2\nclosed\n')
                else:
                    files = directory / 'migrations'; files.mkdir()
                    first = files / '0001_create.sql'; second = files / '0002_insert.sql'
                    first.write_text('CREATE TABLE items(id INTEGER) STRICT;', encoding='utf-8', newline='')
                    second.write_text('INSERT INTO items VALUES(1);', encoding='utf-8', newline='')
                    invoke('2\n'); invoke('0\n')
                    first.write_text('CREATE TABLE items(id TEXT) STRICT;', encoding='utf-8', newline='')
                    invoke(code='data.migration_mismatch')
                    first.write_text('CREATE TABLE items(id INTEGER) STRICT;', encoding='utf-8', newline='')
                    third = files / '0004_gap.sql'; third.write_text('SELECT 1;', encoding='utf-8', newline='')
                    invoke(code='data.migration_mismatch'); third.unlink()
                    duplicate = files / '0002_duplicate.sql'; duplicate.write_text('SELECT 1;', encoding='utf-8', newline='')
                    invoke(code='data.migration_mismatch'); duplicate.unlink()
                    third = files / '0003_failing.sql'
                    third.write_text('INSERT INTO items VALUES(2); SELECT * FROM absent;', encoding='utf-8', newline='')
                    invoke(code='data.unavailable')
                    # sqlite3's own `with` closes nothing: an open connection holds the file (WinError 32; D-2216)
                    with closing(sqlite3.connect(directory / 'migrations.db')) as conn:
                        assert conn.execute('SELECT count(*) FROM items').fetchone() == (1,)
                        assert conn.execute('SELECT count(*) FROM fortis_migrations').fetchone() == (2,)
                    first.unlink(); invoke(code='data.migration_mismatch')
                rows.append({'path': relative, 'kind': f'web-security-{name}-{backend}',
                             'agree': True, 'problems': [], 'audit': ''})
                print(f'web security {name}/{backend}: PASS', flush=True)
    sources = ['tests/fixtures/security/sessions/main.ft'] + sorted({
        row['input']['fixture'] for row in json.loads((root / 'tests/cases/runtime/review_round2.json').read_text(encoding='utf-8'))
    })
    for relative in sources:
        source = root / relative
        label = 'sessions' if relative == 'tests/fixtures/security/sessions/main.ft' else source.stem
        for backend, command in [('interpreter', [sys.executable, '-I', str(root / 'bin/fortis'), 'test', str(source)]),
                                 ('vm', [binary, 'test', str(source)]),
                                 ('native', [binary, 'native', str(source), '--tests'])]:
            result = run(command, cwd=root)
            assert result.returncode == 0, (backend, result.stdout[-3000:], result.stderr[-3000:])
            if backend != 'native':
                records = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
                summary = next(row for row in records if row.get('kind') == 'test-summary')
                assert summary['passed'] >= 1 and summary['failed'] == 0, (backend, summary)
            else:
                assert 'test-summary' in result.stdout and '"failed":0' in result.stdout.replace(' ', ''), result.stdout
            rows.append({'path': source.relative_to(root).as_posix(), 'kind': 'web-security-' + label + '-' + backend,
                         'agree': True, 'problems': [], 'audit': ''})
            print(f'web security {label}/{backend}: PASS', flush=True)
    return rows


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    check()
