"""v0.9 S0 (R12): bin/fortis runs v0.9's commands on the production toolchain, as it runs `view` and `fmt`, and its
help names them; `--format` reaches the new commands, as it reaches `build`. `fortis new` is one of them (X-1367), and
`fortis openapi` (X-1409)."""
import contextlib
import io
import runpy
import unittest
from pathlib import Path
from unittest.mock import patch
from support import ROOT


class ProductionCommands(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.command = runpy.run_path(str(ROOT / 'bin/fortis'))

    def dispatched(self, argv):
        calls = []
        main = self.command['command_main']
        with patch.dict(main.__globals__, production=lambda cmd, rest: calls.append((cmd, rest)) or 0):
            self.assertEqual(main(list(argv)), 0)
        return calls

    def test_each_v09_command_reaches_fortisc(self):
        for argv in (['diff', 'old', 'new'], ['review', 'main', '--explain'], ['trace'], ['trace', 'checkout'],
                     ['lsp'], ['mcp'], ['mcp', 'shop'], ['new', 'shop'], ['new', 'shop', '--web']):
            self.assertEqual(self.dispatched(argv), [(argv[0], argv[1:])], argv)

    def test_view_flags_reach_fortisc_view(self):
        for flags in (['--review', 'src/main.ft'], ['--spec', 'SHOP-CHK-01', '.'], ['--why', 'src/main.ft:3']):
            self.assertEqual(self.dispatched(['view', *flags]), [('view', flags)])

    def test_format_reaches_the_new_commands_only(self):
        self.assertEqual(self.dispatched(['diff', '--format', 'json', 'old', 'new']), [('diff', ['--format', 'json', 'old', 'new'])])
        self.assertEqual(self.dispatched(['new', 'my-app', '--format', 'json']), [('new', ['--format', 'json', 'my-app'])])
        self.assertEqual(self.dispatched(['view', '--format', 'json', 'a.ft']), [('view', ['a.ft'])])

    def test_help_names_the_commands(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(self.command['command_main'](['--help']), 0)
        for name in ('fortis diff OLD NEW', 'fortis review OLD NEW | BASE', 'fortis trace', 'fortis lsp', 'fortis mcp', 'fortis agents [DIR]', 'fortis new NAME [--cli|--web|--data|--app]',
                     'fortis new [PATH] --upgrade --data|--app', '--review PATH', '--spec ID', '--why FILE:LINE'):
            self.assertIn(name, out.getvalue())

    def test_new_answers_its_own_help(self):
        # `fortis new --help` is the command's own, which describes each starter and --upgrade (X-1372)
        self.assertEqual(self.dispatched(['new', '--help']), [('new', ['--help'])])
        self.assertEqual(self.dispatched(['new', 'shop', '--upgrade', '--app']), [('new', ['shop', '--upgrade', '--app'])])
        self.assertEqual(self.command['PRODUCTION'], ('new', 'view', 'fmt', 'diff', 'review', 'trace', 'lsp', 'mcp', 'openapi', 'agents'))

    def test_openapi_reaches_fortisc_with_its_options(self):
        # `fortis openapi` (X-1409) is fortisc's, with `--format` for its records as `diff` takes it
        for argv in (['openapi', 'shop'], ['openapi', 'shop', '--check', 'api/openapi.json'], ['openapi', 'shop.ft', '--application', 'Orders', '--out', 'a.json']):
            self.assertEqual(self.dispatched(argv), [(argv[0], argv[1:])], argv)
        self.assertEqual(self.dispatched(['openapi', '--format', 'json', 'shop']), [('openapi', ['--format', 'json', 'shop'])])
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(self.command['command_main'](['--help']), 0)
        self.assertIn('fortis openapi DIR|FILE.ft [--application NAME] [--out FILE | --check FILE]', out.getvalue())


class HandOff(unittest.TestCase):
    """D-2215, D-2218: `fortis` hands a production command to fortisc by the host's executable name; on POSIX it
    becomes fortisc (exec), and on Windows, which has no exec (os.execv ends the caller at once, status 0), it runs
    fortisc as a child and exits with fortisc's status."""

    def test_windows_runs_fortisc_as_a_child_and_takes_its_status(self):
        import os
        import subprocess
        import sys
        from types import SimpleNamespace
        production = runpy.run_path(str(ROOT / 'bin/fortis'))['production']
        windows = SimpleNamespace(name='nt', path=os.path, execv=lambda *_: self.fail('Windows has no exec'))
        ran = []
        with patch.dict(production.__globals__, os=windows, FORTISC=sys.executable), \
                patch.object(subprocess, 'run', lambda argv: ran.append(argv) or SimpleNamespace(returncode=7)):
            self.assertEqual(production('view', ['a.ft']), 7)
        self.assertEqual(ran, [[sys.executable, 'view', 'a.ft']])

    def test_the_executable_takes_the_hosts_name(self):
        import os
        name = os.path.basename(runpy.run_path(str(ROOT / 'bin/fortis'))['FORTISC'])
        self.assertEqual(name, 'fortisc.exe' if os.name == 'nt' else 'fortisc')


class StaleCompiler(unittest.TestCase):
    """F-14: in a checkout, `fortis` warns once per run, on standard error, when the fortisc it is about to run is older
    than a source it is built from, and names the command that rebuilds it; a toolchain with no sources beside it (an
    install) gets no warning."""

    @classmethod
    def setUpClass(cls):
        cls.command = runpy.run_path(str(ROOT / 'bin/fortis'))

    def checkout(self, folder, dep_info=True):
        import os
        lib = folder / 'compiler' / 'crates' / 'fortis-x' / 'src' / 'lib.rs'
        test = folder / 'compiler' / 'crates' / 'fortis-x' / 'tests' / 'unit.rs'
        for path in (lib, test, folder / 'compiler' / 'Cargo.lock'):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('', encoding='utf-8', newline='')
        fortisc = folder / 'compiler' / 'target' / 'release' / 'fortisc'
        fortisc.parent.mkdir(parents=True)
        fortisc.write_text('', encoding='utf-8', newline='')
        if dep_info:
            # cargo's dep-info lists the sources fortisc is built from; a test file is not one
            spaced = str(folder / 'compiler' / 'crates' / 'fortis-x' / 'src' / 'a b.rs').replace(' ', '\\ ')
            (fortisc.parent / 'fortisc.d').write_text(f'{fortisc}: {lib} {spaced}\n', encoding='utf-8', newline='')
            (lib.parent / 'a b.rs').write_text('', encoding='utf-8', newline='')
        for path in (lib, lib.parent / 'a b.rs', test, folder / 'compiler' / 'Cargo.lock'):
            if path.exists():
                os.utime(path, (1_000_000, 1_000_000))
        os.utime(fortisc, (2_000_000, 2_000_000))
        return fortisc, lib, test

    def test_a_source_newer_than_fortisc_is_named(self):
        import os
        import tempfile
        stale = self.command['stale_source']
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            fortisc, lib, test = self.checkout(root)
            self.assertIsNone(stale(str(fortisc), str(root)))
            os.utime(test, (3_000_000, 3_000_000))
            # a test file is not built into fortisc, and cargo's dep-info leaves it out
            self.assertIsNone(stale(str(fortisc), str(root)))
            os.utime(lib, (3_000_000, 3_000_000))
            self.assertEqual(stale(str(fortisc), str(root)), str(lib))
            os.utime(fortisc, (4_000_000, 4_000_000))
            self.assertIsNone(stale(str(fortisc), str(root)))
            os.utime(root / 'compiler' / 'Cargo.lock', (5_000_000, 5_000_000))
            self.assertEqual(stale(str(fortisc), str(root)), str(root / 'compiler' / 'Cargo.lock'))
            os.utime(lib.parent / 'a b.rs', (6_000_000, 6_000_000))
            self.assertEqual(stale(str(fortisc), str(root)), str(lib.parent / 'a b.rs'))

    def test_a_fortisc_cargo_did_not_build_here_is_not_judged(self):
        # a toolchain a CI job fetched keeps its build time and has no dep-info beside it
        import os
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            fortisc, lib, _ = self.checkout(root, dep_info=False)
            os.utime(lib, (3_000_000, 3_000_000))
            self.assertIsNone(self.command['stale_source'](str(fortisc), str(root)))

    def test_an_install_has_no_sources_and_gets_no_warning(self):
        import os
        import shutil
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            fortisc, lib, _ = self.checkout(root)
            os.utime(lib, (3_000_000, 3_000_000))
            shutil.rmtree(root / 'compiler' / 'crates')
            self.assertIsNone(self.command['stale_source'](str(fortisc), str(root)))

    def test_the_warning_is_written_once_per_run_and_names_the_rebuild(self):
        import os
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            fortisc, lib, _ = self.checkout(root)
            os.utime(lib, (3_000_000, 3_000_000))
            warn = self.command['warn_if_stale']
            err = io.StringIO()
            with patch.dict(warn.__globals__, FORTISC=str(fortisc), ROOT=str(root), STALE_SAID=[False]), contextlib.redirect_stderr(err):
                warn()
                warn()
            self.assertEqual(err.getvalue(), 'fortis: warning: compiler/target/release/fortisc is older than '
                             'compiler/crates/fortis-x/src/lib.rs, so its answers may not match this checkout: rebuild it with '
                             '`make`, or cargo build --release --manifest-path compiler/Cargo.toml\n')
            os.utime(fortisc, (4_000_000, 4_000_000))
            err = io.StringIO()
            with patch.dict(warn.__globals__, FORTISC=str(fortisc), ROOT=str(root), STALE_SAID=[False]), contextlib.redirect_stderr(err):
                warn()
            self.assertEqual(err.getvalue(), '')

    def test_a_production_command_warns_before_it_hands_over(self):
        import os
        import tempfile
        from types import SimpleNamespace
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            fortisc, lib, _ = self.checkout(root)
            os.utime(lib, (3_000_000, 3_000_000))
            production = self.command['production']
            ran, err = [], io.StringIO()
            posix = SimpleNamespace(name='posix', path=os.path, sep=os.sep, execv=lambda exe, argv: ran.append(argv))
            with patch.dict(production.__globals__, os=posix, FORTISC=str(fortisc), ROOT=str(root), STALE_SAID=[False]), \
                    contextlib.redirect_stderr(err):
                production('view', ['a.ft'])
            self.assertEqual(ran, [[str(fortisc), 'view', 'a.ft']])
            self.assertIn('fortis: warning: compiler/target/release/fortisc is older than', err.getvalue())


class StaleCompilerElsewhere(unittest.TestCase):
    """D-2971, the outside review's follow-up: the kits' elaboration, which `fortis check` runs through fortisc, warns as
    the production commands do, and one warning serves the whole run."""

    def test_elaboration_warns_before_it_runs_fortisc(self):
        import subprocess
        import elaboration
        import stale_compiler
        calls = []
        done = subprocess.CompletedProcess([], 0, b"text\n", b"")
        with patch.object(stale_compiler, 'warn_once', lambda fortisc, root, said=None: calls.append(('warn', fortisc))), \
                patch.object(elaboration.subprocess, 'run', lambda argv, **kw: calls.append(('run', argv[0])) or done):
            elaboration.elaborate('a.ft', 'func main() {}\n')
        self.assertEqual(calls, [('warn', elaboration.FORTISC), ('run', elaboration.FORTISC)])

    def test_one_warning_serves_the_run(self):
        command = runpy.run_path(str(ROOT / 'bin/fortis'))
        import stale_compiler
        self.assertIs(command['STALE_SAID'], stale_compiler.SAID)
