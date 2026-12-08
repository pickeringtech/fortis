"""G1: link paths, unreadable entries and excluded names across the real commands."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
from package_pins_check import FORTIS, FORTISC, command


def read_only(action, options):
    """Whether a command only reads the package (check, lock --check), so both checkers may run it at once."""
    return action == 'check' or (action == 'lock' and '--check' in options)


def run_program(args):
    """A backend's run of a program; a native build holds the step's native builds (chains.holding)."""
    import chains
    with chains.holding(args):
        return subprocess.run(args, capture_output=True, text=True, timeout=180, encoding='utf-8')


def main():
    import parallel
    count = 0
    def require(ok, label, detail=''):
        nonlocal count
        count += 1
        if not ok:
            raise AssertionError(f'{label}: {detail}')
        print('PASS ' + label, flush=True)

    def agree(label, action, path, codes=(), *options):
        runs = [(tool, (action, '--format', 'json', *options, path)) for tool in (FORTIS, FORTISC)]
        results = parallel.run_all(lambda run: command(run[0], *run[1]), runs, 2 if read_only(action, options) else 1)
        require(results[0][:2] == results[1][:2], label + ' records', results)
        require([r['code'] for r in results[0][1] if r.get('severity') == 'error'] == list(codes), label + ' codes', results)
        require(results[0][0] == bool(codes), label + ' exit', results)
        return results[0]

    def writers(path):
        require(command(FORTIS, 'lock', path)[0] == 0, 'Python writes ' + str(path))
        before = (path / 'fortis.lock').read_bytes()
        require(command(FORTISC, 'lock', path)[0] == 0, 'Rust writes ' + str(path))
        require(before == (path / 'fortis.lock').read_bytes(), 'identical lock bytes')
        agree('fresh lock', 'lock', path, (), '--check')

    def backends(path, output=None, codes=()):
        binary = base / 'program'
        if binary.exists(): binary.unlink()
        runs = [(FORTIS, 'run', []), (FORTISC, 'vm', ['--stdout']), (FORTIS, 'build', ['--out', str(binary)])]
        ran = parallel.run_all(lambda run: run_program(run[0] + [run[1], str(path)] + run[2]), runs, 3)
        for (tool, action, opts), p in zip(runs, ran):
            detail = p.stdout + p.stderr
            require(p.returncode == bool(codes), action + ' exit', detail)
            if codes:
                records = [json.loads(line) for line in detail.splitlines() if line.startswith('{')]
                require([record['code'] for record in records] == list(codes), action + ' refusal', detail)
            elif action != 'build':
                require(p.stdout == output, action + ' output', detail)
        if codes:
            require(not binary.exists(), 'refusal creates no binary')
        else:
            p = subprocess.run([str(binary)], capture_output=True, text=True, timeout=30, encoding='utf-8')
            require(p.returncode == 0 and p.stdout == output, 'native output', p.stdout + p.stderr)
        tests = [(FORTIS, 'test'), (FORTISC, 'test'), (FORTISC, 'native')]
        tested = parallel.run_all(lambda run: command(run[0], run[1], path, *(['--tests'] if run[1] == 'native' else [])), tests, 3)
        for (tool, action), r in zip(tests, tested):
            require(r[0] == bool(codes), action + ' tests exit', r)
            if codes:
                records = [json.loads(line) for line in r[2].splitlines() if line.startswith('{')]
                require([record['code'] for record in records if 'code' in record] == list(codes), action + ' tests refusal', r)

    with tempfile.TemporaryDirectory(prefix='fortis-round2-') as tmp:
        base = Path(tmp)
        real, alias = base / 'real', base / 'alias'
        shown = alias / 'app/project.yaml'
        if shown.is_relative_to(ROOT):
            shown = shown.relative_to(ROOT)
        for folder in (real, alias):
            shutil.copytree(ROOT / 'conformance/lock/review/app', folder / 'app')
            shutil.copytree(ROOT / 'conformance/lock/review/dep', folder / 'dep')
        shutil.rmtree(alias / 'app')
        (alias / 'app').symlink_to(real / 'app', target_is_directory=True)
        value = alias / 'dep/src/build/value.ft'
        value.write_text('export pure func value() Int => 2\n', encoding='utf-8', newline='')
        app = alias / 'app'
        writers(app)
        agree('alias app', 'check', app)
        backends(app, '2\n')
        agree('alias module', 'check', app / 'src/main.ft')
        backends(app / 'src/main.ft', '2\n')
        # A link followed by .. must select the OS-resolved package, not alias/app.
        (real / 'sub').mkdir()
        (alias / 'link').symlink_to(real / 'sub', target_is_directory=True)
        parent_app = alias / 'link/../app'
        writers(parent_app)
        agree('parent after link', 'check', parent_app)
        agree('file after link', 'check', parent_app / 'src/main.ft')
        backends(parent_app / 'src/main.ft', '1\n')
        external = base / 'external.ft'
        external.symlink_to(real / 'app/src/main.ft')
        agree('external module alias', 'check', external)
        backends(external, '1\n')
        source = real / 'app/src/main.ft'
        original = source.read_text(encoding='utf-8')
        changed = original.replace('  console.print(', '  let wrong: Int = false\n  console.print(')
        require(changed != original, 'type-error mutation changes the fixture')
        source.write_text(changed, encoding='utf-8', newline='')
        agree('file type error after link', 'check', parent_app / 'src/main.ft', ('E-TYP-040',))
        backends(parent_app / 'src/main.ft', codes=('E-TYP-040',))
        source.write_text('import fortis.host { Clock }\n' + original, encoding='utf-8', newline='')
        policy = real / 'app/project.yaml'
        original_policy = policy.read_text(encoding='utf-8')
        policy.write_text(original_policy + 'lint:\n  level: strict\n', encoding='utf-8', newline='')
        agree('file strict import after link', 'check', parent_app / 'src/main.ft', ('E-NAM-007',))
        backends(parent_app / 'src/main.ft', codes=('E-NAM-007',))
        source.write_text(original, encoding='utf-8', newline='')
        policy.write_text(original_policy, encoding='utf-8', newline='')
        # Its diagnostic spelling remains lexical even when that spelling names another file.
        manifest = real / 'app/project.yaml'
        manifest.write_text(manifest.read_text(encoding='utf-8').replace('entry: main', 'entry: missing'), encoding='utf-8', newline='')
        (real / 'app/fortis.lock').unlink()
        r = agree('lexical records after link', 'check', parent_app, ('E-NAM-001',))
        require(r[1][0]['file'] == shown.as_posix(), 'lexical record spelling', r)   # `/` on every host (D-2200)
        manifest.write_text('name: app\nversion: 1\ndependencies:\n  absent: \"1\"\n', encoding='utf-8', newline='')
        for arg in (app, parent_app):
            for opts in ((), ('--check',)):
                r = agree('linked lock refusal', 'lock', arg, ('E-NAM-001',), *opts)
                require(r[1][0]['file'] == shown.as_posix(), 'lock retains lexical spelling', r)
        for kind in ('source', 'file'):
            folder = base / kind
            for name in ('caps.minter', 'bad.caps.dependency'):
                shutil.copytree(ROOT / 'conformance/packages' / name, folder / name)
            lib = folder / 'caps.minter/src/lib.ft'
            if kind == 'source':
                lib.parent.rename(folder / 'source')
                lib.parent.symlink_to(folder / 'source', target_is_directory=True)
            else:
                lib.rename(folder / 'lib.ft')
                lib.symlink_to(folder / 'lib.ft')
            consumer = folder / 'bad.caps.dependency'
            before = agree(kind + ' before fmt', 'check', consumer, ('E-EFF-010', 'E-EFF-010'))
            backends(folder / 'caps.minter', 'minted\n')
            for tool in (FORTIS, FORTISC):
                r = command(tool, 'fmt', '--write', lib)
                require(r[0] == 0, kind + ' formats', r)
            after = agree(kind + ' after fmt', 'check', consumer, ('E-EFF-010', 'E-EFF-010'))
            require(before[:2] == after[:2], kind + ' preserves consumer records')
            backends(folder / 'caps.minter', 'minted\n')
            backends(consumer, codes=('E-EFF-010', 'E-EFF-010'))
        for kind in ('src-loop', 'file-loop', 'dangling', 'build', 'target', '.git', '.hidden'):
            folder = base / kind
            shutil.copytree(ROOT / 'conformance/lock/review/app', folder / 'app')
            shutil.copytree(ROOT / 'conformance/lock/review/dep', folder / 'dep')
            app, dep = folder / 'app', folder / 'dep'
            if kind == 'src-loop':
                shutil.rmtree(app / 'src')
                (app / 'src').symlink_to('src')
            elif kind in ('file-loop', 'dangling'):
                (dep / 'src/loop.ft').symlink_to('loop.ft' if kind == 'file-loop' else 'absent.ft')
            else:
                d = dep / kind / 'nested'
                d.mkdir(parents=True)
                with open(os.fsencode(d) + b'/bad\xff.ft', 'wb') as f:
                    f.write(b'')
            for action, opts in [('check', ()), ('lock', ()), ('lock', ('--check',))]:
                agree(kind + ' ' + action, action, app, ('E-NAM-001',), *opts)
            backends(app, codes=('E-NAM-001',))
    print(f'round2 packages: {count} checks passed', flush=True)
    return 0


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
