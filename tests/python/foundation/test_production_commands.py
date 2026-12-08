"""v0.9 S0 (R12): bin/fortis runs v0.9's commands on the production toolchain, as it runs `view` and `fmt`, and its
help names them; `--format` reaches the new commands, as it reaches `build`."""
import contextlib
import io
import runpy
import unittest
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
                     ['lsp'], ['mcp'], ['mcp', 'shop']):
            self.assertEqual(self.dispatched(argv), [(argv[0], argv[1:])], argv)

    def test_view_flags_reach_fortisc_view(self):
        for flags in (['--review', 'src/main.ft'], ['--spec', 'SHOP-CHK-01', '.'], ['--why', 'src/main.ft:3']):
            self.assertEqual(self.dispatched(['view', *flags]), [('view', flags)])

    def test_format_reaches_the_new_commands_only(self):
        self.assertEqual(self.dispatched(['diff', '--format', 'json', 'old', 'new']), [('diff', ['--format', 'json', 'old', 'new'])])
        self.assertEqual(self.dispatched(['view', '--format', 'json', 'a.ft']), [('view', ['a.ft'])])

    def test_help_names_the_commands(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(self.command['command_main'](['--help']), 0)
        for name in ('fortis diff OLD NEW', 'fortis review OLD NEW | BASE', 'fortis trace', 'fortis lsp', 'fortis mcp',
                     '--review PATH', '--spec ID', '--why FILE:LINE'):
            self.assertIn(name, out.getvalue())
        self.assertEqual(self.command['PRODUCTION'], ('view', 'fmt', 'diff', 'review', 'trace', 'lsp', 'mcp'))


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
