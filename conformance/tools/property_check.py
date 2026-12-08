"""T1: the three test adapters consume shared generation/replay cases (LR 14)."""
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile

sys.path.append(str(Path(__file__).resolve().parent))
import hostcmd  # noqa: E402  (how this host starts the toolchain and bounds a child; D-1789)

ROOT = Path(__file__).resolve().parents[2]
FORTIS = ROOT / 'bin/fortis'
FORTISC = ROOT / 'compiler/target/release/fortisc'


def run(backend, file, args=(), cwd=ROOT, steps=None, allowance=None):
    command = [*hostcmd.command(FORTIS), 'test'] if backend == 'interpreter' else [str(FORTISC), 'test'] if backend == 'vm' else [str(FORTISC), 'native']
    if backend == 'native':
        # native code measures no coverage and refuses the options (D-872): a row's coverage is the other two's
        args = [a for i, a in enumerate(args) if a not in ('--coverage', '--coverage-min', '--coverage-out')
                and (i == 0 or args[i - 1] not in ('--coverage-min', '--coverage-out'))]
    command += [str(file), *args]
    command += ['--tests'] if backend == 'native' else ['--format', 'json']
    env = dict(os.environ, FORTIS_TEST_STEPS=steps) if steps is not None else None
    if env is not None:
        # a mutant's allowance, which bounds only the whole run (X-874)
        env.pop('FORTIS_TEST_ALLOWANCE', None)
        env.pop('FORTIS_TEST_CEILING', None)
        if allowance is not None:
            env['FORTIS_TEST_ALLOWANCE'] = allowance
    if backend == 'native':
        import chains
        # the step's native builds are held while it builds and runs (chains.native_lock): tests_check.py runs the
        # parts at once, and two of them may build programs of one name
        with chains.native_lock():
            process = subprocess.run(command, cwd=cwd, capture_output=True, text=True, timeout=180, env=env, encoding='utf-8')
    else:
        process = subprocess.run(command, cwd=cwd, capture_output=True, text=True, timeout=180, env=env, encoding='utf-8')
    records = []
    if steps is not None:
        # the steps the run took (X-870), which the runners report on standard error when asked
        taken = [line.removeprefix('record: ') for line in process.stderr.splitlines() + process.stdout.splitlines()]
        records += [{'kind': 'steps', 'taken': int(line.split(': ')[1])} for line in taken if line.startswith('fortis-test-steps: ')]
    for line in process.stderr.splitlines() + process.stdout.splitlines():
        line = line.removeprefix('record: ')
        if line.startswith('{'):
            records.append(json.loads(line))
    if not any(r.get('kind') == 'test-summary' for r in records):
        raise AssertionError(f'{backend}: no summary: {process.stdout}\n{process.stderr}')
    return records


def canonical(records):
    # Native execution also emits backend instrumentation, checked separately by native/parity.
    # Keep all public records, including cleanup logs and complete failure evidence.
    records = [r for r in records if r['kind'] != 'executor-trace']
    # Summaries live on stdout on CLI runners, stderr in a generated test executable.
    return [{k: v for k, v in r.items() if k != 'replay'} for r in records if r['kind'] != 'test-summary'] + [r for r in records if r['kind'] == 'test-summary']


def budget_check(expect):
    """One execution budget, in one unit, on all three runners (LR 14, X-870): each row runs a program with a whole-run
    allowance of steps and expects every test's status and the steps taken, identical records on every runner. A row
    may pass test options (`args`), a mutant's `allowance` (X-874), and expect the covered lines (`coverage`, [hit,
    total]), which the interpreter and the VM measure alike; the native runner measures none."""
    for row in budget_rows():
        budget_row(expect, row)


def budget_rows():
    return json.loads((ROOT / 'tests/cases/testing/step_budget.json').read_text(encoding='utf-8'))


def runner_rows():
    return json.loads((ROOT / 'tests/cases/testing/runners.json').read_text(encoding='utf-8'))


FUZZED = 'conformance/programs/exec_property_shrink_replay.ft'


def parts():
    """`check` in parts that may run at once, in `check`'s order: each part is a function of `expect`. A native run
    holds its program's crate while it builds and runs (`run`), so parts that build programs of one name wait for
    each other only then."""
    out = [lambda e, row=row: budget_row(e, row) for row in budget_rows()]
    out += [lambda e, row=row: runner_row(e, row) for row in runner_rows()]
    out.append(private_constructor)
    out += [lambda e, backend=backend: fuzz_shrinking(e, backend) for backend in ('interpreter', 'vm', 'native')]
    return out


def budget_row(expect, row):
    """One row of `budget_check`."""
    inp, want = row['input'], row['expect']
    compared, coverage = [], []
    for backend in ('interpreter', 'vm', 'native'):
        records = run(backend, inp['file'], inp.get('args', ()), steps=inp['steps'], allowance=inp.get('allowance'))
        statuses = {r['test']: r['status'] for r in records if r['kind'] == 'test-result'}
        taken = [r['taken'] for r in records if r['kind'] == 'steps']
        expect(f'{backend}: {row["name"]} statuses', statuses == want['statuses'], statuses)
        expect(f'{backend}: {row["name"]} steps', taken == [want['taken']], taken)
        if 'actual' in want:
            # the evidence a failed case keeps: the first failure stands (X-878)
            actual = {r['test']: r['evidence'].get('actual') for r in records if r['kind'] == 'test-result' and r['test'] in want['actual']}
            expect(f'{backend}: {row["name"]} evidence', actual == want['actual'], actual)
        if 'reported_by' in want:
            by = [r['reported_by'] for r in records if r['kind'] == 'runtime-failure']
            expect(f'{backend}: {row["name"]} reported_by', by == want['reported_by'], by)
        hangs = [r for r in records if r['kind'] == 'test-result' and r['status'] == 'error']
        expect(f'{backend}: {row["name"]} a hang reads as one', all(r['evidence'] == {'actual': 'hang: execution budget exhausted', 'expected': 'the case completes within its budget', 'line': 0} for r in hangs), hangs)
        covered = [r for r in records if r['kind'] == 'coverage']
        if 'coverage' in want and backend != 'native':
            total = [[r['lines']['hit'], r['lines']['total']] for r in covered if r.get('module') == 'total']
            expect(f'{backend}: {row["name"]} coverage', total == [want['coverage']], total)
            coverage.append(covered)
        compared.append(canonical([r for r in records if r['kind'] != 'coverage']))
    expect(f'{row["name"]}: all runner records agree', compared[0] == compared[1] == compared[2], compared)
    if coverage:
        expect(f'{row["name"]}: interpreter and VM coverage agree', coverage[0] == coverage[1], coverage)


def check(expect):
    """Every part, one after another (tests_check.py runs `parts` at once)."""
    for part in parts():
        part(expect)


def runner_row(expect, row):
    """One row of the shared runner cases (tests/cases/testing/runners.json) on all three runners."""
    inp, want = row['input'], row['expect']
    compared = []
    for backend in ('interpreter', 'vm', 'native'):
        records = run(backend, inp['file'], ['--seed', str(inp['seed'])])
        summary = next(r for r in records if r['kind'] == 'test-summary')
        expect(f'{backend}: {row["name"]} summary', (summary['passed'], summary['failed']) == (want['passed'], want['failed']), summary)
        compared.append(canonical(records))
        failures = [r for r in records if r['kind'] == 'property-failure']
        if failures:
            f = failures[0]
            expect(f'{backend}: shared original and reduced input', all(f[k] == want[k] for k in ('original', 'minimal', 'budget_ended')), f)
            args = shlex.split(f['replay'])[3:]
            replay = run(backend, inp['file'], args)
            expect(f'{backend}: printed replay reproduces the failure', canonical(replay) == canonical(records), replay)
            with tempfile.TemporaryDirectory(prefix='fortis-property-replay-') as tmp:
                tmp = Path(tmp)
                source = tmp / Path(inp['file']).name
                shutil.copyfile(ROOT / inp['file'], source)
                saved = tmp / 'failure.json'
                saved.write_text(json.dumps(f), encoding='utf-8', newline='')
                for reader in ('interpreter', 'vm', 'native'):
                    replay = run(reader, source.name, ['--replay', saved.name], cwd=tmp)
                    results = [r for r in replay if r['kind'] == 'test-result']
                    expect(f'{backend} saved failure replays on {reader} in a clean directory', len(results) == 1 and results[0]['case'] == 'replay' and results[0]['status'] == 'fail' and results[0]['evidence'] == f['evidence'], replay)
                bad = dict(f, inputs={})
                saved.write_text(json.dumps(bad), encoding='utf-8', newline='')
                for reader in ('interpreter', 'vm', 'native'):
                    replay = run(reader, source.name, ['--replay', saved.name], cwd=tmp)
                    expect(f'{reader}: rejects an invalid saved refinement', any(r.get('status') == 'error' for r in replay), replay)
            budget = run(backend, inp['file'], ['--seed', str(inp['seed']), '--shrink-budget', '0'])
            f0 = next(r for r in budget if r['kind'] == 'property-failure')
            expect(f'{backend}: exhausted shrink budget is explicit', f0['budget_ended'] and f0['original'] == f0['minimal'] and f0['attempts'] == 0, f0)
    expect(f'{row["name"]}: all runner records agree', compared[0] == compared[1] == compared[2], compared)


def private_constructor(expect):
    source = ROOT / 'conformance/testing/acme.property/src/app.ft'
    for binary in (FORTIS, FORTISC):
        proc = subprocess.run([*hostcmd.command(binary), 'check', str(source), '--format', 'json'], capture_output=True, text=True, timeout=30, encoding='utf-8')
        diagnostics = [json.loads(line) for line in proc.stdout.splitlines() if line.startswith('{')]
        expect(f'{binary.name}: private constructor remains private', proc.returncode != 0 and [r['code'] for r in diagnostics] == ['E-TST-001'], proc.stdout + proc.stderr)


def fuzz_shrinking(expect, backend):
    """A fuzz run on one backend shares typed shrinking, and its failure replays on every runner."""
    with tempfile.TemporaryDirectory(prefix='fortis-property-fuzz-') as tmp:
        records = run(backend, FUZZED, ['--fuzz', '--budget', '3', '--seed', '42', '--corpus', tmp])
        failure = next(r for r in records if r['kind'] == 'property-failure')
        expect(f'{backend}: fuzz shares typed shrinking', failure['minimal'] == {'d': {'size': 10}} and failure['mode'] == 'fuzz', failure)
        args = shlex.split(failure['replay'])[3:]
        for reader in ('interpreter', 'vm', 'native'):
            replay = run(reader, FUZZED, args)
            expect(f'{backend}: fuzz failure replays on {reader}', any(r.get('status') == 'fail' and r.get('evidence') == failure['evidence'] for r in replay), replay)


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    errors = []
    def expect(name, ok, detail=''):
        print(('PASS ' if ok else 'FAIL ') + name, flush=True)
        if not ok: errors.append((name, detail))
    check(expect)
    if errors:
        print(json.dumps(errors, indent=2))
        raise SystemExit(1)
