"""v0.6 R1-R3: complete package records, lock bytes and shared lock refusals on both commands.

Run after building fortisc. --corpus also checks every package and lock fixture, including
support dependencies without expect.json. Temporary locks use fresh toolchain pins.
"""
import copy
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import package_lock

FORTIS = [sys.executable, '-I', str(ROOT / 'bin/fortis')]
FORTISC = [str(ROOT / 'compiler/target/release/fortisc')]


def command(tool, *args, cwd=ROOT):
    """A toolchain command's (status, records, output); a native build holds the step's native builds (chains.holding)."""
    import chains
    with chains.holding(tool + list(args)):
        p = subprocess.run(tool + list(map(str, args)), cwd=cwd, capture_output=True, text=True, timeout=600, encoding='utf-8')
    records = [json.loads(line) for line in p.stdout.splitlines() if line.startswith('{')]
    return p.returncode, sorted(records, key=lambda r: json.dumps(r, sort_keys=True)), p.stdout + p.stderr


def main(argv):
    failures = []
    total = 0

    def expect(name, ok, detail=''):
        nonlocal total
        total += 1
        print(('PASS ' if ok else 'FAIL ') + name, flush=True)
        if not ok:
            failures.append(name)
            print(detail, flush=True)

    def agree(name, *args, codes=None, corpus=False, ran=None):
        py, rs = ran or (command(FORTIS, *args), command(FORTISC, *args))
        # The corpus contract compares codes, source locations and fields. Automatic
        # corrections remain production-only for some pre-existing type records (D-1403).
        def observation(result):
            return result[0], sorted([{k: v for k, v in r.items() if not (corpus and k == 'correction')} for r in result[1]], key=lambda r: json.dumps(r, sort_keys=True))
        expect(name, observation(py) == observation(rs), repr((py, rs)))
        if codes is not None:
            actual = sorted(r['code'] for r in py[1] if r['severity'] != 'warning')
            expect(name + ' expected codes', actual == sorted(codes), repr(actual))
        return py

    with tempfile.TemporaryDirectory(prefix='fortis-package-pins-') as tmp:
        base = Path(tmp)
        app, dep = base / 'app', base / 'dep'
        for p, manifest in [(app, 'name: app\nversion: 1\ndependencies:\n  dep: "1"\n'), (dep, 'name: dep\nversion: 1\n')]:
            (p / 'src').mkdir(parents=True)
            (p / 'project.yaml').write_text(manifest, encoding='utf-8', newline='')
        (app / 'src/main.ft').write_text('// accept\nexport pure func value() Int => 1\n', encoding='utf-8', newline='')
        path = app / 'fortis.lock'
        py = command(FORTIS, 'lock', '--search', base, app)
        first = path.read_bytes() if path.exists() else b''
        rs = command(FORTISC, 'lock', '--search', base, app)
        expect('lock bytes', py[0] == rs[0] == 0 and first == path.read_bytes(), repr((py, rs)))
        lock = package_lock.Lock.parse(first.decode())
        rows = json.loads((ROOT / 'tests/cases/names/package_pins.json').read_text(encoding='utf-8'))
        for row in rows:
            value = copy.deepcopy(lock)
            kind = row['input']['mutation']
            if path.is_dir(): path.rmdir()
            elif path.exists(): path.unlink()
            if kind == 'missing_pin': value.packages.clear()
            if kind == 'unused_pin': value.packages['unused@1'] = '00'
            if kind == 'root_identity': value.root = 'other@1'
            if kind == 'package_digest': value.packages['dep@1'] = '00'
            if kind in ('compiler_digest', 'stdlib_digest', 'rust_digest'): setattr(value, kind[:-7], 'stale')
            if kind == 'unreadable': path.mkdir()
            elif kind == 'invalid_utf8': path.write_bytes(b'\xff')
            elif kind != 'absent': path.write_text('schema: wrong\n' if kind == 'malformed' else value.render(), encoding='utf-8', newline='')
            expected = row['expect']['codes']
            # check leaves the Rust toolchain pin to build (X-133), and warns at a compiler digest of the lockfile's own
            # compatibility set, which its standard-library pin names (X-1326): lock --check refuses both
            checked = [] if kind in ('rust_digest', 'compiler_digest') else expected
            for label, target in ((' check', app), (' file check', app / 'src/main.ft')):
                result = agree(kind + label, 'check', '--format', 'json', target, codes=checked)
                if kind == 'compiler_digest':
                    warned = [r['code'] for r in result[1] if r['severity'] == 'warning']
                    expect(kind + label + ' warns', warned == ['E-NAM-021'], repr(warned))
            if kind == 'compiler_digest':
                # the warning judges no module: a wrong one is still refused when it is checked on its own (D-2362)
                right = (app / 'src/main.ft').read_bytes()
                (app / 'src/main.ft').write_text('export pure func value() Int => "a"\n', encoding='utf-8', newline='')
                agree(kind + ' file check of a wrong module', 'check', '--format', 'json', app / 'src/main.ft', codes=['E-TYP-040'])
                (app / 'src/main.ft').write_bytes(right)
            agree(kind + ' lock --check', 'lock', '--format', 'json', '--check', app,
                  codes=['E-NAM-020'] if kind == 'absent' else expected)
        if path.exists(): path.unlink()
        # Default DIR and relative DIR must find siblings in the same place as check.
        for tool in (FORTIS, FORTISC):
            result = command(tool, 'lock', cwd=app)
            expect(tool[-1] + ' default directory', result[0] == 0 and path.read_bytes() == first, repr(result))
        # Real two-version graph and execution on every backend, with its freshly generated lock.
        search = base / 'packages'
        shutil.copytree(ROOT / 'conformance/packages', search)
        graph = search / 'acme.app'
        result = command(FORTIS, 'lock', graph)
        expect('two-version graph locked', result[0] == 0, repr(result))
        graph_bytes = (graph / 'fortis.lock').read_bytes()
        result = command(FORTISC, 'lock', graph)
        expect('two-version graph lock bytes', result[0] == 0 and (graph / 'fortis.lock').read_bytes() == graph_bytes, repr(result))
        agree('two-version locked check', 'check', '--format', 'json', graph)
        if '--backends' in argv:
            binary = base / 'application'
            built = command(FORTIS, 'build', graph, '--out', binary)
            expect('locked native build', built[0] == 0, repr(built))
            commands = [('interpreter', FORTIS + ['run', str(graph)]),
                        ('VM', FORTISC + ['vm', str(graph), '--stdout'])]
            if built[0] == 0:
                commands.append(('native', [str(binary)]))
            outputs = []
            for name, args in commands:
                result = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, timeout=120, encoding='utf-8')
                expect('locked graph runs on ' + name, result.returncode == 0, result.stdout + result.stderr)
                outputs.append(result.stdout)
            expect('locked graph backend output', len(outputs) == 3 and outputs[0] == outputs[1] == outputs[2], repr(outputs))
        if '--corpus' in argv:
            # every package's two checks at once (each reads its fixture only); compared and printed in order
            import parallel
            manifests = [m for area in ('packages', 'lock') for m in sorted((ROOT / 'conformance' / area).rglob('project.yaml'))]
            both = lambda m: tuple(command(tool, 'check', '--format', 'json', m.parent) for tool in (FORTIS, FORTISC))  # noqa: E731
            for manifest, ran in zip(manifests, parallel.ordered(both, manifests, parallel.jobs(argv))):
                agree(manifest.parent.relative_to(ROOT).as_posix(), 'check', '--format', 'json', manifest.parent, corpus=True, ran=ran)
    print(f'package pins: {total} checks, {len(failures)} failed', flush=True)
    return bool(failures)


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
