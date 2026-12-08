"""A lone CR survives source loading, both checkers and formatting (X-1019)."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from support import ROOT, table_tests
import hostcmd
import lexer
from checker.check import check_source
import names
import parser

LIB = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))


class BareCr(unittest.TestCase):
    pass


def check(test, source, expected):
    lexer.lex(source)
    test.assertEqual([r['code'] for r in check_source(LIB, source, 'cr.ft')], expected)
    if not Path(hostcmd.executable(ROOT / 'compiler/target/release/fortisc')).is_file():   # fortisc.exe on Windows
        test.skipTest('the production compiler has not been built')   # the commands below need it (D-1778)
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / 'cr.ft'; path.write_bytes(source.encode())
        # each command is bounded by the CPU time it spends, not the wall time a loaded machine stretches
        result = hostcmd.run_cpu_bounded([sys.executable, str(ROOT / 'bin/fortis'), 'check', '--format', 'json', str(path)], 30, capture_output=True)
        test.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        literals = lambda text: [(t.kind, t.text) for t in lexer.lex(text) if t.kind in ('STR', 'RAW', 'BYTES')]
        for command in ([sys.executable, str(ROOT / 'bin/fortis')], [str(ROOT / 'compiler/target/release/fortisc')]):
            path.write_bytes(source.encode())
            result = hostcmd.run_cpu_bounded([*command, 'fmt', '--no-migrate', '--write', str(path)], 30, capture_output=True)
            test.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            formatted = path.read_bytes().decode()
            test.assertEqual(literals(formatted), literals(source))
        path.write_bytes(source.encode())
        # Also exercises the package loader, not only the standalone CLI path.
        from project import Module
        from types import SimpleNamespace
        module = Module(SimpleNamespace(dir=directory, include_tests=True), 'cr', str(path))
        module.parse(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))
        test.assertIsNone(module.error)


table_tests(BareCr, 'syntax/bare_cr.json', check)
