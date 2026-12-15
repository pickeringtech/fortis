"""The guarantee diff over the semantic-diff corpus (v0.9 R3, R4; PROG-PRD-03; DEL-51).

`python3 -I conformance/tools/diff_check.py [--json] [--require-daemon]`

Each case of conformance/diff holds `old/` and `new/`, two versions of one module file (`<module>.ft`) or of one
package (a directory with `project.yaml`). `expect.jsonl` is what `fortisc diff OLD NEW --explain --format json`
prints from the repository root, the paths relative to it. A case without `expect.jsonl` has a version that does
not check: the diff prints that version's `fortisc check` records and exits 1. For every case this checks:

1. the records with `--explain` equal `expect.jsonl`, and without it equal them with `explain` left out;
2. every record is valid against reference/schemas/review.schema.json (`diagnostics.validate_review`; fortis-diag's
   validator judges the same files in compiler/crates/fortisc/tests/diff.rs), the records are in group order, and
   the summary agrees with them (`summary_problems`);
3. the text a terminal shows (`--format text`) is rendered from the records alone (`render`, PROG-DIA-07);
4. the exit status, and `bin/fortis diff`, which runs the same command, gives the same records;
5. the daemon (R4): for a package case, `fortisd NEW` answers `{"op": "diff", "base": OLD, "explain": true}` after
   `open` with `records`, the same lines. Until the daemon serves that request (stream D), a case is reported as
   not compared, and `--require-daemon` makes that a failure;
6. for a package case, comparing each module file present in both versions (`src/PATH.ft`) gives exactly the package
   comparison's records for that module's declarations, and their summary (X-1292): a file comparison reads its
   module from its package, with its path, its layer and its package's identity (`file_problems`).

Then the corpus as a whole covers every kind of change (`KINDS`) and every compatibility, and each invalid
invocation (`INVALID`) exits 2 (Programme 9.2).
"""
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, '..', '..'))
sys.path.insert(0, HERE)
import diagnostics

import hostcmd  # noqa: E402
# by the host's executable names: fortisc.exe and fortisd.exe on Windows (D-2218)
FORTISC = hostcmd.executable(os.path.join(ROOT, 'compiler', 'target', 'release', 'fortisc'))
FORTISD = hostcmd.executable(os.path.join(ROOT, 'compiler', 'target', 'release', 'fortisd'))
CORPUS = os.path.join(ROOT, 'conformance', 'diff')
GROUPS = ('authority', 'effects', 'failures', 'architecture', 'claims', 'coercions', 'refinements', 'visibility', 'api')
# one change of each kind (PROG-PRD-03's evidence): every group with each change it can make
KINDS = {(g, c) for g in ('authority', 'effects', 'failures', 'architecture', 'claims', 'coercions') for c in ('added', 'removed', 'changed')}
KINDS |= {('refinements', c) for c in ('widened', 'narrowed', 'changed')} | {('visibility', 'widened'), ('visibility', 'narrowed')}
KINDS |= {('api', c) for c in ('added', 'removed', 'changed')}
COMPATIBILITIES = {'compatible', 'breaking', 'none'}
# invocations the command refuses with status 2: arguments after `diff`, `{case}` naming a case directory
INVALID = [
    [],
    ['{case}/old/prices.ft'],
    ['{case}/old/prices.ft', '{case}/new/prices.ft', '{case}/new/prices.ft'],
    ['{case}/old/prices.ft', '{case}/new/missing.ft'],
    ['{case}/old/prices.ft', '{case}/new'],
    ['{case}/old/prices.ft', '{case}/new/prices.ft', '--format', 'yaml'],
    ['{case}/old/prices.ft', '{case}/new/prices.ft', '--unknown'],
]


def rel(path):
    """A version's path as both tools are given it and as the summary record and expect.jsonl name it: relative to
    the checkout, written with `/` on every host (D-2200)."""
    return os.path.relpath(path, ROOT).replace(os.sep, '/')


def side(case, name):
    """A case's version: its package directory, or its one module file."""
    d = Path(case) / name
    if (d / 'project.yaml').exists():
        return d
    files = sorted(d.glob('*.ft'))
    if len(files) != 1:
        raise ValueError(f'{d}: expected project.yaml or one .ft file, found {len(files)}')
    return files[0]


def facts(r, key):
    return '{' + ', '.join(r.get(key, [])) + '}'


def render(records):
    """The text of the records, as fortis_types::diff::text renders it."""
    out = []
    for r in records:
        if r.get('kind') == 'guarantee':
            exported = ', exported' if r.get('exported') is True else ''
            out.append(f"{r['file']}:{r['line']}:{r['column']}: {r['group']} {r['change']}: {r['declaration']}: "
                       f"{facts(r, 'before')} -> {facts(r, 'after')} ({r['compatibility']}{exported})")
            for e in r.get('explain', []):
                out.append(f"  {e['file']}:{e['line']}:{e['column']}: {e['reason']}")
        elif r.get('kind') == 'diff-summary':
            if r['changed'] == 0:
                out.append(f"diff {r['old']} {r['new']}: no guarantee changed")
            else:
                groups = ', '.join(f'{g} {r["groups"][g]}' for g in GROUPS if g in r['groups'])
                noun = 'declaration' if r['changed'] == 1 else 'declarations'
                out.append(f"diff {r['old']} {r['new']}: {r['changed']} {noun} changed, {r['breaking']} breaking; {groups}")
    return ''.join(line + '\n' for line in out)


def without_explain(records):
    return [{k: v for k, v in r.items() if k != 'explain'} for r in records]


def kinds(records):
    """The (group, change) kinds and the compatibilities the records show."""
    rows = [r for r in records if r.get('kind') == 'guarantee']
    return {(r['group'], r['change']) for r in rows}, {r['compatibility'] for r in rows}


def summary_problems(records):
    """A `diff-summary` is the last record and agrees with the `guarantee` records before it: `changed` counts their
    declarations, `breaking` those with a breaking change, and `groups` counts them by group, naming only R3's groups
    (the schema cannot refuse another name, D-1696)."""
    if not records or records[-1].get('kind') != 'diff-summary':
        return ['the last record is not the diff-summary']
    summary, rows = records[-1], records[:-1]
    problems = []
    if any(r.get('kind') != 'guarantee' for r in rows):
        problems.append('a record before the summary is not a guarantee record')
    counts = {}
    for r in rows:
        counts[r.get('group')] = counts.get(r.get('group'), 0) + 1
    if summary.get('groups') != counts:
        problems.append(f"summary groups {summary.get('groups')} are not the records' {counts}")
    unknown = sorted(set(summary.get('groups', {})) - set(GROUPS))
    if unknown:
        problems.append(f'summary names groups R3 does not have: {unknown}')
    if summary.get('changed') != len({r.get('declaration') for r in rows}):
        problems.append('summary `changed` is not the number of declarations changed')
    if summary.get('breaking') != len({r.get('declaration') for r in rows if r.get('compatibility') == 'breaking'}):
        problems.append('summary `breaking` is not the number of declarations with a breaking change')
    order = [GROUPS.index(r['group']) for r in rows if r.get('group') in GROUPS]
    if order != sorted(order):
        problems.append('the records are not in group order')
    return problems


def run(command, timeout=300):
    return subprocess.run(command, capture_output=True, text=True, cwd=ROOT, timeout=timeout, encoding='utf-8')


def lines(stdout):
    return [line for line in stdout.splitlines() if line.strip()]


def daemon_records(old, new):
    """The daemon's answer to a `diff` request, or (None, why) when it gives none."""
    if not os.path.exists(FORTISD):
        return None, 'fortisd is not built'
    requests = [{'op': 'open'}, {'op': 'diff', 'base': old, 'explain': True}, {'op': 'exit'}]
    try:
        result = subprocess.run([FORTISD, new], input=''.join(json.dumps(r) + '\n' for r in requests),
                                capture_output=True, text=True, cwd=ROOT, timeout=300, encoding='utf-8')
    except subprocess.TimeoutExpired:
        return None, 'the daemon did not answer within 300 seconds'
    replies = [json.loads(line) for line in lines(result.stdout)]
    if len(replies) < 2:
        return None, f'the daemon gave {len(replies)} replies; stderr {result.stderr[-200:]}'
    if not replies[0].get('ok'):
        return None, f"the daemon refused the package: {replies[0].get('error')}"
    if not replies[1].get('ok') and str(replies[1].get('error', '')).startswith('unknown request'):
        return None, 'the daemon has no diff request yet'
    return replies[1].get('records'), ''


def module_of(record):
    """The module a guarantee record's declaration belongs to. Its place's module (`src/a/b.ft` is `a.b`) when the
    declaration is that module or in it; else (a method a mixin of another module contributes, placed in the mixin)
    the declaration's segments before its first type name, or all but its last."""
    parts = Path(record['file']).parts
    at = len(parts) - 1 - parts[::-1].index('src')
    placed = '.'.join(parts[at + 1:])[:-len('.ft')]
    name = record['declaration']
    if name == placed or name.startswith(placed + '.'):
        return placed
    segments = name.split('.')
    upper = next((i for i, s in enumerate(segments) if s[:1].isupper()), len(segments) - 1)
    return '.'.join(segments[:upper])


def file_problems(case, records):
    """X-1292: for a package case, `fortisc diff OLD/src/M.ft NEW/src/M.ft` gives the package's records for M, and
    `fortisc diff OLD/tests/T.ft NEW/tests/T.ft` gives the package's records for the test-only module `tests.T`,
    which are none (D-2023)."""
    problems = []
    rows = [r for r in records if r.get('kind') == 'guarantee']
    for root, prefix in (('src', ''), ('tests', 'tests.')):
        problems += root_problems(case, rows, root, prefix)
    return problems


def root_problems(case, rows, root, prefix):
    """`file_problems` for the files present in both versions under one root (`src` or `tests`)."""
    problems = []
    old_src, new_src = Path(case, 'old', root), Path(case, 'new', root)
    files = sorted(set(p.relative_to(old_src) for p in old_src.rglob('*.ft')) & set(p.relative_to(new_src) for p in new_src.rglob('*.ft')))
    for name in files:
        module = prefix + '.'.join(name.with_suffix('').parts)
        old, new = (rel(Path(side, name)) for side in (old_src, new_src))
        result = run([FORTISC, 'diff', old, new, '--explain', '--format', 'json'])
        got = [json.loads(line) for line in lines(result.stdout)]
        want = [r for r in rows if module_of(r) == module]
        if result.returncode != 0 or got[:-1] != want:
            problems.append(f'the file comparison of {name.as_posix()} differs from the package comparison (exit {result.returncode}):\n    '
                            + '\n    '.join([f'- {json.dumps(w)}' for w in want if w not in got] + [f'+ {json.dumps(g)}' for g in got[:-1] if g not in want]))
            continue
        summary = got[-1]
        if summary_problems(got) or summary.get('old') != old or summary.get('new') != new:
            problems.append(f'the file comparison of {name.as_posix()}: its summary does not agree with its records')
    return problems


def check_case(case, require_daemon):
    """(problems, row, records) for one case."""
    name = os.path.basename(case)
    old, new = (rel(side(case, s)) for s in ('old', 'new'))
    problems = []
    expect_path = Path(case) / 'expect.jsonl'
    explained = run([FORTISC, 'diff', old, new, '--explain', '--format', 'json'])
    got = lines(explained.stdout)
    if expect_path.exists():
        want = lines(expect_path.read_text(encoding='utf-8'))
        status = 0
    else:
        # the versions that do not check give their `fortisc check` records, in order
        want, status = [], 1
        for version in (old, new):
            checked = run([FORTISC, 'check', '--format', 'json', version])
            if checked.returncode != 0:
                want += lines(checked.stdout)
        if not want:
            problems.append('no expect.jsonl, yet both versions check')
    if explained.returncode != status:
        problems.append(f'exit {explained.returncode}, expected {status}; stderr {explained.stderr[-300:]}')
    if got != want:
        problems.append('records differ from the expectation:\n    ' + '\n    '.join(
            [f'- {w}' for w in want if w not in got] + [f'+ {g}' for g in got if g not in want]))
    records = [json.loads(line) for line in got if line.startswith('{')]
    if status == 0:
        for r in records:
            problems += [f'schema: {e}' for e in diagnostics.validate_review(r)]
        problems += summary_problems(records)
        plain = run([FORTISC, 'diff', old, new, '--format', 'json'])
        if [json.loads(line) for line in lines(plain.stdout)] != without_explain(records) or plain.returncode != 0:
            problems.append('without --explain, the records are not the same records without `explain`')
        text = run([FORTISC, 'diff', old, new, '--explain', '--format', 'text'])
        if text.stdout != render(records) or text.returncode != 0:
            problems.append(f'the text is not rendered from the records:\n{text.stdout}\n---\n{render(records)}')
    reference = run([sys.executable, '-I', os.path.join(ROOT, 'bin', 'fortis'), 'diff', old, new, '--explain', '--format', 'json'])
    if lines(reference.stdout) != got or reference.returncode != explained.returncode:
        problems.append(f'bin/fortis diff differs (exit {reference.returncode}); stderr {reference.stderr[-300:]}')
    if status == 0 and Path(case, 'old', 'project.yaml').exists() and Path(case, 'new', 'project.yaml').exists():
        problems += file_problems(case, records)
    daemon = 'not a package'
    if status == 0 and Path(case, 'old', 'project.yaml').exists():
        answer, why = daemon_records(old, new)
        if answer is None:
            daemon = f'not compared: {why}'
            if require_daemon:
                problems.append(f'daemon {daemon}')
        elif answer != got:
            daemon = 'differs'
            problems.append('the daemon\'s diff records differ from the batch tool\'s')
        else:
            daemon = 'equal'
    row = {'case': name, 'old': old, 'new': new, 'status': explained.returncode, 'records': len(records),
           'daemon': daemon, 'ok': not problems, 'problems': problems}
    return problems, row, records if status == 0 else []


def main(argv):
    require_daemon = '--require-daemon' in argv
    cases = sorted(str(p) for p in Path(CORPUS).iterdir() if p.is_dir())
    rows, problems, seen, compat = [], 0, set(), set()
    for case in cases:
        found, row, records = check_case(case, require_daemon)
        rows.append(row)
        problems += bool(found)
        got, comp = kinds(records)
        seen |= got
        compat |= comp
        detail = ''.join(f'\n  {p}' for p in found)
        print(f"{'PASS' if not found else 'FAIL'} {row['case']}: {row['records']} records, exit {row['status']}, daemon {row['daemon']}{detail}", flush=True)
    for missing in sorted(KINDS - seen):
        problems += 1
        print(f'FAIL corpus: no case changes {missing[0]} by {missing[1]}', flush=True)
    for missing in sorted(COMPATIBILITIES - compat):
        problems += 1
        print(f'FAIL corpus: no change is {missing}', flush=True)
    sample = rel(os.path.join(CORPUS, 'line-price'))
    for args in INVALID:
        args = [a.replace('{case}', sample) for a in args]
        result = run([FORTISC, 'diff'] + args)
        ok = result.returncode == 2 and not result.stdout
        problems += not ok
        rows.append({'invocation': args, 'status': result.returncode, 'ok': ok})
        print(f"{'PASS' if ok else 'FAIL'} invocation {' '.join(args) or '(none)'}: exit {result.returncode}", flush=True)
    if '--json' in argv:
        Path(ROOT, 'build').mkdir(exist_ok=True)
        Path(ROOT, 'build', 'diff.json').write_text(json.dumps({'rule': 'PROG-PRD-03', 'kinds': sorted(map(list, seen)), 'rows': rows}, indent=1) + '\n', encoding='utf-8', newline='')
    print('diff check: ' + ('OK' if problems == 0 else 'FAILED'))
    return int(bool(problems))


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
