"""The v0.4 seed resolves through ordinary kit imports in both checkers."""
import unittest
from support import ROOT, table_tests
import names
import parser
import tree
import features_check
from checker.check import check_source

LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))

def check(test, data, expect):
    records = check_source(LIB, data["source"], "web_seed.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)

class WebSeed(unittest.TestCase):
    def test_http_imports_no_web_package(self):
        module = LIB.modules["fortis.http.server"]
        parsed = module.tree
        self.assertEqual(tree.imports(parsed), [])

    def test_api_credentials_import_no_data_package(self):
        imports = tree.imports(LIB.modules["fortis.security"].tree)
        self.assertTrue(imports)
        self.assertTrue(all(i["path"] == ["fortis", "host"] for i in imports), imports)

    def test_request_context_refuses_unminted_seed_fields(self):
        from interpreter.eval import Interpreter
        from interpreter.http_host import REQUEST_CONTEXT
        from interpreter.values import Instance, FortisError
        runtime = object.__new__(Interpreter)
        value = Instance(REQUEST_CONTEXT, {})
        for field in ("session", "csrf"):
            with self.assertRaisesRegex(FortisError, "kit not available"):
                runtime.field(value, field)

    def test_prefix_features(self):
        self.assertEqual(features_check.MODULES["fortis.web"], "web")
        self.assertEqual(features_check.MODULES["fortis.security"], features_check.MODULES["fortis.data"])

table_tests(WebSeed, "web/seed.json", check)
