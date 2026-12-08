"""Text is the same on every host (D-2201, D-2202): every file and pipe the toolchain, its tools and these tests read
or write names UTF-8, a text write keeps "\\n", and every command's standard streams write UTF-8 with "\\n" line
ends, as fortisc does. On Windows `python -I` would otherwise use the ANSI code page and "\\r\\n"."""
import ast
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from support import ROOT  # first: it puts the gate's tools on the path
import hosttext

# Where the reference toolchain, its tools and the unit tests live (the Python the hosts run).
SCOPE = ("bin", "checker", "interpreter", "conformance/tools", "conformance/lock", "conformance/reload",
         "docs/delivery/tools", "website", "acceptance", "tests/python", "tests/tools", "telemetry", "benchmarks",
         "examples/showcase")
# Modules with a `__main__` block that no host runs as a command: imported only (the lexer needs its package's path)
IMPORTED_ONLY = {"conformance/tools/lexer.py"}
PIPES = {"run", "check_output", "Popen", "call", "check_call"}
TEMPFILES = {"NamedTemporaryFile", "TemporaryFile", "SpooledTemporaryFile"}


def sources():
    for top in SCOPE:
        base = ROOT / top
        if base.is_file():
            yield base
            continue
        for directory, children, names in os.walk(base):
            children[:] = sorted(c for c in children if c not in ("__pycache__", "fixtures"))
            for name in sorted(names):
                path = Path(directory, name)
                if name.endswith(".py") or (top == "bin" and name == "fortis"):
                    yield path


def keyword(call, name):
    return next((k for k in call.keywords if k.arg == name), None)


def literal_mode(node, default):
    if node is None:
        return default
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else None


def unnamed(tree):
    """(line, what) for each text read or write that names no encoding, and each text write that names no newline."""
    found = []
    for call in [n for n in ast.walk(tree) if isinstance(n, ast.Call)]:
        f, encoding, newline = call.func, keyword(call, "encoding"), keyword(call, "newline")
        if any(k.arg is None for k in call.keywords):
            # **kwargs may carry an encoding: only a literal text mode beside them is judged
            text = keyword(call, "text") or keyword(call, "universal_newlines")
            if text is not None and isinstance(text.value, ast.Constant) and text.value.value and encoding is None:
                found.append((call.lineno, f"{ast.unparse(f)} in text mode"))
            continue
        mode = None
        if isinstance(f, ast.Name) and f.id == "open" and len(call.args) < 4:
            mode = literal_mode(call.args[1] if len(call.args) > 1 else getattr(keyword(call, "mode"), "value", None), "r")
        elif isinstance(f, ast.Attribute) and f.attr == "read_text" and not call.args:
            mode = "r"
        elif isinstance(f, ast.Attribute) and f.attr == "write_text" and len(call.args) < 2:
            mode = "w"
        elif isinstance(f, ast.Attribute) and isinstance(f.value, ast.Name) and f.value.id == "tempfile" and f.attr in TEMPFILES:
            mode = literal_mode(call.args[0] if call.args else getattr(keyword(call, "mode"), "value", None), "w+b")
        elif isinstance(f, ast.Attribute) and isinstance(f.value, ast.Name) and f.value.id == "subprocess" and f.attr in PIPES:
            text = keyword(call, "text") or keyword(call, "universal_newlines")
            if text is not None and isinstance(text.value, ast.Constant) and text.value.value and encoding is None:
                found.append((call.lineno, f"subprocess.{f.attr} in text mode"))
            continue
        if mode is None or "b" in mode:
            continue
        if encoding is None:
            found.append((call.lineno, f"{ast.unparse(f)}() in mode {mode!r} without an encoding"))
        if any(c in mode for c in "wax") and "+" not in mode and newline is None:
            found.append((call.lineno, f"{ast.unparse(f)}() writes without a newline"))
    return found


class Streams(unittest.TestCase):
    def windows_stream(self):
        """A standard stream as Windows makes one for a pipe under `python -I`: cp1252, "\\n" written as "\\r\\n"."""
        raw = io.BytesIO()
        # Windows' newline=None writes os.linesep, "\r\n": named here so that every host makes the same stream
        return raw, io.TextIOWrapper(raw, encoding="cp1252", errors="backslashreplace", newline="\r\n")

    def test_a_stream_writes_utf8_and_line_feeds(self):
        raw, stream = self.windows_stream()
        stream.write("a\n")
        stream.flush()
        self.assertEqual(raw.getvalue(), b"a\r\n")
        hosttext.utf8_stdio([stream])
        stream.write("é😀 \n")
        stream.flush()
        self.assertEqual(raw.getvalue()[-len("é😀 \n".encode()):], "é😀 \n".encode("utf-8"))
        self.assertEqual((stream.encoding, stream.errors), ("utf-8", "backslashreplace"))

    def test_without_the_change_the_stream_refuses_a_character(self):
        with self.assertRaises(UnicodeEncodeError):
            io.TextIOWrapper(io.BytesIO(), encoding="cp1252").write("😀")

    def test_a_stream_that_is_not_a_text_file_is_left_alone(self):
        text = io.StringIO()
        hosttext.utf8_stdio([text, None])
        text.write("é\n")
        self.assertEqual(text.getvalue(), "é\n")

    def test_the_reference_toolchain_writes_utf8_and_line_feeds_to_a_pipe(self):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder, "text.ft")
            program.write_text('import fortis.host { Console }\n\nfunc main(console: Console) {\n'
                               '  console.print("é😀 ok")\n}\n', encoding="utf-8", newline="")
            ran = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "run", str(program)],
                                 capture_output=True, cwd=ROOT, timeout=300)
        self.assertEqual((ran.returncode, ran.stdout), (0, "é😀 ok\n".encode("utf-8")), ran.stderr)

    def test_every_command_sets_its_streams_first(self):
        missing = []
        for path in sources():
            rel = path.relative_to(ROOT).as_posix()
            if rel in IMPORTED_ONLY or rel.startswith("tests/python/"):
                continue
            text = path.read_text(encoding="utf-8")
            lines = text.split("\n")
            main = [i for i, l in enumerate(lines) if l.startswith("if __name__ == ")]
            if main and not any("hosttext.utf8_stdio()" in l for l in lines[main[-1] + 1:main[-1] + 8]):
                missing.append(rel)
        self.assertEqual(missing, [])


class Files(unittest.TestCase):
    def test_the_scan_finds_each_form(self):
        cases = {"open(p)": 1, "open(p, 'w')": 2, "open(p, 'rb')": 0, "open(p, encoding='utf-8')": 0,
                 "open(p, 'w', encoding='utf-8')": 1, "open(p, 'w', encoding='utf-8', newline='')": 0,
                 "p.read_text()": 1, "p.read_text(encoding='utf-8')": 0, "p.write_text(t)": 2,
                 "p.write_text(t, encoding='utf-8', newline='')": 0, "subprocess.run(a, text=True)": 1,
                 "subprocess.run(a, capture_output=True)": 0, "subprocess.run(a, text=True, encoding='utf-8')": 0,
                 "tempfile.NamedTemporaryFile('w')": 2, "tempfile.NamedTemporaryFile()": 0,
                 "subprocess.run(a, text=True, **kw)": 1, "run(a, text=True, encoding='utf-8', **kw)": 0,
                 "subprocess.run(a, **kw)": 0}
        for source, count in cases.items():
            self.assertEqual(len(unnamed(ast.parse(source))), count, source)

    def test_every_text_read_and_write_names_utf8_and_keeps_line_feeds(self):
        found = []
        for path in sources():
            rel = path.relative_to(ROOT).as_posix()
            tree = ast.parse(path.read_text(encoding="utf-8"), rel)
            found += [f"{rel}:{line}: {what}" for line, what in unnamed(tree)]
        self.assertEqual(found, [])


if __name__ == "__main__":
    unittest.main()
