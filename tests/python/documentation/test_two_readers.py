"""One record, two readers: every line of text and JSON that the guide shows for a mistake, a log and a failure is what the toolchain
prints. The home page takes the lines from the guide."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import ROOT

sys.path.insert(0, str(ROOT / "conformance" / "tools"))
from docset_check import fences  # noqa: E402


def program_and_forms(page, heading):
    """The program under a heading of the guide, and the blocks of text and JSON after it."""
    text = (ROOT / "docs" / "guide" / page).read_text(encoding="utf-8").split(f"\n{heading}", 1)[1]
    blocks = fences(text)
    program = next(i for i, b in enumerate(blocks) if b["lang"] == "fortis")
    forms = {b["lang"]: "\n".join(b["lines"]) + "\n" for b in reversed(blocks[program + 1:program + 3])}
    return blocks[program]["lines"], forms


class TwoReaders(unittest.TestCase):
    def printed(self, command, name, source, form):
        with tempfile.TemporaryDirectory() as work:
            Path(work, name).write_text(source, encoding="utf-8", newline="")
            return subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), command, "--format", form, name], cwd=work, capture_output=True,
                                  text=True, encoding="utf-8", timeout=300)

    def test_a_mistake(self):
        lines, forms = program_and_forms("errors.md", "## Reading a record")
        source = "\n".join(lines) + "\n"                                    # with its marks, as its line numbers count
        for form, shown in (("text", forms["output"]), ("json", forms["json"])):
            with self.subTest(form=form):
                ran = self.printed("check", "basket.ft", source, form)
                self.assertEqual((ran.returncode, ran.stdout), (1, shown))

    def test_a_log_and_a_failure(self):
        lines, forms = program_and_forms("13-observation.md", "### One record, two readers")
        self.assertEqual(lines[0], "// accept (exit status 1)")
        source = "\n".join(lines[1:]) + "\n"                                # "without its `// accept` line"
        for form in ("text", "json"):
            with self.subTest(form=form):
                ran = self.printed("run", "pay.ft", source, form)
                self.assertEqual((ran.returncode, ran.stdout, ran.stderr), (1, "", forms[form]))


if __name__ == "__main__":
    unittest.main()
