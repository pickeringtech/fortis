"""The parts and colours of a record's text (conformance/tools/record_colour.py; X-1363), the table shared with fortis_diag's
colour.rs: the parts joined are the text, colours are for a terminal alone, and `NO_COLOR` turns them off."""
import io
import os
import re
import sys
import tempfile
import unittest
from unittest import mock

from support import ROOT, table_tests  # first: it puts the gate's tools on the path
import record_colour


class Terminal(io.StringIO):
    def isatty(self):
        return True


class Parts(unittest.TestCase):
    pass


def parts(test, given, expect):
    cut = record_colour.spans(given["text"])
    test.assertEqual([list(s) for s in cut], expect["spans"])
    test.assertEqual("".join(piece for _, piece in cut), given["text"])
    test.assertEqual(re.sub(r"\x1b\[[0-9;]*m", "", record_colour.painted(given["text"])), given["text"])


table_tests(Parts, "records/colour.json", parts)


class When(unittest.TestCase):
    TEXT = "a.ft:1:2: error E-OWN-020 [LANG-07-04] (Ownership, violated): `x` was moved"

    def painted(self, stream, **env):
        with mock.patch.dict(os.environ, env, clear=True):
            return "\x1b[" in record_colour.paint(self.TEXT, stream)

    def test_a_terminal_alone_is_painted(self):
        self.assertTrue(self.painted(Terminal(), TERM="xterm-256color"))
        self.assertFalse(self.painted(io.StringIO(), TERM="xterm-256color"))

    def test_the_reader_turns_it_off(self):
        self.assertFalse(self.painted(Terminal(), TERM="xterm", NO_COLOR="1"))
        self.assertTrue(self.painted(Terminal(), TERM="xterm", NO_COLOR=""))       # no-color.org: set and not empty
        self.assertFalse(self.painted(Terminal(), TERM="dumb"))
        self.assertFalse(self.painted(Terminal()))


FORTISC = os.path.join(str(ROOT), "compiler", "target", "release", "fortisc")
FORTIS = [sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis")]
MOVED = "func total(items: owned List[Int]) Int => items.count()\n\nfunc main() {\n  let items = List.of(1, 2)\n  discard total(move items)\n  discard items.count()\n}\n"
PAID = """error Declined {
  code: "payment.declined"
  payload { order: Int }
}

try func main() {
  log.info("charged", order: 41)
  fail Declined(order: 42)
}
"""
TESTED = 'func two() Int => 2\n\ntest "right" {\n  expect two() == 2\n}\n\ntest "wrong" {\n  expect two() == 3\n}\n'


def on_terminal(cwd, command, **env):
    """What a command writes to a terminal, with its line ends as a pipe has them."""
    import pty
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execve(command[0], command, {**{k: v for k, v in os.environ.items() if k != "NO_COLOR"}, "TERM": "xterm-256color", **env})
    data = b""
    while True:
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        data += chunk
    os.close(fd)
    os.waitpid(pid, 0)
    return data.decode("utf-8").replace("\r\n", "\n")


@unittest.skipUnless(os.name == "posix" and os.path.isfile(FORTISC), "a pseudo-terminal and the production compiler are needed")
class OnATerminal(unittest.TestCase):
    """Both tools paint a compiler's record, a running program's and a test's alike, and the colours add no word."""

    def check(self, source, reference, production, says):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "p.ft"), "wb") as f:
                f.write(source.encode("utf-8"))
            one, other = on_terminal(d, FORTIS + reference), on_terminal(d, production)
            self.assertEqual(one, other)
            self.assertIn(says, one)
            plain = on_terminal(d, FORTIS + reference, NO_COLOR="1")
            self.assertEqual(plain, on_terminal(d, production, NO_COLOR="1"))
            self.assertNotIn("\x1b", plain)
            self.assertEqual(re.sub(r"\x1b\[[0-9;]*m", "", one), plain)

    def test_a_diagnostic(self):
        self.check(MOVED, ["check", "p.ft"], [FORTISC, "check", "p.ft"], "\x1b[1;31merror\x1b[0m \x1b[1mE-OWN-020\x1b[0m")

    def test_a_log_and_a_failure(self):
        self.check(PAID, ["run", "p.ft"], FORTIS + ["run", "--vm", "p.ft"], "\x1b[1;31mfailure\x1b[0m \x1b[1mpayment.declined\x1b[0m")

    def test_a_tests_results(self):
        self.check(TESTED, ["test", "p.ft"], [FORTISC, "test", "p.ft"], "\x1b[1;31mFAIL\x1b[0m wrong")


if __name__ == "__main__":
    unittest.main()
