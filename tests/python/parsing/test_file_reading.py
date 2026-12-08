"""LR 0, 4.2 (D-1731, D-1756): `check` reads a file as a module, and only as a module, on both checkers: a file of
statements alone is E-SYN-000 at its first statement, whatever the statements hold (a lambda's modifiers out of order
included). The syntax runner's `judge` still reads the corpus's statement examples as a function body. The table is
shared with fortis-syntax's tests/file_reading.rs (`judge_module` and `judge`)."""
import os
import unittest

from support import table_tests, ROOT
import parser
import run


REC = parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf"))


def check(test, source, expect):
    # the file reading `fortis check` uses (bin/fortis records_of): the module reading alone
    run.RECORDS.clear()
    run.CURRENT_FILE[0] = "example.ft"
    ok, _why, code, line, col = run.try_parse(REC, source, "module")
    want = expect["check"]
    if want is None:
        test.assertTrue(ok)
        test.assertEqual(run.RECORDS, [])
    else:
        test.assertFalse(ok)
        test.assertEqual((code, line, col), (want["code"], want["line"], want["column"]))
        first = run.RECORDS[0]
        test.assertEqual((first["code"], first["line"], first["column"], first["fields"]["found_token"]),
                         (want["code"], want["line"], want["column"], want["found_token"]))
    # the corpus's reading: a module first, then a function body
    run.RECORDS.clear()
    ok, _why, code, line, col, form = run.judge(REC, source)
    want = expect["judge"]
    test.assertEqual(ok, want["ok"])
    if ok:
        test.assertEqual(form, want["form"])
    else:
        test.assertEqual((code, line, col), (want["code"], want["line"], want["column"]))


class FileReading(unittest.TestCase):
    pass


table_tests(FileReading, "parser/file_reading.json", check)


class AgreementReference(unittest.TestCase):
    """frontend_check compares `fortisc check` with the reference checker's own syntax record, the module reading,
    not the syntax runner's function-body reading of a statement example (D-1731)."""

    def test_module_syntax_reads_a_module(self):
        import frontend_check
        self.assertEqual(frontend_check.module_syntax(REC, "let x = 1\nlet y = )\n", "f.ft"), ["E-SYN-000@1"])
        # with the record's correction, which the agreement compares too (D-1895)
        self.assertEqual(frontend_check.module_syntax(REC, "export try pure func f() Int => 1\n", "f.ft"),
                         ["E-SYN-014@1 correction 1:8-1:16 'pure try'"])
        self.assertIsNone(frontend_check.module_syntax(REC, "func f() Int => 1\n", "f.ft"))
        run.RECORDS.clear()
        run.RECORDS.append({"kept": True})
        frontend_check.module_syntax(REC, "let x = 1\n", "f.ft")
        self.assertEqual(run.RECORDS, [{"kept": True}])
        run.RECORDS.clear()
