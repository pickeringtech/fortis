"""Where the live view finds the service (telemetry/scrape.py's `locate`; PROG-PRD-67; X-1412): each row of
tests/cases/telemetry/port.json gives a configuration class, the files of a development root and an environment, and
the address, port and layer the view reads, or why it cannot tell. Every row holds a secret canary in the
environment, and some in `.env`, which no output may show. interpreter/config.py's `resolve`, which reads the one key,
is held to `load` on every row of tests/cases/config/loader.json whose schema has a port."""
import json
import unittest

from support import read_cases, table_tests
from interpreter import config
from telemetry import scrape as S

CANARY = "CANARY-7f3a9c-never-shown"


def locate(data):
    fields = [tuple(f) for f in data["fields"]]
    place = S.locate({"service": {"listens": data["listens"]}}, lambda q: fields if q == "main.Settings" else [],
                     {"environment": data["environment"], "files": data["files"], "dotenv_world_readable": data["dotenv_world_readable"],
                      "args": []})
    return place


def check(test, data, expect):
    place = locate(data)
    got = {"problem": place.problem} if place.problem else {"url": place.url, "port_from": place.port_from, "notes": place.notes}
    test.assertEqual(got, expect)
    test.assertNotIn(CANARY, repr(place))


class Rows(unittest.TestCase):
    pass


table_tests(Rows, "telemetry/port.json", check)


class Canaries(unittest.TestCase):
    def test_every_row_holds_a_canary_the_view_never_shows(self):
        rows = read_cases("telemetry/port.json")
        self.assertTrue(all(CANARY in json.dumps(r["input"]["environment"]) for r in rows))
        self.assertTrue(any(CANARY in json.dumps(r["input"]["files"]) for r in rows))


class ResolveIsLoad(unittest.TestCase):
    SPELLINGS = ("port", "APP__PORT", "--port")

    def test_resolve_agrees_with_load_on_every_row_that_has_a_port(self):
        checked = 0
        for row in read_cases("config/loader.json"):
            schema, inputs = row["input"]["schema"], row["input"]["inputs"]
            if not any(f["name"] == "port" and f["type"] != "section" for f in schema["fields"]):
                continue
            checked += 1
            loaded, got = config.load(schema, inputs), config.resolve(schema, inputs, ["port"])
            with self.subTest(row=row["name"]):
                if "value" in loaded:
                    self.assertNotIn("failure", got)
                    if "port" in loaded["value"]:
                        self.assertEqual(got["value"], loaded["value"]["port"])
                        self.assertNotEqual(got["source"], "initialiser")
                    else:
                        self.assertIsNone(got["value"])
                elif "failure" in got:
                    # the same failure, or one about the port itself that load did not reach first
                    self.assertTrue(got["failure"] == loaded["failure"] or got["failure"]["key"] in self.SPELLINGS,
                                    (got["failure"], loaded["failure"]))
                else:
                    # load stopped at another key: resolve ignores it, unless the failure is the port's
                    self.assertNotIn(loaded["failure"]["key"], self.SPELLINGS, loaded["failure"])
        self.assertGreater(checked, 50)

    def test_the_layer_that_set_it(self):
        schema = {"fields": [{"name": "port", "type": "int", "optional": False, "default": True, "lo": 1, "hi": 65535},
                             {"name": "token", "type": "secret", "optional": False, "default": False, "lo": None, "hi": None}]}
        base = {"environment": {}, "files": {}, "dotenv_world_readable": False, "args": []}
        self.assertEqual(config.resolve(schema, base, ["port"]), {"value": None, "source": "initialiser"})
        self.assertEqual(config.resolve(schema, dict(base, files={"config/base.yaml": "port: 81\n"}), ["port"]),
                         {"value": 81, "source": "config/base.yaml"})
        self.assertEqual(config.resolve(schema, dict(base, args=["--port", "82"]), ["port"]), {"value": 82, "source": "arguments"})
        # load fails here (the token is required and missing); resolve reads the port alone
        self.assertIn("failure", config.load(schema, base))

    def test_a_section_or_an_unknown_path_is_no_leaf(self):
        schema = {"fields": [{"name": "limits", "type": "section", "optional": False, "default": True, "lo": None, "hi": None, "fields": []}]}
        with self.assertRaises(ValueError):
            config.resolve(schema, {}, ["limits"])
        with self.assertRaises(ValueError):
            config.resolve(schema, {}, ["port"])


class SchemaRow(unittest.TestCase):
    def test_the_types_the_view_reads(self):
        self.assertEqual(S.schema_row("port", "Int<1..65535>", True),
                         {"name": "port", "optional": False, "default": True, "lo": 1, "hi": 65535, "type": "int"})
        self.assertEqual(S.schema_row("port", "UInt16", False)["hi"], 65535)
        self.assertEqual(S.schema_row("address", "String<scalars:1..200>?", True),
                         {"name": "address", "optional": True, "default": True, "lo": 1, "hi": 200, "type": "string"})
        self.assertIsNone(S.schema_row("key", "Secret[String]", False))
        self.assertIsNone(S.schema_row("port", "Port", True))


if __name__ == "__main__":
    unittest.main()
