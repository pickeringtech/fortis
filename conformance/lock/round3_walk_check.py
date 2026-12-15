#!/usr/bin/env python3
"""D-1482/D-1487: bounded command refusals for unreadable or nonregular package entries.

The generated filesystem cases cannot be committed as package fixtures. Every command
must refuse with one record at the owning manifest, before reading an included entry.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import hostcmd  # noqa: E402  (how this host bounds a child; D-1789)
import chains  # noqa: E402  (a command that builds natively holds the step's native builds: chains.holding)


def run(argv, timeout):
    """A command's result; one that builds natively holds the step's native builds while it runs."""
    with chains.holding(argv):
        return subprocess.run(argv, cwd=ROOT, text=True, capture_output=True, timeout=timeout, encoding='utf-8')



def expected_record(file, code='E-NAM-001', source=False, entry=''):
    # a refused package entry is named (X-1366)
    # a record's file, and the manifest refusal's message that quotes it, use `/` on every host (D-2200)
    shown = file.relative_to(ROOT).as_posix() if file.is_relative_to(ROOT) else file.as_posix()
    lock = code == 'E-NAM-020'
    return {'code': code, 'file': shown, 'line': 1, 'column': 1, 'severity': 'error',
            'status': 'violated', 'class': 'Names and modules',
            # a refused package entry is a malformed package, LR 4.1's manifest rule (LANG-04-10; D-1762)
            'rule': 'PROG-ARC-04' if lock else 'LANG-04-01' if source else 'LANG-04-10',
            'message': ('the lockfile cannot be read: cannot read fortis.lock' if lock else
                        'cannot read source: not a regular file' if source else
                        f'{shown}: cannot read package entry' + (f' {entry}' if entry else '')),
            'fields': {'name': 'fortis.lock' if lock else '', 'candidates': []}}


def assert_refusal(result, expected):
    records = []
    for line in (result.stdout + '\n' + result.stderr).splitlines():
        try:
            record = json.loads(line)
        except ValueError:
            continue
        if isinstance(record, dict) and 'code' in record:
            records.append(record)
    assert result.returncode == 1 and records == [expected], (result.returncode, records, expected, result.stderr)


def run_snapshot(argv, source, *, linked=False):
    """One FIFO write supplies the entire command; removing it before EOF exposes any second read. A command that builds
    natively takes the step's native builds before its writer starts, so the writer's deadline is the command's."""
    with chains.holding(argv):
        return snapshot_run(argv, source, linked=linked)


def snapshot_run(argv, source, *, linked=False):
    pipe = source.with_name('snapshot.pipe') if linked else source
    os.mkfifo(pipe)
    if linked:
        source.symlink_to(pipe)
    snapshot = 'func main() {}\ntest "snapshot" { expect true }\n'
    writer = subprocess.Popen([*hostcmd.deadline('30s'), 'python3', '-c',
        'import os,sys; f=open(sys.argv[1], "w"); '
        f'f.write({snapshot!r}); '
        'f.flush(); os.unlink(sys.argv[1]); f.close()', str(pipe)],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8')
    hostcmd.watch(writer, 30)
    try:
        result = subprocess.run(argv, cwd=ROOT, text=True, capture_output=True, timeout=30, encoding='utf-8')
        assert result.returncode == 0, (argv, result.returncode, result.stdout, result.stderr)
        out, err = writer.communicate(timeout=5)
        assert writer.returncode == 0, (writer.returncode, out, err)
        return result
    finally:
        if writer.poll() is None:
            writer.terminate()
            writer.communicate(timeout=5)
        source.unlink(missing_ok=True)
        pipe.unlink(missing_ok=True)


def self_test():
    from copy import deepcopy
    for expected in (expected_record(Path('/tmp/app/project.yaml')),
                     expected_record(Path('/tmp/app/fortis.lock'), 'E-NAM-020'),
                     expected_record(Path('/tmp/zero.ft'), source=True)):
        def result(record, status=1):
            return subprocess.CompletedProcess([], status, json.dumps(record) + '\n', '')
        assert_refusal(result(expected), expected)
        for key in expected:
            for missing in (False, True):
                broken = deepcopy(expected)
                if missing:
                    del broken[key]
                else:
                    broken[key] = {} if isinstance(broken[key], dict) else 'corrupted'
                try:
                    assert_refusal(result(broken), expected)
                except AssertionError:
                    pass
                else:
                    raise AssertionError(f'accepted corrupted {key}, missing={missing}')
        for status in (0, 2):
            try:
                assert_refusal(result(expected, status), expected)
            except AssertionError:
                pass
            else:
                raise AssertionError(f'accepted exit {status}')


def main():
    self_test()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT / 'compiler/target/release/fortisc')
    args = parser.parse_args()
    commands = [(ROOT / 'bin/fortis', command) for command in ('check', 'run', 'test', 'build', 'lock')]
    commands += [(args.binary.resolve(), command) for command in ('check', 'vm', 'test', 'build', 'native', 'lock')]
    passed = 0
    with tempfile.TemporaryDirectory(prefix='round3-walk-', dir=ROOT / 'build') as tmp:
        base = Path(tmp)
        for dependency in (False, True):
            for kind in ('loop', 'file', 'directory', 'zero', 'fifo', 'linked_fifo', 'manifest_zero', 'manifest_fifo'):
                with tempfile.TemporaryDirectory(dir=base) as case:
                    case = Path(case)
                    root, dep = case / 'app', case / 'dep'
                    for directory, name in ((root, 'app'), (dep, 'dep')):
                        (directory / 'src').mkdir(parents=True)
                        (directory / 'project.yaml').write_text(f'name: {name}\nversion: 1\n' + ('dependencies:\n  dep: "1"\n' if name == 'app' else ''), encoding='utf-8', newline='')
                        (directory / 'src/main.ft').write_text('func main() {}\n', encoding='utf-8', newline='')
                    owner = dep if dependency else root
                    entry = owner / ('project.yaml' if kind.startswith('manifest_') else 'src/bad.ft')
                    if kind.startswith('manifest_'):
                        entry.unlink()
                    if kind == 'loop':
                        entry.symlink_to('bad.ft')
                    elif kind in ('zero', 'manifest_zero'):
                        entry.symlink_to('/dev/zero')
                    elif kind in ('fifo', 'manifest_fifo'):
                        os.mkfifo(entry)
                    elif kind == 'linked_fifo':
                        os.mkfifo(case / 'pipe')
                        entry.symlink_to(case / 'pipe')
                    elif kind == 'directory':
                        entry.mkdir(); entry.chmod(0)
                    else:
                        entry.write_text('value', encoding='utf-8', newline=''); entry.chmod(0)
                    try:
                        if kind in ('file', 'directory') and os.geteuid() == 0:
                            print(f'SKIP {kind}: root bypasses mode permissions')
                            continue
                        for binary, command in commands:
                            argv = [str(binary), command, str(root)]
                            if command not in ('lock', 'native'):
                                argv += ['--format', 'json']
                            if command == 'build':
                                argv += ['--out', str(case / 'program')]
                            if command == 'native':
                                argv += ['--tests']
                            out = run(argv, 30)
                            # the manifest is read before the walk, which names what it refuses
                            named = '' if kind.startswith('manifest_') else 'src/bad.ft'
                            assert_refusal(out, expected_record(owner / 'project.yaml', entry=named))
                            assert not (case / 'program').exists()
                            assert not (root / 'fortis.lock').exists()
                            passed += 1
                            print(f'PASS {binary.name} {command} {"dependency" if dependency else "root"} {kind}', flush=True)
                    finally:
                        if kind in ('file', 'directory'):
                            entry.chmod(0o700)
        # Direct source operands are checked before package discovery and DI reads, too.
        source_commands = [(ROOT / 'bin/fortis', command) for command in
                           ('check', 'run', 'test', 'build', 'effects', 'view', 'fmt')]
        source_commands += [(args.binary.resolve(), command) for command in
                            ('check', 'run', 'vm', 'test', 'build', 'native', 'effects', 'parse',
                             'mir', 'ir', 'syntax', 'elaborate', 'decls', 'cfg', 'summaries', 'validate',
                             'view', 'fmt', 'dev')]
        for package in (False, True):
            # LR 4.1 keeps package-entry rules: FIFOs under src/ are refused by the package walk above.
            # X-1138 accepts a FIFO as a standalone source operand, whose snapshot every phase must retain.
            kinds = ('zero', 'null', 'directory') + (() if package else ('fifo', 'linked_fifo'))
            for kind in kinds:
                with tempfile.TemporaryDirectory(dir=base) as case:
                    folder = Path(case)
                    if package:
                        (folder / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
                        (folder / 'src').mkdir()
                    source = folder / ('src/x.ft' if package else 'x.ft')
                    if kind in ('zero', 'null'):
                        source.symlink_to('/dev/' + kind)
                    elif kind == 'directory':
                        source.mkdir()
                    for binary, command in source_commands:
                        argv = [str(binary), command, str(source), '--format', 'json']
                        if command == 'build':
                            argv += ['--out', str(folder / 'program')]
                        if command == 'native':
                            argv += ['--tests']
                        if command == 'dev':
                            argv += ['--ir-size']
                        if kind in ('fifo', 'linked_fifo'):
                            run_snapshot(argv, source, linked=kind == 'linked_fifo')
                            (folder / 'program').unlink(missing_ok=True)
                        else:
                            out = run(argv, 10)
                            assert_refusal(out, expected_record(source, source=True))
                            assert not (folder / 'program').exists()
                        passed += 1
                        print(f'PASS {binary.name} {command} {"package" if package else "standalone"} source {kind}', flush=True)
                    script = folder / 'session.json'
                    script.write_text(json.dumps([{'op': 'open', 'source': str(source)}]), encoding='utf-8', newline='')
                    argv = [str(args.binary.resolve()), 'dev', '--script', str(script)]
                    if kind in ('fifo', 'linked_fifo'):
                        out = run_snapshot(argv, source, linked=kind == 'linked_fifo')
                        events = [json.loads(line) for line in out.stdout.splitlines() if line.startswith('{')]
                        assert [event.get('event') for event in events] == ['op', 'generation'], events
                        assert events[1].get('source') == str(source), events
                        passed += 1
                        continue
                    out = run(argv, 30)
                    events = [json.loads(line) for line in out.stdout.splitlines() if line.startswith('{')]
                    refusals = [event for event in events if event.get('event') == 'rejected']
                    assert out.returncode == 0 and len(refusals) == 1 and refusals[0].get('diagnostics') == [
                        'E-NAM-001 1:1 cannot read source: not a regular file'], (out.stdout, out.stderr)
                    passed += 1
                    print(f'PASS fortisc dev embedded {"package" if package else "standalone"} source {kind}', flush=True)
        for source in (Path('/dev/null'), Path('/dev/zero')):
            for binary in (ROOT / 'bin/fortis', args.binary.resolve()):
                out = subprocess.run([str(binary), 'check', str(source), '--format', 'json'],
                                     cwd=ROOT, text=True, capture_output=True, timeout=10, encoding='utf-8')
                assert_refusal(out, expected_record(source, source=True))
                passed += 1
                print(f'PASS {binary.name} check direct device {source}', flush=True)
        for kind in ('zero', 'fifo', 'loop'):
            with tempfile.TemporaryDirectory(dir=base) as case:
                root = Path(case)
                (root / 'src').mkdir()
                (root / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
                (root / 'src/main.ft').write_text('func main() {}\n', encoding='utf-8', newline='')
                lock = root / 'fortis.lock'
                if kind == 'fifo':
                    os.mkfifo(lock)
                else:
                    lock.symlink_to('/dev/zero' if kind == 'zero' else 'fortis.lock')
                for binary, command in commands:
                    for flags in ([[], ['--check']] if command == 'lock' else [[]]):
                        argv = [str(binary), command, str(root), '--format', 'json', *flags]
                        if command == 'build':
                            argv += ['--out', str(root / 'program')]
                        if command == 'native':
                            argv += ['--tests']
                        out = run(argv, 30)
                        assert_refusal(out, expected_record(lock, 'E-NAM-020'))
                        assert not (root / 'program').exists()
                        passed += 1
                        print(f'PASS {binary.name} {command} {flags} lock {kind}', flush=True)
    print(f'round3 package walk: {passed} command cases passed')


if __name__ == '__main__':
    import sys
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'tools'))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    main()
