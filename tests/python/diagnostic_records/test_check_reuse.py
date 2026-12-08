"""A module is checked once per process when the interpreter starts on the text that was just checked
(checker/check.py `take_checked_tree`, `last_typer_of`; D-2238): the interpreter takes the last check's tree only when
that check was of an equal module with equal settings, nothing was checked since, its tree has not changed since and
nobody took it; and a program run on the taken tree observes what it observes on a tree it checks itself."""
import contextlib
import io
import json
import os
import unittest
from unittest import mock

from support import ROOT
from checker import check
import lexer
import names
import parser

GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")
SOURCE = ("import fortis.host { Console }\n\nfunc main(console: Console, args: List[String]) {\n"
          "  let xs = List.of(1, 2, 3)\n  let f = fn(x: Int) Int => x + xs.count()\n  console.print(\"${f(1)}\")\n}\n")


class TakeCheckedTree(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)
        self.lib = names.Library(self.rec)

    def fresh(self, src=SOURCE):
        return self.rec.parse(lexer.lex(src), "module")

    def test_the_interpreter_takes_the_tree_the_last_check_annotated(self):
        produced = self.fresh()
        check.check_tree(self.lib, produced, "reuse.ft")
        other_lib = names.Library(parser.load_grammar(GRAMMAR))           # equal content: the same shared modules
        taken = check.take_checked_tree(other_lib, self.fresh(), "reuse.ft")
        self.assertIs(taken, produced)
        self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(), "reuse.ft"))      # taken once only

    def test_the_taken_tree_is_the_tree_its_own_check_gives(self):
        produced = self.fresh()
        check.check_tree(self.lib, produced, "reuse.ft")
        own = self.fresh()
        check.check_tree(self.lib, own, "reuse.ft")
        self.assertEqual(check.tree_print(produced), check.tree_print(own))

    def test_nothing_is_taken_after_another_check_or_a_change(self):
        produced = self.fresh()
        check.check_tree(self.lib, produced, "reuse.ft")
        check.check_tree(self.lib, self.fresh("func g() {}\n"), "other.ft")
        self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(), "reuse.ft"))
        produced = self.fresh()
        check.check_tree(self.lib, produced, "reuse.ft")
        produced[1].append(("changed", []))
        self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(), "reuse.ft"))

    def test_nothing_is_taken_for_other_settings_or_text(self):
        check.check_tree(self.lib, self.fresh(), "reuse.ft")
        self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(), "elsewhere.ft"))
        check.check_tree(self.lib, self.fresh(), "reuse.ft")
        self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(), "reuse.ft", module="other"))
        check.check_tree(self.lib, self.fresh(), "reuse.ft")
        self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(SOURCE + "\nfunc h() {}\n"), "reuse.ft"))
        lib = names.Library(self.rec)
        lib.test_modules.add("x")
        check.check_tree(self.lib, self.fresh(), "reuse.ft")
        self.assertIsNone(check.take_checked_tree(lib, self.fresh(), "reuse.ft"))
        check.check_tree(self.lib, self.fresh(), "reuse.ft")
        with mock.patch.dict(os.environ, {check.REUSE_VERIFY_ENV: "1"}):
            self.assertIsNone(check.take_checked_tree(self.lib, self.fresh(), "reuse.ft"))

    def test_the_last_typer_serves_a_reader_of_the_same_module(self):
        check.check_tree(self.lib, self.fresh(), "reuse.ft")
        self.assertIs(check.last_typer_of(self.lib, SOURCE, "reuse.ft"), check.LAST_TYPER)
        self.assertIsNone(check.last_typer_of(self.lib, SOURCE + "\nfunc h() {}\n", "reuse.ft"))
        # a comment is no part of the module: the module checked is the same one
        self.assertIs(check.last_typer_of(self.lib, SOURCE + "\n// a comment\n", "reuse.ft"), check.LAST_TYPER)
        self.assertIsNone(check.last_typer_of(self.lib, SOURCE, "elsewhere.ft"))

    def test_execute_fixtures_observe_alike_with_and_without_reuse(self):
        import execute_check
        names_ = ("exec_loan_cleanup_match.ft", "exec_d1101_function_binding_capturing_lambda.ft",
                  "exec_d994_dynamic_fn_payload.ft", "exec_v08k10_optional_outcome.ft")
        outcomes = {}
        for verify in ("0", "1"):
            with mock.patch.dict(os.environ, {check.REUSE_VERIFY_ENV: verify}), \
                    open(os.devnull, "w", encoding="utf-8", newline="") as quiet, contextlib.redirect_stderr(quiet):
                for name in names_:
                    observed, it = execute_check.run_fixture(os.path.join(execute_check.PROGRAMS, name))
                    outcomes.setdefault(name, []).append(json.dumps(
                        [observed, it.reports if it is not None else None, list(it.trace) if it is not None else None],
                        sort_keys=True, default=repr))
        for name, (reused, own) in outcomes.items():
            self.assertEqual(reused, own, name)


if __name__ == "__main__":
    unittest.main()
