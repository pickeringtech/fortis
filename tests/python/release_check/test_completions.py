"""`fortis completions bash|zsh|fish` (X-1373): its table of commands is the set that bin/fortis dispatches, so a new command
cannot be left out; each flag in it is one that a tool reads; and bash completes with the script it prints. The zsh and fish
scripts are parsed by those shells where they are installed."""
import ast
import contextlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from support import ROOT
import completions


def dispatched():
    """The words that bin/fortis's command_main compares its command with, and the commands it hands to fortisc."""
    tree = ast.parse((ROOT / "bin" / "fortis").read_text(encoding="utf-8"))
    names = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == "PRODUCTION" for t in node.targets):
            names |= {e.value for e in node.value.elts}
        if isinstance(node, ast.FunctionDef) and node.name == "command_main":
            for compare in ast.walk(node):
                if isinstance(compare, ast.Compare) and isinstance(compare.left, ast.Name) and compare.left.id == "cmd":
                    for right in compare.comparators:
                        values = right.elts if isinstance(right, ast.Tuple) else [right]
                        names |= {v.value for v in values if isinstance(v, ast.Constant) and isinstance(v.value, str)}
    return names


class Table(unittest.TestCase):
    def test_every_command_that_fortis_dispatches_is_in_the_table(self):
        self.assertEqual(set(completions.COMMANDS), dispatched())

    def test_every_flag_is_one_that_a_tool_reads(self):
        sources = [ROOT / "bin" / "fortis", ROOT / "checker" / "api.py", ROOT / "interpreter" / "testing.py",
                   *(ROOT / "conformance" / "tools").glob("*.py"), *(ROOT / "compiler" / "crates" / "fortisc" / "src").glob("*.rs")]
        text = "\n".join(p.read_text(encoding="utf-8") for p in sources if p.name != "completions.py")
        for name, (_, flags) in completions.COMMANDS.items():
            for flag in (*flags, *completions.EVERYWHERE):
                with self.subTest(command=name, flag=flag):
                    self.assertTrue(f'"{flag}"' in text or f"'{flag}'" in text or f"{flag} " in text, flag)
        self.assertLessEqual(set(completions.VALUES), {f for _, flags in completions.COMMANDS.values() for f in flags})

    def test_the_command_prints_one_script_or_says_how_to_ask(self):
        for shell in completions.SHELLS:
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(completions.main([shell]), 0)
            self.assertIn(completions.HEADER.format(shell=shell), out.getvalue())
        with contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(completions.main(["tcsh"]), 2)
            self.assertEqual(completions.main([]), 2)
        self.assertIn("fortis completions bash|zsh|fish", err.getvalue())

    def test_fortis_runs_it_and_its_help_names_it(self):
        import runpy
        command = runpy.run_path(str(ROOT / "bin" / "fortis"))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(command["command_main"](["completions", "fish"]), 0)
        self.assertEqual(out.getvalue(), completions.fish())
        self.assertIn("fortis completions bash|zsh|fish", command["__doc__"])


@unittest.skipUnless(shutil.which("bash"), "bash")
class Bash(unittest.TestCase):
    def complete(self, *lines):
        """What the script completes for each line, whose last word is the one being completed."""
        script = completions.bash() + "".join(
            f"COMP_WORDS=({line}); COMP_CWORD=$((${{#COMP_WORDS[@]}} - 1)); _fortis; echo \"${{COMPREPLY[*]}}\"\n" for line in lines)
        r = subprocess.run(["bash", "--norc", "--noprofile", "-c", script], capture_output=True, encoding="utf-8", timeout=60)
        self.assertEqual(r.stderr, "")
        return r.stdout.splitlines()

    def test_it_completes_commands_flags_and_their_words(self):
        self.assertEqual(self.complete("fortis ch", "fortis com", "fortis check --for", "fortis check --format ''", "fortis test --lint-level s",
                                       "fortis skill ''", "fortis completions f", "fortis run x.ft ''", "fortis --v"),
                         ["check", "completions", "--format", "json text", "strict", "install", "fish", "", "--version"])


class OtherShells(unittest.TestCase):
    def parses(self, shell, *check):
        if not shutil.which(shell):
            self.skipTest(f"{shell} is not installed")
        with tempfile.TemporaryDirectory() as folder:
            script = Path(folder) / f"fortis.{shell}"
            script.write_text(completions.SHELLS[shell](), encoding="utf-8", newline="")
            r = subprocess.run([shell, *check, str(script)], capture_output=True, encoding="utf-8", timeout=60)
        self.assertEqual((r.returncode, r.stderr), (0, ""))

    def test_zsh_parses_its_script(self):
        self.parses("zsh", "-n")

    def test_fish_parses_its_script(self):
        self.parses("fish", "--no-execute")


if __name__ == "__main__":
    unittest.main()
