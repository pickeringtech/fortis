"""A statement's temporary maps hold only values of TEMP_TYPES and closures (fresh_add, fresh_closure,
detach_from_temps), so `fresh_remove` of any other value leaves every map as it was without visiting them (D-2233);
over corpus programs that move, store and return values, no skipped value was ever in a map."""
import contextlib
import os
import unittest
from unittest.mock import patch

from collection_values.test_functions import evaluator
from interpreter import eval as evaluation
from interpreter.values import ListVal


class FreshRemove(unittest.TestCase):
    def test_a_value_of_another_type_is_in_no_map_and_a_temporary_leaves_every_map(self):
        it = evaluator()
        it.temps.append({})
        it.temps.append({})
        try:
            items = ListVal([1, 2])
            it.fresh_add(items)
            it.fresh_add(7)
            it.fresh_add("text")
            self.assertEqual(list(it.temps[-1].values()), [items])
            it.temps[0][id(items)] = items
            it.fresh_remove(7)
            it.fresh_remove("text")
            self.assertEqual([list(d.values()) for d in it.temps], [[items], [items]])
            it.fresh_remove(items)
            self.assertEqual([len(d) for d in it.temps], [0, 0])
        finally:
            del it.temps[-2:]

    def test_no_value_the_fast_path_skips_was_ever_a_temporary(self):
        import execute_check
        original = evaluation.Interpreter.fresh_remove
        skipped = []

        def checked(self, v):
            if not isinstance(v, evaluation.TEMP_OR_CLOSURE):
                self_maps = [d for d in self.temps if id(v) in d]
                if self_maps:
                    raise AssertionError(f"a skipped {type(v).__name__} was a temporary")
                skipped.append(type(v).__name__)
            return original(self, v)
        names = ("exec_loan_cleanup_match.ft", "exec_d1101_function_binding_capturing_lambda.ft",
                 "exec_d994_dynamic_fn_payload.ft", "exec_v08k10_optional_outcome.ft")
        with patch.object(evaluation.Interpreter, "fresh_remove", checked), open(os.devnull, "w", encoding="utf-8", newline="") as quiet, \
                contextlib.redirect_stderr(quiet):
            for name in names:
                execute_check.run_fixture(os.path.join(execute_check.PROGRAMS, name))
        self.assertTrue(skipped)


if __name__ == "__main__":
    unittest.main()
