"""LR 14: the interpreter adapter records attached and expected-failure tests."""
import contextlib
import io
import unittest
from functools import lru_cache
from unittest.mock import patch
from support import table_tests
from interpreter.eval import Interpreter
from interpreter import testing

@lru_cache(maxsize=1)
def checker_library():
    from support import ROOT
    import names
    import parser
    return names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))

def interpreter(source):
    # Reuse the library input, as the checker case tables do. Every case still gets
    # a fresh evaluator and runs the real checking, linking and assertion code.
    from checker import check
    library = checker_library()
    with patch("names.Library", return_value=library):
        it = Interpreter(source, "unit.ft")
    # The command-line runner also supplies these facts from its completed check.
    # A unit must not build another library and recheck on its first failure.
    it.implied = set(check.IMPLIED["unit.ft"])
    return it

def check(test, data, expected):
    it = interpreter(data["source"])
    it.flush_records = lambda: None
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        actual = it.run_tests(testing.options([])[0])
    test.assertEqual(actual, (expected["passed"], expected["failed"]))
    if "actual" in expected:
        rec = next(r for r in it.reports if r["kind"] == "test-result" and r["status"] == "fail")
        test.assertEqual(rec["evidence"]["actual"], expected["actual"])
        test.assertEqual(rec["evidence"]["expected"], expected["expected"])
        for field in ("line", "column"):
            if field in expected:
                test.assertEqual(rec["evidence"].get(field), expected[field])

class Assertions(unittest.TestCase): pass
table_tests(Assertions, "testing/assertion_runtime.json", check)


class FailureIdentity(unittest.TestCase):
    def test_checked_assertions_do_not_reload_the_library(self):
        source = 'error Bad {\n code: "test.bad"\n}\ntry func bad() Int { fail Bad() }\ntest "failure" { expect bad() fails Bad }'
        it = interpreter(source)
        it.flush_records = lambda: None
        with patch("names.Library", side_effect=AssertionError("checked facts must already be supplied")), \
             contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(it.run_tests(), (1, 0))

    def test_error_identity_survives_construction_and_copy(self):
        from interpreter.values import Failure, deep_copy
        a = Failure("shared.code", identity="one.Error")
        b = Failure("shared.code", identity="two.Error")
        self.assertNotEqual(a.identity, b.identity)
        self.assertEqual(deep_copy(a).identity, a.identity)

    def test_named_assertion_checks_identity_even_when_codes_coincide(self):
        source = 'error First {\n code: "first.error"\n}\nerror Second {\n code: "second.error"\n}\ntry func first() Int { fail First() }\ntest "different" { expect first() fails Second }'
        it = interpreter(source)
        it.errors["Second"].code = it.errors["First"].code
        it.flush_records = lambda: None
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(it.run_tests(), (0, 1))

    def test_conversion_outside_tests_does_not_consult_test_propagation(self):
        from evaluation.context import evaluator, Syntax
        from interpreter.values import Failure
        from checker import check
        import lexer
        import os
        it = evaluator()
        it.implied_fail = lambda *_: self.fail("a production conversion consulted test propagation")
        with patch.dict(check.CONVERSIONS, {os.path.abspath(it.file): {}}):
            value = it.eval(Syntax.parse(lexer.lex('"bad" as Int'), "expr"), it.globals)
        self.assertIsInstance(value, Failure)
        self.assertEqual(value.code, "conversion.parse")
