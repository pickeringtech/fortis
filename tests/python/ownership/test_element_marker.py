"""D-2075, D-2086: the correction for a tuple's element without its marker is the form that parses (`copy t[0]`), at a
binding and at an argument, and applying it leaves no such record."""
import unittest

from support import ROOT
import names
import parser
from checker.check import check_source

PRELUDE = ("class Word {\n  s: String\n}\n"
           "func eat(w: owned Word) Int => w.s.scalarCount()\n"
           "func touch(w: editable Word) {\n  w.s = \"x\"\n}\n"
           "func run() Int {\n  let mut t = (Word(s: \"abc\"), 0)\n")
CASES = (("  let a = t.0\n  return a.s.scalarCount()\n}\n", "copy t[0]"), ("  touch(t.0)\n  return 1\n}\n", "editable t[0]"), ("  return eat(t.0)\n}\n", "move t[0]"))


class ElementMarker(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.library = names.Library(parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf")))

    def records(self, source):
        return [r for r in check_source(self.library, source, "m.ft") if r["code"] == "E-OWN-001"]

    def test_the_correction_parses_and_fixes_the_program(self):
        for body, replacement in CASES:
            with self.subTest(replacement=replacement):
                source = PRELUDE + body
                found = self.records(source)
                self.assertEqual([r["correction"]["edits"][0]["replacement"] for r in found], [replacement])
                edit, lines = found[0]["correction"]["edits"][0], source.split("\n")
                line = lines[edit["line"] - 1]
                self.assertEqual(line[edit["column"] - 1:edit["end_column"] - 1], "t.0")
                lines[edit["line"] - 1] = line[:edit["column"] - 1] + replacement + line[edit["end_column"] - 1:]
                self.assertEqual(self.records("\n".join(lines)), [])


if __name__ == "__main__":
    unittest.main()
