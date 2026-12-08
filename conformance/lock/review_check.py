"""F1 end-to-end regressions; invoked by lock_check and usable independently.

Its four parts (this review, round2_check, round3_check, round3_walk_check) each work in temporary directories of their
own, so they run at once, in worker processes (conformance/tools/parallel.py), and each part's output is written in
the parts' order, as when they ran one after another: a part that fails ends the run at its place. Within a part, the
two checkers' read-only runs of one check, and a program's interpreter, VM and native runs, go at once; a command that
builds natively holds the step's native builds (chains.holding), so that no two build a crate of one name at once."""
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
import chains  # noqa: E402
import parallel  # noqa: E402


def read_only(command_name, options):
    """Whether a command only reads the package (check, lock --check), so both checkers may run it at once."""
    return command_name == 'check' or (command_name == 'lock' and '--check' in options)


def run_program(args):
    """A backend's run of a program; a native build holds the step's native builds."""
    with chains.holding(args):
        return subprocess.run(args, capture_output=True, text=True, timeout=180, encoding='utf-8')


def review():
    count = 0
    def require(ok, label, detail=''):
        nonlocal count
        count += 1
        if not ok:
            raise AssertionError(f'{label}: {detail}')
        print('PASS ' + label, flush=True)

    def agree(label, command_name, path, codes=(), *options):
        runs = [(tool, (command_name, '--format', 'json', *options, path)) for tool in (FORTIS, FORTISC)]
        results = parallel.run_all(lambda run: command(run[0], *run[1]), runs, 2 if read_only(command_name, options) else 1)
        require(results[0][:2] == results[1][:2], label + ' records', results)
        require([r['code'] for r in results[0][1] if r['severity'] != 'warning'] == list(codes), label + ' codes', results)
        require(results[0][0] == (1 if codes else 0), label + ' status', results)
        return results[0]

    def writers(app):
        require(command(FORTIS, 'lock', app)[0] == 0, 'Python writes lock')
        data = (app / 'fortis.lock').read_bytes()
        require(command(FORTISC, 'lock', app)[0] == 0, 'Rust writes lock')
        require(data == (app / 'fortis.lock').read_bytes(), 'writer bytes match')
        return data

    def backends(app, output=None, refused=None):
        binary = app.parent / 'review-program'
        if binary.exists(): binary.unlink()
        commands = [FORTIS + ['run', str(app)], FORTISC + ['vm', str(app), '--stdout'], FORTIS + ['build', str(app), '--out', str(binary)]]
        for args, r in zip(commands, parallel.run_all(run_program, commands, 3)):
            require((r.returncode != 0 and refused in r.stdout + r.stderr) if refused else r.returncode == 0, 'backend ' + args[0] + ' ' + args[1], r.stdout + r.stderr)
            if not refused and 'build' not in args:
                require(r.stdout == output, 'backend output', r.stdout)
        if not refused:
            r = subprocess.run([str(binary)], capture_output=True, text=True, timeout=30, encoding='utf-8')
            require(r.returncode == 0 and r.stdout == output, 'native output', r.stdout + r.stderr)
        else:
            require(not binary.exists(), 'refusal creates no native binary')

    cases = json.loads((ROOT / 'conformance/lock/review/cases.json').read_text(encoding='utf-8'))
    with tempfile.TemporaryDirectory(prefix='fortis-review-') as tmp:
        base = Path(tmp)
        shutil.copytree(ROOT / 'conformance/lock/review', base, dirs_exist_ok=True)
        app, dep = base / 'app', base / 'dep'
        writers(app)
        agree('fresh check', 'check', app)
        agree('fresh lock', 'lock', app, (), '--check')
        backends(app, '1\n')
        for name in cases['digest_paths']:
            f = dep / name
            f.parent.mkdir(parents=True, exist_ok=True)
            original = f.read_bytes() if f.exists() else None
            if original is None: f.write_text('// digest input\n' if f.suffix == '.ft' else 'input\n', encoding='utf-8', newline='')
            writers(app)
            f.write_bytes(f.read_bytes() + b'\n')
            agree(name + ' check', 'check', app, ('E-NAM-021',))
            agree(name + ' lock', 'lock', app, ('E-NAM-021',), '--check')
            if name == 'src/build/value.ft': backends(app, refused='E-NAM-021')
            if original is None: f.unlink()
            else: f.write_bytes(original)
        writers(app)
        # Invalid names cannot live in git; generate their exact byte spellings from the case table.
        for name in cases['invalid_names']:
            raw = os.fsencode(dep) + b'/' + name.encode().replace(b'-ff', b'\xff')
            with open(raw, 'wb') as f: f.write(b'// invalid name\n')
            agree(name + ' check', 'check', app, ('E-NAM-001',))
            agree(name + ' lock write', 'lock', app, ('E-NAM-001',))
            agree(name + ' lock verify', 'lock', app, ('E-NAM-001',), '--check')
            os.unlink(raw)
        work = base / 'work'
        # A valid-format lock lets --check exercise graph refusal too.
        (work / 'fortis.lock').write_bytes((app / 'fortis.lock').read_bytes())
        for action, opts in [('check', ()), ('lock', ()), ('lock', ('--check',))]:
            agree('conflicting root ' + action + str(opts), action, work, ('E-NAM-001',), *opts)
        backends(work, refused='E-NAM-001')
        agree('conflict lexical lock path', 'lock', base / 'app/../work', ('E-NAM-001',))
        (work / 'fortis.lock').unlink()
        agree('conflict before lock exists', 'lock', base / 'app/../work', ('E-NAM-001',), '--check')
        (work / 'fortis.lock').write_bytes((app / 'fortis.lock').read_bytes())
        manifest = work / 'project.yaml'
        original = manifest.read_text(encoding='utf-8')
        manifest.write_text(original.replace('  app: "1.0.0"', '  bridge: "1"'), encoding='utf-8', newline='')
        bridge = base / 'bridge'
        bridge.mkdir()
        (bridge / 'project.yaml').write_text('name: bridge\nversion: 1\ndependencies:\n  app: "1.0.0"\n', encoding='utf-8', newline='')
        for action, opts in [('check', ()), ('lock', ()), ('lock', ('--check',))]:
            agree('transitive conflict ' + action + str(opts), action, work, ('E-NAM-001',), *opts)
        manifest.write_text(original, encoding='utf-8', newline='')
        # Same-directory cycles are legal and pin the directory actually loaded.
        (base / 'app@1.0.0').rename(base / 'unused')
        (base / 'app@1.0.0').symlink_to(work, target_is_directory=True)
        writers(work)
        agree('same-directory cycle', 'check', work)
        agree('same-directory cycle lock', 'lock', work, (), '--check')
        backends(work, '2\n')
        # The exported entry still serves its consumer after formatting.
        for name in ('caps.minter', 'bad.caps.dependency'):
            shutil.copytree(ROOT / 'conformance/packages' / name, base / name)
        consumer = base / 'bad.caps.dependency'
        backends(base / 'caps.minter', 'minted\n')
        backends(consumer, refused='E-EFF-010')
        before = agree('consumer before formatting', 'check', consumer, ('E-EFF-010', 'E-EFF-010'),)
        r = command(FORTIS, 'fmt', '--write', base / 'caps.minter/src/lib.ft')
        require(r[0] == 0, 'exported entry formats', r)
        after = agree('consumer after formatting', 'check', consumer, ('E-EFF-010', 'E-EFF-010'),)
        require(before[:2] == after[:2], 'formatting preserves consumer records', (before, after))
        backends(base / 'caps.minter', 'minted\n')
        backends(consumer, refused='E-EFF-010')
    agree('lexical path', 'check', cases['path_argument'], ('E-NAM-001',))
    print(f'package review: {count} checks passed')
    return 0


PARTS = ('review', 'round2', 'round3', 'walk')


def part(name):
    """One part, in a worker: (what it printed, its status, the traceback of what it raised or None)."""
    import contextlib
    import io
    import traceback
    sys.path.insert(0, str(ROOT / 'conformance/lock'))
    out = io.StringIO()
    try:
        with contextlib.redirect_stdout(out):
            if name == 'review':
                status = review()
            elif name == 'round2':
                import round2_check
                status = round2_check.main()
            elif name == 'round3':
                import round3_check
                status = round3_check.main()
            else:
                import round3_walk_check
                round3_walk_check.main()
                status = 0
        return out.getvalue(), status, None
    except BaseException:  # noqa: BLE001  (written at the part's place, as the run that stopped there wrote it)
        return out.getvalue(), None, traceback.format_exc()


def main():
    # the parts at once (`--jobs N` or the gate's FORTIS_JOBS), each one's output in the parts' order; a part that
    # raised, or a round that failed, ends the run there, as it did when they ran one after another
    for name, (out, status, error) in zip(PARTS, parallel.ordered(part, PARTS, min(len(PARTS), parallel.jobs()), processes=True)):
        sys.stdout.write(out)
        sys.stdout.flush()
        if error is not None:
            sys.stderr.write(error)
            return 1
        if name != 'walk' and status:
            return status
    return 0


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
