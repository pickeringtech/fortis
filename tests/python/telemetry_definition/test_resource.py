"""The trace resource (Platform 6.6; X-1412): `service.version` is the package's `version:`, absent for a program that
is a single file, and `telemetry.sdk.version` the toolchain's, as fortis-runtime writes them (its
`the_resource_names_the_toolchain_and_the_package_version`); conformance/tools/otlp_check.py's `names` mode holds
all three backends to it end to end."""
import json
import tomllib
import types
import unittest

from support import ROOT
from interpreter import tracing


def resource(config):
    body = json.loads(tracing.Processor.encode(types.SimpleNamespace(config=config), []))
    return [(a["key"], a["value"]["stringValue"]) for a in body["resourceSpans"][0]["resource"]["attributes"]]


class Resource(unittest.TestCase):
    def setUp(self):
        self.config = tracing.Config.read("Shop", {"OTEL_EXPORTER_OTLP_ENDPOINT": "http://127.0.0.1:1"})

    def test_the_sdk_version_is_the_toolchains(self):
        with open(ROOT / "compiler" / "Cargo.toml", "rb") as f:
            version = tomllib.load(f)["workspace"]["package"]["version"]
        self.assertEqual(tracing.sdk_version(), version)
        self.assertIn(("telemetry.sdk.version", version), resource(self.config))

    def test_a_single_file_has_no_service_version(self):
        keys = [k for k, _ in resource(self.config)]
        self.assertEqual(keys, ["service.name", "service.instance.id", "telemetry.sdk.name", "telemetry.sdk.version"])

    def test_a_package_names_its_version_after_the_service(self):
        self.config.version = "0.5.0"
        got = resource(self.config)
        self.assertEqual([k for k, _ in got][:3], ["service.name", "service.version", "service.instance.id"])
        self.assertEqual(dict(got)["service.version"], "0.5.0")

    def test_the_interpreter_knows_its_packages_version_and_not_a_files(self):
        import parser
        import resolve
        from project import search_dir
        from interpreter.eval import Interpreter
        from interpreter.link import link
        rec = parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf"))
        directory = str(ROOT / "tests" / "cases" / "telemetry" / "names")
        ps = resolve.PackageSet(directory, search_dir(directory), rec)
        linked, entry = link(ps, rec, ps.root.manifest["entry"])
        self.assertEqual(Interpreter("", "app.ft", linked=(linked, entry)).package_version, "0.1.0")
        self.assertIsNone(Interpreter("func main() {\n}\n", "main.ft").package_version)


if __name__ == "__main__":
    unittest.main()
