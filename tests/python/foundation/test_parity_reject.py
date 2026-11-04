"""D-893: a reject fixture with test syntax may run on a program command; parity_check still needs agreement."""
import unittest

from support import ROOT  # noqa: F401  (puts conformance/tools on the path)
from parity_check import TEST_SYNTAX, reject_problems

WANT = {"E-TYP-001"}


class RejectProblems(unittest.TestCase):
    def test_both_refuse_with_an_expected_code(self):
        self.assertEqual(reject_problems(WANT, False, (("vm", "refused:E-TYP-001"), ("native", "refused:E-TYP-001"))), [])

    def test_unexpected_refusal_code(self):
        problems = reject_problems(WANT, False, (("vm", "refused:E-TYP-002"), ("native", "refused:E-TYP-001")))
        self.assertEqual(len(problems), 1)
        self.assertIn("vm: expected a refusal", problems[0])

    def test_running_without_test_syntax_is_a_problem(self):
        problems = reject_problems(WANT, False, (("vm", "1|2"), ("native", "1|2")))
        self.assertEqual(len(problems), 2)

    def test_test_syntax_both_refuse(self):
        self.assertEqual(reject_problems(WANT, True, (("vm", "refused:E-TYP-001"), ("native", "refused:E-TYP-001"))), [])

    def test_test_syntax_refusal_still_needs_an_expected_code(self):
        problems = reject_problems(WANT, True, (("vm", "refused:E-NAM-001"), ("native", "refused:E-TYP-001")))
        self.assertEqual(len(problems), 1)

    def test_test_syntax_both_run_and_agree(self):
        self.assertEqual(reject_problems(WANT, True, (("vm", "1|2"), ("native", "1|2"))), [])

    def test_test_syntax_outputs_differ(self):
        problems = reject_problems(WANT, True, (("vm", "1|2"), ("native", "1|3")))
        self.assertEqual(len(problems), 1)
        self.assertIn("outputs differ", problems[0])

    def test_test_syntax_one_runs_one_refuses(self):
        problems = reject_problems(WANT, True, (("vm", "1|2"), ("native", "refused:E-TYP-001")))
        self.assertEqual(len(problems), 1)
        self.assertIn("disagree", problems[0])

    def test_test_syntax_failed_build_is_not_a_run(self):
        problems = reject_problems(WANT, True, (("vm", "1|2"), ("native", "build-error: rustc")))
        self.assertTrue(any("did not run" in p for p in problems))
        problems = reject_problems(WANT, True, (("vm", "missing"), ("native", "missing")))
        self.assertTrue(any("did not run" in p for p in problems))

    def test_test_syntax_pattern(self):
        self.assertTrue(TEST_SYNTAX.search("func main() {}\ntest \"x\" {\n}\n"))
        self.assertTrue(TEST_SYNTAX.search("  property p(x: Int) {}\n"))
        self.assertTrue(TEST_SYNTAX.search("examples {\n}\n"))
        self.assertFalse(TEST_SYNTAX.search("func testing() {}\nlet tested = 1\n"))


if __name__ == "__main__":
    unittest.main()
