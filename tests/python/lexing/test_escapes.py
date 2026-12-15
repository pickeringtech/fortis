"""LR 3.6 (D-1911, LANG-03-09): a backslash before a character that 3.6 gives no escape for is the warning E-NAM-014 at
that backslash, with a correction that writes the character alone; the seven escapes, a raw string and a doubled
backslash give none. tests/cases/lexer/escapes.json, which fortis-syntax's tests/escapes.rs reads too."""
import unittest

from support import table_tests
import diagnostics
import escapes
import lexer


def check(test, source, expect):
    records = escapes.warnings("a.ft", lexer.lex(source))
    test.assertEqual([[r["line"], r["column"], r["fields"]["name"], r["fields"]["candidates"]] for r in records], expect)
    for r in records:
        test.assertEqual((r["code"], r["severity"], diagnostics.validate(r)), ("E-NAM-014", "warning", []))
        (edit,) = r["correction"]["edits"]
        test.assertEqual((edit["line"], edit["column"], edit["end_column"], edit["replacement"]), (r["line"], r["column"], r["column"] + 1, ""))


class Escapes(unittest.TestCase):
    pass


table_tests(Escapes, "lexer/escapes.json", check)


if __name__ == "__main__":
    unittest.main()
