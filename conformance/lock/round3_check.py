"""H: refuse ambiguous paths and preserve a linked library while formatting."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
FORTIS = [sys.executable, '-I', str(ROOT / 'bin/fortis')]
FORTISC = [str(ROOT / 'compiler/target/release/fortisc')]



def expected_path_record(path):
    """The complete LR 4.1 refusal, independent of either command's implementation."""
    supplied = str(path if path.is_absolute() else ROOT / path)
    normal = os.path.abspath(path)
    # a record's file is written with `/` on every host; the message and fields keep the host's spelling (D-2200)
    file = Path(normal).relative_to(ROOT).as_posix() if Path(normal).is_relative_to(ROOT) else normal.replace(os.sep, '/')
    return {'code': 'E-NAM-001', 'file': file, 'line': 1, 'column': 1,
            'severity': 'error', 'status': 'violated', 'class': 'Names and modules',
            'rule': 'LANG-04-01',
            'message': f'path `{supplied}` and lexical path `{normal}` name different files',
            'fields': {'name': supplied, 'candidates': [normal]}}


def assert_refusal(result, expected):
    records = [json.loads(line) for line in (result.stdout + '\n' + result.stderr).splitlines()
               if line.startswith('{') and '"code"' in line]
    assert result.returncode == 1 and records == [expected], (result.returncode, records, expected, result.stderr)


def self_test():
    """Every field matters, and an ordinary directory-load refusal is not an identity guard."""
    from copy import deepcopy
    expected = expected_path_record(Path('/tmp/app/src/hole/../target'))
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
    broken = dict(expected, message='cannot read manifest')
    try:
        assert_refusal(result(broken), expected)
    except AssertionError:
        pass
    else:
        raise AssertionError('accepted directory load failure in place of identity guard')
    for status in (0, 2):
        try:
            assert_refusal(result(expected, status), expected)
        except AssertionError:
            pass
        else:
            raise AssertionError(f'accepted exit {status}')


def main():
    self_test()
    count = 0

    def run(tool, *args):
        import chains
        with chains.holding(tool + list(args)):       # a native build holds the step's native builds
            return subprocess.run(tool + list(map(str, args)), cwd=ROOT, capture_output=True,
                                  text=True, timeout=180, encoding='utf-8')

    def require(ok, label, detail=''):
        nonlocal count
        count += 1
        if not ok:
            raise AssertionError(f'{label}: {detail}')
        print('PASS ' + label, flush=True)

    def codes(result):
        return [json.loads(line)['code'] for line in (result.stdout + result.stderr).splitlines()
                if line.startswith('{') and '"code"' in line
                and json.loads(line).get('severity') != 'warning']

    with tempfile.TemporaryDirectory(prefix='fortis-round3-paths-') as tmp:
        base = Path(tmp)
        app = base / 'app'
        outside = base / 'outside'
        (app / 'src').mkdir(parents=True)
        (outside / 'sub').mkdir(parents=True)
        manifest = 'name: app\nversion: 1\nentry: main\n'
        (app / 'project.yaml').write_text(manifest, encoding='utf-8', newline='')
        (app / 'src/hole').symlink_to(outside / 'sub', target_is_directory=True)
        for p, word in [(app / 'src/main.ft', 'lexical'), (outside / 'main.ft', 'physical')]:
            p.write_text('import fortis.host { Console }\nfunc main(console: Console) {\n'
                         f'  console.print("{word}")\n' + '}\n', encoding='utf-8', newline='')
        files = [app / 'src/main.ft', outside / 'main.ft']
        before = [p.read_bytes() for p in files]
        ambiguous = app / 'src/hole/../main.ft'
        # Every command rejects before inspecting or changing the contents.
        for tool, actions in [(FORTIS, ('check', 'run', 'test', 'build', 'view', 'fmt', 'lock', 'effects')),
                              (FORTISC, ('check', 'run', 'vm', 'test', 'build', 'native', 'view', 'fmt', 'lock', 'effects',
                                         'parse', 'mir', 'ir', 'syntax', 'elaborate', 'decls', 'cfg', 'summaries', 'validate', 'dev'))]:
            for action in actions:
                opts = ['--write'] if action == 'fmt' else ['--out', base / 'never'] if action == 'build' else ['--ir-size'] if action == 'dev' else []
                result = run(tool, action, ambiguous, *opts)
                assert_refusal(result, expected_path_record(ambiguous))
                require(True, tool[-1] + ' ' + action + ' refuses ambiguous file with the complete record')
                # on either stream, as assert_refusal reads it: an analysis command writes its refusal to standard
                # error (D-2040)
                shown = result.stdout + result.stderr
                require(str(ambiguous) in shown and str(files[0]) in shown, action + ' names both paths', shown)
        script = base / 'session.json'
        script.write_text(json.dumps([{'op': 'open', 'source': str(ambiguous)}]), encoding='utf-8', newline='')
        result = run(FORTISC, 'dev', '--script', script)
        events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
        refusals = [event for event in events if event.get('event') == 'rejected']
        expected = expected_path_record(ambiguous)
        require(result.returncode == 0 and len(refusals) == 1 and
                refusals[0].get('diagnostics') == [f"E-NAM-001 1:1 {expected['message']}"],
                'development session refuses ambiguous embedded source', result.stdout + result.stderr)
        require(before == [p.read_bytes() for p in files], 'neither file changed')
        require(not (base / 'never').exists(), 'no native output created')
        # Directory operands, including lock writing, have the same identity guard.
        (app / 'src/target').mkdir()
        (outside / 'target').mkdir()
        for tool in (FORTIS, FORTISC):
            target = app / 'src/hole/../target'
            result = run(tool, 'lock', target)
            assert_refusal(result, expected_path_record(target))
            require(True, 'lock refuses ambiguous directory and names both paths')

        for kind in ('mirror', 'tool', 'decoy', 'directory'):
            folder = base / kind
            for name in ('caps.minter', 'bad.caps.dependency'):
                shutil.copytree(ROOT / 'conformance/packages' / name, folder / name)
            package = folder / 'caps.minter'
            source = package / 'src/lib.ft'
            # Canonical layout may omit an explicit Void result; compare with direct formatting.
            canonical = run(FORTISC, 'fmt', '--write', source)
            require(canonical.returncode == 0, 'direct library format', canonical.stdout + canonical.stderr)
            original = source.read_bytes()
            if kind in ('mirror', 'directory'):
                (package / 'mirror').symlink_to('src', target_is_directory=True)
                path = package if kind == 'directory' else package / 'mirror/lib.ft'
            elif kind == 'tool':
                path = package / 'tool.ft'
                path.symlink_to('src/lib.ft')
            else:
                decoy = folder / 'trap'
                (decoy / 'src').mkdir(parents=True)
                (decoy / 'project.yaml').write_text('name: trap\nversion: 1\nentry: link\n', encoding='utf-8', newline='')
                path = decoy / 'src/link.ft'
                path.symlink_to(source)
            for tool in (FORTIS, FORTISC):
                result = run(tool, 'fmt', '--write', path)
                require(result.returncode == 0, kind + ' formats', result.stdout + result.stderr)
                require(source.read_bytes() == original, kind + ' preserves library bytes')
                result = run(tool, 'check', folder / 'bad.caps.dependency')
                require(codes(result) == ['E-EFF-010', 'E-EFF-010'], kind + ' preserves authority refusal',
                        result.stdout + result.stderr)

        legacy = base / 'legacy'
        (legacy / 'src/sub').mkdir(parents=True)
        (legacy / 'project.yaml').write_text(manifest + 'architecture:\n  style: hexagonal\n  "domain": []\n', encoding='utf-8', newline='')
        source = legacy / 'src/main.ft'
        source.write_text('import fortis.host { Host }\nfunc main(args: List[String]) Void {\n'
                          '  let caps = Host.capabilities()\n  caps.console.print("legacy")\n}\n', encoding='utf-8', newline='')

        def backends(label):
            binary = base / 'legacy-bin'
            result = run(FORTIS, 'build', legacy, '--out', binary)
            require(result.returncode == 0, label + ' builds', result.stdout + result.stderr)
            for tool, args in [(FORTIS, ['run', legacy]), (FORTISC, ['vm', legacy, '--stdout']),
                               ([str(binary)], [])]:
                result = run(tool, *args)
                require(result.returncode == 0 and result.stdout == 'legacy\n',
                        label + ' backend output', result.stdout + result.stderr)

        # A quoted indented key is identical to its plain spelling, including duplicates.
        config = legacy / 'project.yaml'
        valid = config.read_text(encoding='utf-8')
        config.write_text(valid + '  domain: []\n', encoding='utf-8', newline='')
        # The tools print a path under the working directory relative to it, as the gate's private TMPDIR is.
        shown = config.relative_to(ROOT).as_posix() if config.is_relative_to(ROOT) else config.as_posix()   # D-2200
        # the record sits at the repeated key's line, under the manifest rule (LR 4.1, LANG-04-10; X-1229, D-1910)
        expected = {'class': 'Names and modules', 'code': 'E-NAM-001', 'column': 1,
                    'fields': {'candidates': [], 'name': ''}, 'file': shown, 'line': len(valid.splitlines()) + 1,
                    'message': f'{shown}: duplicate architecture key `domain`', 'rule': 'LANG-04-10',
                    'severity': 'error', 'status': 'violated'}
        for tool in (FORTIS, FORTISC):
            result = run(tool, 'check', legacy, '--format', 'json')
            assert_refusal(result, expected)
            require(True, tool[-1] + ' refuses duplicate quoted architecture key')
        config.write_text(valid, encoding='utf-8', newline='')
        backends('before formatting')
        result = run(FORTISC, 'fmt', '--write', legacy / 'src/sub/../main.ft')
        require(result.returncode == 0 and 'Host.capabilities' not in source.read_text(encoding='utf-8'),
                'parent components migrate entry', result.stdout + result.stderr)
        backends('after formatting')
    print(f'round3 paths: {count} checks passed', flush=True)
    return 0


if __name__ == '__main__':
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'tools'))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
