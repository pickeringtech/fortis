"""The query check's queries (telemetry/querycheck.py, telemetry/promql.py; Platform 6.8; PLAT-06-14; X-1412): each row of
tests/cases/telemetry/queries.json is a query against the shop's, the orders service's or the quotes service's
definition, as a dashboard's or a rule's expression, a Grafana variable's query or a promtool input series, with the
records it must give: none for every PromQL form a dashboard uses when it names only what the program has, and one
per metric, label or value it does not have, or per thing the reader cannot read."""
import json
import unittest

from support import ROOT, read_cases, table_tests
import diagnostics
from telemetry import querycheck as Q

KIT = ROOT / "tests" / "cases" / "telemetry" / "kit"
DEFINITIONS = {name: json.loads(next((KIT / name).glob("*.telemetry.json")).read_text(encoding="utf-8")) for name in ("shop", "orders", "quotes")}


def run(data):
    c = Q.Check(DEFINITIONS[data["package"]], data.get("foreign"))
    kind = data.get("as", "expr")
    c.query(Q.Query(data["query"], "q.yml", 3, 5, "groups[0].rules[0].expr", "R", variable_query=kind == "variable", series=kind == "series"))
    return [f.record() for f in c.findings]


def check(test, data, expect):
    records = run(data)
    got = []
    for r in records:
        test.assertEqual(diagnostics.validate(r), [], r)
        test.assertEqual((r["file"], r["line"], r["column"], r["fields"]["query"]), ("q.yml", 3, 5, data["query"]))
        g = {"code": r["code"], "offset": r["fields"]["offset"]}
        for k in ("metric", "label", "value"):
            if k in r["fields"]:
                g[k] = r["fields"][k]
        if r["code"] != "E-TEL-011":
            g["candidates"] = r["fields"].get("candidates")
        got.append(g)
    test.assertEqual(got, expect["records"])


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/queries.json", check)


class Table(unittest.TestCase):
    def test_the_table_covers_each_code_and_each_way_of_reading(self):
        rows = read_cases("telemetry/queries.json")
        self.assertGreaterEqual(len(rows), 150)
        codes = {r["code"] for row in rows for r in row["expect"]["records"]}
        self.assertEqual(codes, {"E-TEL-008", "E-TEL-009", "E-TEL-010", "E-TEL-011"})
        self.assertEqual({row["input"].get("as", "expr") for row in rows}, {"expr", "variable", "series"})
        self.assertTrue(any(not row["expect"]["records"] for row in rows))


if __name__ == "__main__":
    unittest.main()
