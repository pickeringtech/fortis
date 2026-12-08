"""Run the HTML corpus through ordinary core elaboration on all three backends.

The Rust host harness adds a MIR-only print wrapper around each unchanged checked
render() function. The Python host reads the returned value's private field. No
Fortis source gets a public markup accessor or unchecked constructor.
"""
from pathlib import Path
import os
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import hostcmd  # noqa: E402  (how this host bounds a child; D-1789)
CASES = ('phrasing', 'flow', 'body', 'items', 'rows', 'injection', 'order', 'hygiene', 'fragments', 'widening')


def harness_command(root=ROOT, environ=None):
    """The Rust harness over `root`: Cargo builds it from this checkout and runs it, or, in a gate whose toolchain CI's
    build job delivered (gate.py --toolchain), the harness that came with it runs. Cargo would compile the whole
    compiler again there, about 6 minutes on one core (D-2269)."""
    environ = os.environ if environ is None else environ
    built = Path(root) / 'compiler/target/release/examples/html_evidence'
    if environ.get('FORTIS_DELIVERED_TOOLCHAIN') == '1' and built.is_file():
        return [str(built), str(root)]
    return ['cargo', 'run', '--release', '--offline', '--manifest-path', str(Path(root) / 'compiler/Cargo.toml'),
            '-p', 'fortisc', '--example', 'html_evidence', '--', str(root)]


def check():
    output = ROOT / 'build/html-evidence'
    output.mkdir(parents=True, exist_ok=True)
    log = output / 'harness.log'
    harness = [*hostcmd.deadline('20m'), *harness_command()]
    with log.open('wb') as stream:
        if hostcmd.timeout_tool() is None:
            # no `timeout` wrapper (Windows, or a POSIX host without one; D-2211): Python's own deadline, reported
            # as the wrapper reports its own
            try:
                result = subprocess.run(harness, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT, timeout=1200)
            except subprocess.TimeoutExpired:
                result = subprocess.CompletedProcess(harness, 124)
        else:
            result = subprocess.run(harness, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT)
    if result.returncode:
        return [{'path': log.relative_to(ROOT).as_posix(), 'kind': 'html', 'agree': False,
                 'problems': [f'HTML harness exit {result.returncode}; see {log}'], 'audit': ''}]
    from interpreter.eval import Interpreter
    from checker.check import check_source
    import names
    import parser
    lib = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))
    rows = []
    for name in CASES:
        path = ROOT / 'conformance/programs' / f'html_b2_{name}.ft'
        source = path.read_text(encoding='utf-8')
        problems = []
        records = check_source(lib, source, str(path))
        if records:
            problems.append(f'Python checker: {records}')
        else:
            runtime = Interpreter(source, str(path))
            head, body = runtime.funcs['render']
            value = runtime.call(head, body, [], None, None)
            expected = (value.fields['content'] + '\n').encode('utf-8')
            (output / f'{name}.interpreter').write_bytes(expected)
            for backend in ('vm', 'native'):
                actual = (output / f'{name}.{backend}').read_bytes()
                if actual != expected:
                    problems.append(f'{backend} bytes differ: {actual!r} != {expected!r}')
        rows.append({'path': path.relative_to(ROOT).as_posix(), 'kind': 'html',   # `/` on every host (D-2200)
                     'agree': not problems, 'problems': problems, 'audit': ''})
    return rows


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    rows = check()
    for row in rows:
        print(('PASS ' if row['agree'] else 'FAIL ') + row['path'])
        for problem in row['problems']:
            print('  ' + problem)
    raise SystemExit(0 if rows and all(row['agree'] for row in rows) else 1)
