"""The YAML reader of rules and configuration files (telemetry/yamlread.py; X-1412): tests/cases/telemetry/yaml.json's
documents and their values, and the forms it refuses with their lines; and where each value stands."""
import unittest

from support import table_tests
from telemetry import yamlread as Y


def check(test, data, expect):
    if "error_line" in expect:
        with test.assertRaises(Y.YamlError) as caught:
            Y.read(data["text"])
        test.assertEqual(caught.exception.line, expect["error_line"])
        return
    node = Y.read(data["text"])
    test.assertEqual(node.plain() if node is not None else None, expect["value"])


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/yaml.json", check)


class Positions(unittest.TestCase):
    def test_each_value_knows_its_line_and_column(self):
        doc = Y.read("groups:\n  - name: g\n    rules:\n      - alert: A\n        expr: |\n          up == 0\n      - record: r\n        expr: 'sum(x)'\n")
        rules = doc.get("groups").items[0].get("rules").items
        first, second = rules[0].get("expr"), rules[1].get("expr")
        self.assertEqual((first.line, first.column, first.style), (6, 11, "literal"))
        self.assertEqual((second.line, second.column, second.style), (8, 16, "single"))
        self.assertEqual(rules[0].get("alert").line, 4)


if __name__ == "__main__":
    unittest.main()
