"""The truth check's comparison (telemetry/truth.py; Platform 6.8; PLAT-06-13; X-1412): the rows of
tests/cases/telemetry/truth.json, a run that is true of a small definition and mutations of it (a family, a label, a
value, a span, an attribute, a resource, a log statement or a record the definition does not have; something it
says is emitted that the run does not show), each with the problems it must give."""
import unittest

from support import table_tests
from telemetry import truth


def check(test, data, expect):
    test.assertEqual(truth.compare(data["definition"], data["observed"], data["reached"]), expect["problems"])


class Rows(unittest.TestCase):
    def test_a_template_leaves_out_an_absent_attribute_with_its_space(self):
        self.assertEqual(truth.span_name("{db.operation.name} {db.collection.name}", {"db.operation.name": "CONNECT"}), "CONNECT")
        self.assertEqual(truth.span_name("{db.operation.name} {db.collection.name}", {"db.operation.name": "SELECT", "db.collection.name": "orders"}), "SELECT orders")
        self.assertEqual(truth.span_name("main.Store.noteSignIn", {}), "main.Store.noteSignIn")


table_tests(Rows, "telemetry/truth.json", check)


if __name__ == "__main__":
    unittest.main()
