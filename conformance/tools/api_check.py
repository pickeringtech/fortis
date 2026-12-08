"""API-claim and opt-in lint records from both checker commands (LR 11.2-11.3, X-807).

A fixture has old.ft/new.ft, or expect.json selects old/new package paths and command arguments.
Every expected warning is marked // expect: CODE in the new source. Both versions type-check without
options; warning-only checking must still succeed and both commands must emit identical valid records.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, '..', '..'))
sys.path.insert(0, HERE)
import diagnostics

FORTISC = os.path.join(ROOT, 'compiler', 'target', 'release', 'fortisc')
API = os.path.join(ROOT, 'conformance', 'api')


def expected_records(source):
    return [(code, i) for i, line in enumerate(source.splitlines(), 1) if '// expect:' in line
            for code in re.findall(r'E-[A-Z]+-\d{3}', line.split('// expect:', 1)[1])]


def shown(file):
    """A record's file (relative to the checkout, or absolute) relative to the checkout with `/`, as a record names
    it on every host (D-2200)."""
    return os.path.relpath(os.path.abspath(file), ROOT).replace(os.sep, '/')


def canonical(records):
    out = []
    for record in records:
        r = dict(record)
        r['file'] = shown(r['file'])
        out.append(r)
    return sorted(out, key=lambda r: json.dumps(r, sort_keys=True))


def main(argv):
    rows, problems = [], 0
    commands = {'reference': [sys.executable, '-I', os.path.join(ROOT, 'bin', 'fortis')], 'frontend': [FORTISC]}
    for d in sorted(p for p in Path(API).iterdir() if p.is_dir()):
        config = json.loads((d / 'expect.json').read_text(encoding='utf-8')) if (d / 'expect.json').exists() else {}
        old, new = d / config.get('old', 'old.ft'), d / config.get('new', 'new.ft')
        args = [str(old) if a == '{old}' else a for a in config.get('args', ['--api-baseline', '{old}'])]
        sources = sorted(new.rglob('*.ft')) if new.is_dir() else [new]
        want = sorted((shown(p), code, line) for p in sources for code, line in expected_records(p.read_text(encoding='utf-8')))
        observed = {}
        for backend, command in commands.items():
            def run(options):
                return subprocess.run(command + ['check', '--format', 'json'] + [str(o) for o in options], capture_output=True, text=True, cwd=ROOT, timeout=120, encoding='utf-8')
            clean = all(run([p]).returncode == 0 for p in (old, new))
            result = run(args + [new])
            records = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
            got = sorted((shown(r['file']), r['code'], r['line']) for r in records)
            invalid = [error for r in records for error in diagnostics.validate(r)]
            ok = clean and result.returncode == config.get("exit", 0) and got == want and not invalid and all(r['severity'] == config.get("severity", "warning") for r in records)
            observed[backend] = canonical(records)
            rows.append({'fixture': d.name, 'backend': backend, 'records': records, 'ok': ok, 'schema_errors': invalid})
            problems += not ok
            print(f"{'PASS' if ok else 'FAIL'} {backend} {d.name}: {len(records)} warnings" + ('' if ok else f' expected {want}, got {got}; stderr {result.stderr[-300:]}'), flush=True)
        if observed['reference'] != observed['frontend']:
            problems += 1
            print(f'FAIL {d.name}: warning records differ', flush=True)
    import lint_settings_check
    problems += lint_settings_check.run(commands)
    if '--json' in argv:
        Path(ROOT, 'build').mkdir(exist_ok=True)
        Path(ROOT, 'build', 'api.json').write_text(json.dumps({'rule': 'LANG-11-05', 'fixtures': rows}, indent=1) + '\n', encoding='utf-8', newline='')
    print('api check: ' + ('OK' if problems == 0 else 'FAILED'))
    return int(bool(problems))


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
