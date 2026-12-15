"""X-813: an unread output pipe must not prevent another task's marker.

The deadline detects a failure to make progress. It is not a speed assertion.
The pipe stays unread until the marker exists, then every byte is checked.
Called by the native gate step after the compiler has been built.
"""
from pathlib import Path
import os
import json
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'tests/fixtures/output/progress.ft'
EXPECTED = (b'x' * 64 + b'\n') * 4096


def blocked_pipe(command, root, seconds=30, *, stream="stdout", expected=EXPECTED, environment=None):
    """Run one already-built backend. A marker proves progress independently of time."""
    root = Path(root)
    marker = root / 'marker'
    marker.unlink(missing_ok=True)
    env = {**os.environ, 'FORTIS_DEV_ROOT': str(root), **(environment or {})}
    with tempfile.TemporaryFile() as err:
        process = subprocess.Popen(command, cwd=ROOT, env=env, stdout=subprocess.PIPE if stream == "stdout" else err,
                                   stderr=subprocess.PIPE if stream == "stderr" else err)
        deadline = time.monotonic() + seconds
        progress = False
        try:
            while time.monotonic() < deadline:
                if marker.exists() and marker.read_bytes() == b'ready':
                    progress = True
                    break
                if process.poll() is not None:
                    break
                time.sleep(0.01)
            if not progress:
                size = os.fstat(err.fileno()).st_size
                err.seek(max(0, size - 1000))          # os.pread is POSIX's (D-2211)
                tail = err.read()
                raise AssertionError(f'marker absent: pid={process.pid}, alive={process.poll() is None}, exit={process.poll()}, other_bytes={size}, other_tail={tail!r}')
            stdout, stderr = process.communicate(timeout=seconds)
            out = stdout if stream == "stdout" else stderr
            err.seek(0)
            other = err.read()
            valid = expected(out) if callable(expected) else out == expected
            if process.returncode != 0 or not valid:
                raise AssertionError(f'exit={process.returncode}, {stream}_bytes={len(out)}, other={other[-1000:]!r}, output_tail={out[-1000:]!r}')
            return {'bytes': len(out), 'marker': True, 'exit': process.returncode}
        finally:
            if process.poll() is None:
                process.kill()  # only the process this test started
            process.communicate(timeout=10)


def check(root=ROOT, binary=None):
    root = Path(root)
    binary = str(binary or root / 'compiler/target/release/fortisc')
    rows = []
    with tempfile.TemporaryDirectory(prefix='fortis-output-') as temporary:
        tmp = Path(temporary)
        for variant in ('progress', 'diagnostics', 'telemetry', 'cancellation'):
            if variant in ('telemetry', 'cancellation') and os.name == 'nt':
                # their telemetry policies' channel is the process's own stream by its POSIX device name (D-2211)
                print(f'output {variant}: left out on this host: its telemetry channel names /dev/stdout or '
                      '/dev/stderr, which Windows does not have', flush=True)
                continue
            source = SOURCE.with_name(variant + '.ft')
            # by the host's executable name: Windows runs no name without .exe (D-2218)
            native = tmp / (variant + ('.exe' if os.name == 'nt' else ''))
            built = subprocess.run([binary, 'build', str(source), '--out', str(native)],
                                   cwd=root, capture_output=True, timeout=180)
            if built.returncode:
                raise AssertionError(f'output fixture failed to build: {built.stdout[-2000:]!r} {built.stderr[-2000:]!r}')
            commands = {'native': [str(native)],
                        'vm': [binary, 'vm', str(source), '--stdout'],
                        'interpreter': [sys.executable, '-I', str(root / 'interpreter/run.py'), str(source)]}
            for backend, command in commands.items():
                state = tmp / (variant + '-' + backend)
                state.mkdir()
                stream, expected, environment = 'stdout', EXPECTED, {}
                if variant == 'diagnostics':
                    stream = 'stderr'
                    if backend == 'vm':
                        expected = lambda data: data.count(b'x' * 512) == 512 and len(data) > 256 * 1024
                    else:
                        record = dict(function='flood', kind='log', level='info', message='x' * 512, rule='LANG-13-04')
                        expected = ((json.dumps(record, sort_keys=True, separators=(',', ':')) + '\n') * 512).encode()
                elif variant == 'telemetry':
                    policy = state / 'policy'
                    policy.write_text('fortis-telemetry-policy 1\nchannel /dev/stdout\nkey k1 ' + '00' * 32 +
                                      '\nproducer ' + 'ab' * 16 + '\nfield Event 1 text permit String\n', encoding='utf-8', newline='')
                    environment['FORTIS_TELEMETRY'] = str(policy)
                    expected = b''.join((json.dumps(dict(fields=dict(text='x' * 512),
                        id=dict(producer='ab' * 16, seq=n), kind='observation-event', schema='Event',
                        truncated=[], version=1, withheld=0), sort_keys=True) + '\n').encode() for n in range(1, 513))
                elif variant == 'cancellation':
                    policy = state / 'policy'
                    policy.write_text('fortis-telemetry-policy 1\nchannel /dev/stderr\nkey k1 ' + '00' * 32 +
                                      '\nproducer ' + 'ab' * 16 + '\n', encoding='utf-8', newline='')
                    environment['FORTIS_TELEMETRY'] = str(policy)
                evidence = blocked_pipe(command, state, stream=stream, expected=expected, environment=environment)
                rows.append({'path': source.relative_to(ROOT).as_posix(), 'kind': f'output-{backend}-{variant}',
                             'agree': True, 'problems': [], 'audit': '', **evidence})
                print(f'output {backend} {variant}: marker before drain; {evidence["bytes"]} bytes intact', flush=True)
    return rows


if __name__ == '__main__':
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    check()
