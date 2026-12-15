"""R1-R3: package pins use the production byte framing and refusals."""
import hashlib
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from support import ROOT
import hostcmd
import parser
import resolve

# LANG-04-10: a package tree's names are UTF-8. A name that is not is written here as Python names it, with the
# lone surrogate U+DCFF: on Linux and other POSIX hosts the byte 0xFF (Python's surrogateescape), on Windows, whose
# names are UTF-16, an unpaired surrogate. APFS (macOS) refuses a name that is not UTF-8, so there a package cannot
# hold one and nothing on disk is tested (D-2203); the refusal itself is tested on every host by a listing that
# holds such a name (NonUtf8Names).
NOT_UTF8 = 'bad\udcff'


def not_utf8_file(directory, suffix):
    """Create a file whose name is not UTF-8 in `directory` and return its path, or None where the file system
    refuses such a name."""
    import os
    path = os.path.join(os.fspath(directory), NOT_UTF8 + suffix)
    try:
        with open(path, 'wb') as f:
            f.write(b'a')
    except (OSError, UnicodeError):
        return None
    return path


def skip_without_such_names(test, directory):
    if not_utf8_file(directory, '.probe') is None:
        test.skipTest("this host's file system refuses every name that is not Unicode (APFS refuses one that is not UTF-8), "
                      "so no package holds one")
    import os
    os.unlink(os.path.join(os.fspath(directory), NOT_UTF8 + '.probe'))


class NonUtf8Names(unittest.TestCase):
    """The refusal of a name that is not UTF-8, from a listing that holds one, whatever the host's file system holds."""

    def test_a_listed_name_that_is_not_utf8_is_a_load_refusal(self):
        import os
        import package_lock
        import project

        class Entry:
            name = NOT_UTF8 + '.ft'

        real = os.scandir
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            with patch.object(project.os, 'scandir', lambda base: list(real(base)) + [Entry()]):
                for action in (lambda: project.package_files(tmp), lambda: project.Package(tmp), lambda: package_lock.dir_digest(p)):
                    with self.assertRaisesRegex(project.ManifestError, 'package file names must be UTF-8'):
                        action()


class PackagePins(unittest.TestCase):
    def test_module_checks_keep_lockfile_refusals(self):
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))
        record = {'file': str(ROOT / 'fortis.lock'), 'code': 'E-NAM-020'}
        self.assertEqual(command['_records_for_file']([record], str(ROOT / 'src/main.ft')), [record])

    def test_package_records_use_repository_paths(self):
        from checker import check
        from types import SimpleNamespace
        record = {'file': str(ROOT / 'project.yaml'), 'code': 'E-NAM-001', 'severity': 'error'}
        ps = SimpleNamespace(run=lambda: [record])
        self.assertEqual(check.check_package(ps)[0]['file'], 'project.yaml')

    def test_lock_command_writes_and_checks(self):
        import contextlib
        import io
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))['main']
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'src').mkdir()
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(command(['lock', tmp]), 0)
                self.assertEqual(command(['lock', '--check', tmp]), 0)
                (p / 'fortis.lock').write_text('schema: wrong\n', encoding='utf-8', newline='')
                self.assertEqual(command(['lock', '--check', tmp]), 1)

    def test_standard_set_and_exact_sibling_versions(self):
        import json
        grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
        for path in sorted((ROOT / 'conformance/packages').glob('v06.*')):
            with self.subTest(path=path.name):
                expect = json.loads((path / 'expect.json').read_text(encoding='utf-8'))
                if expect.get('code', '').startswith('E-TYP'):
                    continue
                ps = resolve.PackageSet(str(path), str(path.parent), grammar)
                self.assertEqual([r['code'] for r in ps.records], [expect['code']] if 'code' in expect else [])

    def test_digest_framing_and_exclusions(self):
        import package_lock
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'a').write_bytes(b'hello')
            for name in ('fortis.lock',):
                (p / name).write_bytes(b'ignored')
            for name in ('build', 'target'):
                (p / name).mkdir()
                (p / name / 'a').write_bytes(b'ignored')
            expected = hashlib.sha256(b'a\0' + (5).to_bytes(8, 'big') + b'hello').hexdigest()
            self.assertEqual(package_lock.dir_digest(p), expected)
            (p / 'a.d').write_bytes(b'd')
            (p / 'a-dir').mkdir()
            (p / 'a-dir/z').write_bytes(b'z')
            (p / 'b.ft').write_bytes(b'f')
            (p / 'b').mkdir()
            (p / 'b/x').write_bytes(b'x')
            inputs = [('a', b'hello'), ('a-dir/z', b'z'), ('a.d', b'd'), ('b.ft', b'f'), ('b/x', b'x')]
            framed = b''.join(name.encode() + b'\0' + len(data).to_bytes(8, 'big') + data for name, data in inputs)
            self.assertEqual(package_lock.dir_digest(p), hashlib.sha256(framed).hexdigest())

    def test_parse_render_and_limits(self):
        import package_lock
        lock = package_lock.Lock('app@1', 'compiler', 'library', 'none', {'dep@1': 'aa'})
        self.assertEqual(package_lock.Lock.parse(lock.render()), lock)
        for text, message in [('schema: other\n', 'not a fortis.lock/v1'), ('  x: sha256:a\n', 'indented line'), ('schema: fortis.lock/v1\n', 'no `root`')]:
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, message):
                package_lock.Lock.parse(text)
        with patch.object(package_lock, 'MAX_LOCK_BYTES', 1), self.assertRaisesRegex(ValueError, 'E-LIM-004'):
            package_lock.Lock.parse(lock.render())

    def test_check_does_not_run_toolchain(self):
        import package_lock
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            (p / 'src').mkdir()
            lock = package_lock.Lock('app@1', package_lock.compiler_digest(), package_lock.stdlib_digest(), 'stale', {})
            with patch.object(package_lock, 'rust_digest', side_effect=AssertionError('check ran rustc')):
                self.assertEqual(lock.verify(p, p.parent), [])


def pin_case(test, data, expect):
    import package_lock
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        app, dep = base / 'app', base / 'dep'
        for p, manifest in [(app, 'name: app\nversion: 1\ndependencies:\n  dep: "1"\n'), (dep, 'name: dep\nversion: 1\n')]:
            (p / 'src').mkdir(parents=True)
            (p / 'project.yaml').write_text(manifest, encoding='utf-8', newline='')
        lock, records = package_lock.Lock.compute(app, base)
        test.assertEqual(records, [])
        test.assertEqual(lock.packages, {'dep@1': package_lock.dir_digest(dep)})
        kind = data['mutation']
        if kind == 'missing_pin': lock.packages.clear()
        if kind == 'unused_pin': lock.packages['unused@1'] = '00'
        if kind == 'root_identity': lock.root = 'other@1'
        if kind == 'package_digest': lock.packages['dep@1'] = '00'
        if kind in ('compiler_digest', 'stdlib_digest', 'rust_digest'): setattr(lock, kind[:-7], 'stale')
        path = app / 'fortis.lock'
        if kind == 'unreadable': path.mkdir()
        elif kind == 'invalid_utf8': path.write_bytes(b'\xff')
        elif kind != 'absent': path.write_text('schema: wrong\n' if kind == 'malformed' else lock.render(), encoding='utf-8', newline='')
        records = package_lock.load_records(app, base, 'all')
        test.assertEqual([r['code'] for r in records], expect['codes'])
        if kind == 'rust_digest':
            test.assertEqual(package_lock.load_records(app, base), [])
        if kind in ('fresh', 'absent'):
            test.assertEqual(package_lock.load_records(app, base), [])


from support import table_tests
table_tests(PackagePins, 'names/package_pins.json', pin_case)

class ReviewPackages(unittest.TestCase):
    def test_nested_and_hidden_files_change_digest(self):
        import package_lock
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            for name in ('src/build/value.ft', 'src/target/value.ft', 'src/.hidden.ft', 'tests/.hidden/value.ft', '.settings'):
                f = p / name
                f.parent.mkdir(parents=True, exist_ok=True)
                before = package_lock.dir_digest(p)
                f.write_text('one', encoding='utf-8', newline='')
                self.assertNotEqual(before, package_lock.dir_digest(p), name)
                before = package_lock.dir_digest(p)
                f.write_text('two', encoding='utf-8', newline='')
                self.assertNotEqual(before, package_lock.dir_digest(p), name)

    def test_conflicting_root_identity_is_refused_by_resolver_and_locks(self):
        import package_lock
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            for name, deps in [('work', 'dependencies:\n  app: "1"\n'), ('app@1', '')]:
                p = base / name
                p.mkdir()
                (p / 'project.yaml').write_text('name: app\nversion: 1\n' + deps, encoding='utf-8', newline='')
            root = base / 'work'
            lock, records = package_lock.Lock.compute(root, base)
            self.assertEqual([r['code'] for r in records], ['E-NAM-001'])
            grammar = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
            self.assertEqual(resolve.PackageSet(str(root), str(base), grammar).records, records)
            self.assertEqual(lock.verify(root, base, 'packages'), records)

    def test_non_utf8_names_are_load_refusals(self):
        import os
        import package_lock
        import project
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            skip_without_such_names(self, tmp)
            self.assertIsNotNone(not_utf8_file(tmp, '.txt'))
            for action in (lambda: project.Package(tmp), lambda: package_lock.dir_digest(p), lambda: package_lock.Lock.compute(p, p.parent)):
                with self.assertRaisesRegex(project.ManifestError, 'package file names must be UTF-8'):
                    action()
            import runpy, contextlib, io, json
            command = runpy.run_path(str(ROOT / 'bin/fortis'))['main']
            stream = io.StringIO()
            with contextlib.redirect_stdout(stream):
                self.assertEqual(command(['lock', '--format', 'json', tmp]), 1)
            self.assertEqual(json.loads(stream.getvalue())['code'], 'E-NAM-001')

    def test_diagnostic_paths_normalise_dot_components(self):
        self.assertEqual(resolve.rel(str(ROOT / 'conformance/packages/../packages/bad.export')), 'conformance/packages/bad.export')
        self.assertEqual(resolve.rel('/tmp/a/../b'), '/tmp/b')

class ExportedEntry(unittest.TestCase):
    @unittest.skipUnless(Path(hostcmd.executable(ROOT / 'compiler/target/release/fortisc')).is_file(), 'the production compiler has not been built')
    def test_formatter_preserves_exported_entry(self):
        import subprocess
        import shutil
        import sys
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / 'caps.minter'
            shutil.copytree(ROOT / 'conformance/packages/caps.minter', p)
            result = subprocess.run([sys.executable, str(ROOT / 'bin/fortis'), 'fmt', '--write', str(p / 'src/lib.ft')], capture_output=True, text=True, timeout=60, encoding='utf-8')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            # Inspect formatter output in a unit assertion, not as a source-reading command.
            text = (p / 'src/lib.ft').read_text(encoding='utf-8')
            self.assertIn('export func main(args: List[String])', text)
            self.assertIn('Host.capabilities()', text)

class DigestSymlinks(unittest.TestCase):
    def test_source_root_links_are_hashed_but_nested_directory_links_are_not(self):
        import package_lock
        import project
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            p, source = base / 'app', base / 'source'
            p.mkdir(); source.mkdir()
            (p / 'src').symlink_to(source, target_is_directory=True)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            (source / 'value.ft').write_text('export pure func value() Int => 1\n', encoding='utf-8', newline='')
            first = package_lock.dir_digest(p)
            (source / 'value.ft').write_text('export pure func value() Int => 2\n', encoding='utf-8', newline='')
            self.assertNotEqual(first, package_lock.dir_digest(p))
            self.assertIn('value', project.Package(str(p)).modules)
            first = package_lock.dir_digest(p)
            (source / 'loop').symlink_to(source, target_is_directory=True)
            self.assertEqual(first, package_lock.dir_digest(p))
            (p / 'build').mkdir()
            (p / 'build/ignored.ft').write_text('// ignored\n', encoding='utf-8', newline='')
            self.assertEqual(first, package_lock.dir_digest(p))


def identity_case(test, data, expect):
    import package_lock
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        for name, manifest in data['manifests'].items():
            p = base / name
            p.mkdir()
            (p / 'project.yaml').write_text(manifest, encoding='utf-8', newline='')
        root = base / data['root']
        graph, records = resolve.load_graph(str(root), str(base))
        lock, locked = package_lock.Lock.compute(root, base)
        test.assertEqual(records, locked)
        test.assertEqual([r['code'] for r in records], expect['codes'])
        test.assertEqual(lock.verify(root, base, 'packages'), records)
        if records:
            test.assertEqual(package_lock.load_records(root, base, 'packages', required=True), records)
        if not records:
            test.assertEqual(set(lock.packages), {p.identity for p in graph})


table_tests(ReviewPackages, 'names/package_identity.json', identity_case)


class RoundTwoPackages(unittest.TestCase):
    # POSIX resolves `..` after a link from the link's target, and the package is read there; Windows resolves `..` in
    # the path's text before any link is followed, so there `alias\link\..\app` names `alias\app` for every program,
    # fortisc's reads included, and no package is there (D-2217)
    @unittest.skipIf(os.name == 'nt', "POSIX path resolution: `..` after a link is the parent of the link's target")
    def test_package_set_reads_parent_after_link(self):
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'real/sub').mkdir(parents=True)
            (base / 'alias').mkdir()
            (base / 'alias/link').symlink_to(base / 'real/sub', target_is_directory=True)
            p = base / 'real/app'
            (p / 'src').mkdir(parents=True)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            (p / 'src/value.ft').write_text('export pure func value() Int => 1\n', encoding='utf-8', newline='')
            arg = str(base / 'alias/link/../app')
            self.assertEqual(command['package_set'](arg).root.name, 'app')
            expected = base / 'alias/app'
            if expected.is_relative_to(ROOT):
                expected = expected.relative_to(ROOT)
            self.assertEqual(resolve.rel(arg), expected.as_posix())   # a record's path (D-2200)

    def test_enclosing_package_keeps_linked_source_and_file(self):
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            p = base / 'app'
            p.mkdir()
            (p / 'project.yaml').write_text('name: app\nversion: 1\nentry: lib\nexports: [lib]\n', encoding='utf-8', newline='')
            (base / 'source').mkdir()
            (base / 'source/lib.ft').write_text('export func main(args: List[String]) {}\n', encoding='utf-8', newline='')
            (p / 'src').symlink_to(base / 'source', target_is_directory=True)
            self.assertEqual(command['enclosing_package'](str(p / 'src/lib.ft')), (str(p), 'lib'))
            (p / 'src').unlink()
            (p / 'src').mkdir()
            (p / 'src/lib.ft').symlink_to(base / 'source/lib.ft')
            self.assertEqual(command['enclosing_package'](str(p / 'src/lib.ft')), (str(p), 'lib'))

    def test_enclosing_package_uses_target_only_without_manifest(self):
        import runpy
        enclosing = runpy.run_path(str(ROOT / 'bin/fortis'))['enclosing_package']
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            p = base / 'app'
            (p / 'src').mkdir(parents=True)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            (p / 'src/lib.ft').write_text('export func value() Int => 1\n', encoding='utf-8', newline='')
            (base / 'link.ft').symlink_to(p / 'src/lib.ft')
            self.assertEqual(enclosing(str(base / 'link.ft')), (str(p), 'lib'))
            (p / 'tool.ft').symlink_to(p / 'src/lib.ft')
            self.assertIsNone(enclosing(str(p / 'tool.ft')))

    def test_walk_refuses_root_and_file_loops(self):
        import project, package_lock
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            for name in ('src', 'loop.ft', 'missing.ft'):
                with self.subTest(name=name):
                    f = p / name
                    f.symlink_to('absent' if name == 'missing.ft' else name)
                    for action in (lambda: project.package_files(p), lambda: project.Package(str(p)), lambda: package_lock.dir_digest(p)):
                        with self.assertRaisesRegex(project.ManifestError, 'cannot read package entry'):
                            action()
                    f.unlink()

    def test_non_utf8_names_below_exclusions_are_refused(self):
        import os, project, package_lock
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            skip_without_such_names(self, tmp)
            for folder in ('build/nested', 'target/nested', '.git/nested', '.hidden/nested'):
                with self.subTest(folder=folder):
                    d = p / folder
                    d.mkdir(parents=True)
                    name = not_utf8_file(d, '.ft')
                    self.assertIsNotNone(name)
                    for action in (lambda: project.Package(str(p)), lambda: package_lock.dir_digest(p)):
                        with self.assertRaisesRegex(project.ManifestError, 'package file names must be UTF-8'):
                            action()
                    os.unlink(name)

    def test_digest_propagates_a_failed_read(self):
        import project, package_lock
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / 'a').write_text('value', encoding='utf-8', newline='')
            # the walk has passed, and the digest's own read of the file fails
            with patch.object(project, 'package_files', return_value=[str(p / 'a')]), \
                    patch.object(project, 'open_regular', side_effect=PermissionError('unreadable')):
                with self.assertRaisesRegex(project.ManifestError, 'cannot read package entry'):
                    package_lock.dir_digest(p)


class RoundTwoFileRecords(unittest.TestCase):
    def test_file_check_keeps_records_after_link_then_parent(self):
        import runpy
        command = runpy.run_path(str(ROOT / 'bin/fortis'))
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            (base / 'real/sub').mkdir(parents=True)
            (base / 'alias').mkdir()
            (base / 'alias/link').symlink_to(base / 'real/sub', target_is_directory=True)
            p = base / 'real/app'
            (p / 'src').mkdir(parents=True)
            (p / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
            (p / 'src/value.ft').write_text('export func value() Int => false\n', encoding='utf-8', newline='')
            arg = str(base / 'alias/link/../app/src/value.ft')
            directory = command['package_dir_of'](arg)
            records = command['_package_file_records'](directory, arg)
            self.assertEqual([r['code'] for r in records], ['E-TYP-040'])
            self.assertEqual(records[0]['file'], resolve.rel(arg))
            self.assertEqual(command['_records_for_file'](records, arg), records)
            import project
            warning = {'code': 'E-NAM-007', 'file': resolve.rel(arg)}
            with project.with_test_modules(False):
                self.assertEqual(command['with_module_import_lints'](lambda: [warning], [arg]), [warning])
