"""R2a: compare expired-request, session-refusal and test-body records on all three runners."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.append(str(Path(__file__).resolve().parent))
import hostcmd  # noqa: E402  (how this host starts the toolchain and bounds a child; D-1789)

ROOT = Path(__file__).resolve().parents[2]
ROWS = (
    ('expired', 'tests/cases/http/r2_expired.ft'),
    ('session', 'examples/showcase/v0.5.0-shop'),
    ('records', 'conformance/testing/r2.records'),
)


def selected(case, records):
    if case == 'expired':
        access = [r for r in records if r.get('kind') == 'access' and r.get('route') == '/ping']
        assert len(access) == 1 and access[0]['status'] == 503 and access[0].get('timeout') is True, access
        assert not any(r.get('message') == 'handler finished after request deadline' for r in records), records
        return [(r['status'], r['failure'], r['timeout']) for r in access]
    if case == 'session':
        access = [r for r in records if r.get('kind') == 'access' and r.get('failure') == 'http.unauthorized']
        assert access, records
        result = []
        for request in access:
            warnings = [r for r in records if r.get('message') == 'authentication refused' and r.get('request') == request['request']]
            assert len(warnings) == 1 and warnings[0].get('fields') == {'reason': 'auth.missing'}, (request, warnings)
            result.append((request['route'], request['status'], warnings[0]['function'], warnings[0]['fields']))
        observations = [r for r in records if r.get('kind') in ('observation-frame', 'observation-event')]
        assert any(r['kind'] == 'observation-frame' for r in observations), observations
        assert any(r['kind'] == 'observation-event' for r in observations), observations
        for r in observations:
            if r['kind'] == 'observation-frame':
                assert type(r.get('start')) is int and type(r.get('duration')) is int, r
        return result, [{k: v for k, v in r.items() if k not in ('start', 'duration')} for r in observations]
    body = [r for r in records if r.get('kind') in ('observation-frame', 'observation-event', 'audit', 'test-result')]
    assert [r['kind'] for r in body] == ['observation-event', 'observation-frame', 'test-result'], body
    assert body[0]['fields'] == {'value': 'event,=value'}, body
    assert body[1]['fields'] == {'value': 'a,b=c'} and body[1]['truncated'] == [], body
    for key in ('start', 'duration'):
        assert type(body[1].get(key)) is int and body[1][key] >= 0, body
    return [{k: v for k, v in r.items() if k not in ('start', 'duration', 'evidence')} for r in body]


def check(expect, only=None):
    build = ROOT / 'build/r2-records'
    build.mkdir(parents=True, exist_ok=True)
    for case, path in ROWS:
        if only and case != only:
            continue
        results = []
        for backend in ('interpreter', 'vm', 'native'):
            binary = ROOT / ('bin/fortis' if backend == 'interpreter' else 'compiler/target/release/fortisc')
            command = [*hostcmd.command(binary), 'native', path, '--tests'] if backend == 'native' else [*hostcmd.command(binary), 'test', path, '--format', 'json']
            with tempfile.TemporaryDirectory(prefix='fortis-r2-records-') as folder:
                env = {k: v for k, v in os.environ.items() if not k.startswith(('OTEL_', 'FORTIS_TELEMETRY'))}
                env.update(FORTIS_DEV_ROOT=folder, FORTIS_TELEMETRY='permit-all')
                log = build / f'{case}-{backend}.log'
                with log.open('w', encoding='utf-8', newline='') as output:
                    try:
                        import chains
                        # a native run holds the step's native builds (chains.native_lock): tests_check.py runs its sections
                        # at once
                        with chains.native_lock() if backend == 'native' else contextlib.nullcontext():
                            run = subprocess.run([*hostcmd.deadline('10m'), *command], cwd=ROOT, env=env, stdout=output, stderr=subprocess.STDOUT, timeout=610)
                    except subprocess.TimeoutExpired:
                        if hostcmd.timeout_tool() is not None:   # the wrapper's deadline, not Python's (D-2211)
                            raise
                        run = subprocess.CompletedProcess(command, 124)   # Python's deadline, as `timeout` reports its own
                records = []
                for line in log.read_text(encoding='utf-8').splitlines():
                    if line.startswith('record: '): line = line[8:]
                    if line.startswith('{'): records.append(json.loads(line))
                try:
                    assert run.returncode == 0, f'exit={run.returncode}: {log}'
                    results.append(selected(case, records))
                    expect(f'R2a {case} {backend} records', True)
                except AssertionError as error:
                    expect(f'R2a {case} {backend} records', False, str(error))
        expect(f'R2a {case} records agree across three backends', len(results) == 3 and all(r == results[0] for r in results), results)


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    import sys
    failures = []
    def expect(name, ok, detail=''):
        print(('PASS ' if ok else 'FAIL ') + name + ('' if ok else ': ' + str(detail)[:1000]), flush=True)
        if not ok: failures.append(name)
    check(expect, sys.argv[1] if len(sys.argv) > 1 else None)
    raise SystemExit(bool(failures))
