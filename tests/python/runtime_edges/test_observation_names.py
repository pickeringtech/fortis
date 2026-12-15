"""LR 13 (D-2370): a schema's records, telemetry and counter name it as declared. A schema that shares a core type's
name is kept apart inside the program as `Duration@main` (D-2345), and that key never leaves it."""
import unittest
from unittest.mock import patch
from runtime_edges.context import SYNTAX
from interpreter.eval import Interpreter, declared_schema

SOURCE = """import fortis.host { Console }

observation Duration {
  ok: Bool
}

@observe(Duration)
func timed() Int {
  capture ok = true
  return 1
}

func main(console: Console) {
  record Duration(ok: false)
  console.print("${timed()}")
}
"""


class ObservationNames(unittest.TestCase):
    def test_the_key_that_keeps_a_schema_apart_is_not_its_name(self):
        self.assertEqual(declared_schema("Duration@main"), "Duration")
        self.assertEqual(declared_schema("Duration@shop.events"), "Duration")
        self.assertEqual(declared_schema("OrderPlaced"), "OrderPlaced")

    def test_a_schema_named_as_a_core_type_records_its_own_name(self):
        # linked as `fortis run` links one file: the schema collides with the core type and is entered as `Duration@main`
        with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
            runtime = Interpreter(SOURCE, "observation_names.ft")
        self.assertIn("Duration", runtime.link.colliding)
        self.assertEqual(runtime.run_main([]), 0)
        seen = [(r["kind"], r["schema"]) for r in runtime.reports if r["kind"].startswith("observation-")]
        self.assertEqual(seen, [("observation-event", "Duration"), ("observation-frame", "Duration")], runtime.reports)


if __name__ == "__main__":
    unittest.main()
