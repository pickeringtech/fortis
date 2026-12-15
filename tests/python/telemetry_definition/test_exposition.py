"""The Prometheus text format read back (telemetry/exposition.py; Platform 6.8; X-1412): the rows of
tests/cases/telemetry/exposition.json, and every expected text of the tables the interpreter and fortis-runtime write
byte for byte (tests/cases/telemetry/metrics.json, histograms.json), read and written back to the same bytes."""
import random
import unittest

from support import forall, read_cases, table_tests
from telemetry import exposition as x


def shape(e):
    return [{"name": f.name, "type": f.type, "help": f.help, "typed": f.typed,
             "samples": [{"name": s.name, "labels": [list(p) for p in s.labels], "value": s.value,
                          **({} if s.timestamp is None else {"timestamp": s.timestamp})} for s in f.samples]}
            for f in e.families]


def check(test, data, expect):
    try:
        e = x.read(data["text"])
        if data["op"] == "histograms":
            got = {"histograms": [{"labels": [list(p) for p in h.labels], "buckets": [[str(b), str(c)] for b, c in h.buckets],
                                   "sum": str(h.sum), "count": str(h.count)} for h in x.histograms(e.family(data["family"]))]}
        else:
            got = {"families": shape(e)}
    except x.ExpositionError as error:
        got = {"error": {"line": error.line, "message": error.message}}
    test.assertEqual(got, expect)


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/exposition.json", check)


class ReadBack(unittest.TestCase):
    def test_every_expected_text_of_the_runtime_tables_reads_back_to_its_bytes(self):
        for table in ("telemetry/metrics.json", "telemetry/histograms.json"):
            for row in read_cases(table):
                with self.subTest(table=table, row=row["name"]):
                    text = row["expect"]["text"]
                    e = x.read(text)
                    self.assertEqual(x.text(e), text)
                    for family in e.families:
                        self.assertTrue(family.typed and family.help, family.name)
                        if family.type == "histogram":
                            for series in x.histograms(family):
                                self.assertEqual(series.count, series.buckets[-1][1])

    def test_the_first_four_families_are_always_there(self):
        e = x.read(read_cases("telemetry/metrics.json")[0]["expect"]["text"])
        self.assertEqual(e.names(), ["http_requests_total", "http_request_duration_seconds", "http_requests_in_flight",
                                     "http_request_failures_total"])


def exposition_of(rng):
    """A random exposition as Fortis writes one: families with HELP and TYPE, label values with every escape."""
    alphabet = ['a', 'Z', '/', '{', '}', ' ', '"', '\\', '\n', '=', ',', 'é', '0']
    families = []
    for i in range(rng.randrange(0, 5)):
        kind = rng.choice(("counter", "gauge"))
        names = [f"l{j}" for j in range(rng.randrange(0, 3))]
        series = {tuple("".join(rng.choice(alphabet) for _ in range(rng.randrange(0, 6))) for _ in names)
                  for _ in range(rng.randrange(0, 4))}
        lines = [f"# HELP f{i} Help {i}, with a \\\\ and a \\n.", f"# TYPE f{i} {kind}"]
        for values in sorted(series):
            lines.append(f"f{i}" + x.labels_text(list(zip(names, values))) + f" {rng.randrange(0, 10**6)}")
        families.append("\n".join(lines))
    return "\n".join(families) + "\n" if families else ""


class Properties(unittest.TestCase):
    @forall(exposition_of)
    def test_a_written_exposition_reads_back_to_its_bytes(self, text):
        self.assertEqual(x.text(x.read(text)), text)

    @forall(lambda rng: "".join(rng.choice('ab"\\\n{}=, ') for _ in range(rng.randrange(0, 12))))
    def test_a_label_value_survives_escaping(self, value):
        e = x.read("v" + x.labels_text([("k", value)]) + " 1\n")
        self.assertEqual(e.families[0].samples[0].label("k"), value)

    @forall(lambda rng: "".join(rng.choice('x{}"=,\\ 1#\n') for _ in range(rng.randrange(0, 20))))
    def test_any_text_reads_or_is_refused_with_a_line(self, text):
        try:
            x.read(text)
        except x.ExpositionError as error:
            self.assertGreaterEqual(error.line, 1)
            self.assertLessEqual(error.line, text.count("\n") + 1)


if __name__ == "__main__":
    unittest.main()
