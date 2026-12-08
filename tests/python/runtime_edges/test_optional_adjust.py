"""The interpreter finds a node's optional wrappings once per module and keeps them (interpreter/eval.py
`optional_adjust`, `adjust_memo`; D-2238): every count it keeps is the count `optional_count` finds afresh after the run,
and a program run with the kept counts observes what it observes when every count is found afresh at every node."""
import contextlib
import io
import os
import types
import unittest
from unittest import mock

from support import ROOT
import execute_check
from interpreter import eval as evaluation

# fixtures whose programs add and remove optional wrappings (counts 1, 2 and -1) as they run
FIXTURES = ["exec_b2_narrowed_copy.ft", "exec_b2_optional_dynamic.ft", "exec_b5_d157_recheck_dynamic_ok.ft",
            "exec_b5_d186_generic_mixed_optionals.ft"]


def afresh(self, value, node, env):
    """optional_adjust as it was before the counts were kept: found at every node, every time."""
    count = self.optional_count(node, env)
    for _ in range(abs(count)):
        value = evaluation.optional_present(value) if count > 0 else evaluation.optional_value(value)
    return value


def run(fixture):
    with contextlib.redirect_stderr(io.StringIO()):
        return execute_check.run_fixture(os.path.join(str(ROOT), "conformance", "programs", fixture))


class OptionalAdjust(unittest.TestCase):
    def test_each_kept_count_is_the_count_found_afresh(self):
        counts = set()
        for fixture in FIXTURES:
            with self.subTest(fixture=fixture):
                observed, it = run(fixture)
                self.assertIsNotNone(it)
                self.assertTrue(it.adjust_memo)
                for node, module, count in list(it.adjust_memo.values()):
                    self.assertEqual(count, it.optional_count(node, types.SimpleNamespace(module=module)))
                    counts.add(count)
        self.assertTrue({1, 2, -1} <= counts, counts)

    def test_a_run_observes_what_it_observes_with_every_count_found_afresh(self):
        for fixture in FIXTURES:
            with self.subTest(fixture=fixture):
                kept, _ = run(fixture)
                with mock.patch.object(evaluation.Interpreter, "optional_adjust", afresh):
                    fresh, it = run(fixture)
                self.assertFalse(it.adjust_memo)                 # nothing was kept: every count was found afresh
                self.assertEqual(kept, fresh)


if __name__ == "__main__":
    unittest.main()
