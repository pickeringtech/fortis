"""D-1747, D-1769: E-SYN-001's correction (run.py's `semicolon_correction`) deletes a `;` that ends a statement, and
breaks the line at one between two statements, so that the corrected source parses; a `;` inside an expression gets
none. The shared case table is tests/cases/syntax/semicolons.json, which fortis-syntax's tests read too."""
import os
import unittest
from support import ROOT, table_tests
import lexer
import parser
import run

REC = parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf"))


class Semicolons(unittest.TestCase):
    pass


def check(test, given, expect):
    source, line, column = given["source"], given["line"], given["column"]
    with test.assertRaises(lexer.LexError) as raised:
        lexer.lex(source)
    test.assertEqual((raised.exception.code, raised.exception.line, raised.exception.col), ("E-SYN-001", line, column))
    correction = run.semicolon_correction(REC, "m.ft", source, line, column)
    if expect["kind"] is None:
        # a `;` inside an expression separates no statements: no single edit keeps the meaning (D-1769)
        test.assertIsNone(correction)
        return
    test.assertEqual(correction["kind"], expect["kind"])
    edit = correction["edits"][0]
    test.assertEqual((edit["line"], edit["column"], edit["end_line"], edit["end_column"], edit["replacement"]), (line, column, line, expect["end_column"], expect["replacement"]))
    lines = source.split("\n")
    text = lines[line - 1]
    lines[line - 1] = text[:column - 1] + edit["replacement"] + text[edit["end_column"] - 1:]
    fixed = "\n".join(lines)
    test.assertEqual(fixed, expect["fixed"])
    if expect.get("fixed_parses", True):     # else the text fails further on, past the corrected place
        REC.parse(lexer.lex(fixed), "module")


table_tests(Semicolons, "syntax/semicolons.json", check)
