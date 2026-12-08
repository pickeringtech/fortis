"""R27 command agreement: project lint settings, refusals and per-run overrides."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def records(result):
    found = [json.loads(line) for line in (result.stdout + getattr(result, 'stderr', '')).splitlines() if line.startswith('{') and '"code"' in line]
    root = ROOT.as_posix() + '/'
    for record in found:
        # a package inside the repository is named relative by one toolchain and absolute by the other when no
        # lint setting applies; the finding is the same. A record's file is written with `/` on every host (D-2200),
        # the checkout's absolute name too
        file = record.get('file', '')
        if file.startswith(root):
            record['file'] = file[len(root):]
    return sorted(found, key=lambda r: json.dumps(r, sort_keys=True))


def run(commands):
    problems = []
    cases = json.loads((ROOT / 'tests/cases/names/lint_settings.json').read_text(encoding='utf-8'))
    with tempfile.TemporaryDirectory(prefix='fortis-lint-') as directory:
        directory = Path(directory)
        for row in cases:
            data, expect = row['input'], row['expect']
            package = directory / row['name']
            (package / 'src').mkdir(parents=True)
            (package / 'project.yaml').write_text('name: shop\nversion: 1.0.0\nentry: main\n' + data['manifest'], encoding='utf-8', newline='')
            files = data.get('files', {'src/main.ft': 'func main() {}\n'})
            for file, source in files.items():
                target = package / file
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(source, encoding='utf-8', newline='')
            # Rows without main are package checks, not application executions.
            manifest = package / 'project.yaml'
            manifest.write_text(manifest.read_text(encoding='utf-8').replace('entry: main\n', ''), encoding='utf-8', newline='')
            observed = []
            for backend, command in commands.items():
                result = subprocess.run(command + ['check', str(package), '--format', 'json'] + data.get('flags', []), cwd=ROOT, capture_output=True, text=True, timeout=90, encoding='utf-8')
                got = records(result)
                wanted = expect.get('diagnostics', [[expect['code'], 'error']] if 'code' in expect else [])
                actual = sorted([[r['code'], r['severity']] for r in got])
                status = int(any(severity == 'error' for _, severity in wanted))
                if actual != sorted(wanted) or result.returncode != status:
                    problems.append(f"{backend} {row['name']}: exit={result.returncode}, records={got}, stderr={result.stderr[-300:]}")
                observed.append(got)
            if observed[0] != observed[1]:
                problems.append(f"{row['name']}: checker records differ: {observed}")
        # A real package's policy applies before every command and to module-file selections.
        strict = ROOT / 'conformance/packages/t6.lint.strict'
        baseline = ROOT / 'conformance/packages/t6.lint.default'
        for target, flags, status in [(strict, [], 1), (strict, ['--lint-level', 'baseline'], 0), (baseline, [], 0)]:
            for command_name in ('check', 'test', 'run', 'build'):
                observed = []
                for backend, command in commands.items():
                    args = command + [command_name, str(target), '--format', 'json'] + flags
                    if command_name == 'build':
                        args += ['--emit-only', '--out', str(directory / (backend + '-out'))]
                    result = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, timeout=120, encoding='utf-8')
                    got = records(result)
                    if result.returncode != status:
                        problems.append(f"{backend} {command_name} {target.name} {flags}: exit={result.returncode}, out={result.stdout[-400:]}, err={result.stderr[-400:]}")
                    observed.append(got)
                if observed[0] != observed[1]:
                    problems.append(f"{command_name} {target.name} {flags}: records differ: {observed}")
        for backend, command in commands.items():
            for command_name in ('check', 'test', 'run', 'build'):
                args = command + [command_name, str(strict / 'src/main.ft'), '--format', 'json']
                if command_name == 'build':
                    args += ['--emit-only', '--out', str(directory / (backend + '-file'))]
                result = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, timeout=120, encoding='utf-8')
                if result.returncode != 1 or not any(r['code'] == 'E-NAM-007' and r['severity'] == 'error' for r in records(result)):
                    problems.append(f"{backend} {command_name} module file lost project settings: {result.stdout} {result.stderr}")
    for problem in problems:
        print('FAIL lint settings: ' + problem, flush=True)
    print(f"lint settings: {'FAILED' if problems else 'OK'} ({len(cases)} shared cases, directory and file commands)", flush=True)
    return len(problems)


if __name__ == '__main__':
    import sys
    import os
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    import sys
    raise SystemExit(bool(run({'reference': [sys.executable, '-I', str(ROOT / 'bin/fortis')],
                              'frontend': [str(ROOT / 'compiler/target/release/fortisc')]})))
