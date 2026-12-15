"""The agents gate step's independent reading (conformance/tools/agents_check.py; X-1416): a part's tables read back,
and each section judged against what the toolchain's other tools state, on small inputs written here. Every judgement
passes on agreeing inputs and fails on each fault planted in them."""
import json
import unittest

from support import ROOT

import sys
sys.path.insert(0, str(ROOT / "conformance" / "tools"))
import agents_check  # noqa: E402

MODEL = "\n".join(json.dumps(r) for r in [
    {"kind": "doc-package", "name": "fixture.x"},
    {"kind": "doc-module", "module": "errors", "qualified": "fixture.x.errors", "exported": True, "doc": {"summary": "The errors."}},
    {"kind": "doc-module", "module": "main", "qualified": "fixture.x.main", "exported": False, "doc": None},
    {"kind": "doc-entry", "module": "errors", "name": "Gone", "member_of": None, "declaration_kind": "error", "exported": True, "start_line": 3,
     "doc": {"summary": "It is gone | for good."}, "card": {"authority": [], "error": {"code": "x.gone", "payload": "id: Int"}}},
    {"kind": "doc-entry", "module": "main", "name": "Late", "member_of": None, "declaration_kind": "error", "exported": True, "start_line": 9,
     "doc": None, "card": {"authority": [], "error": {"code": "x.late", "payload": None}}},
    {"kind": "doc-entry", "module": "main", "name": "main", "member_of": None, "declaration_kind": "func", "exported": False, "start_line": 12,
     "doc": None, "card": {"authority": [{"name": "Console", "via": "console"}, {"name": "Database", "via": None}], "error": None}},
    {"kind": "doc-entry", "module": "main", "name": "Store", "member_of": None, "declaration_kind": "class", "exported": False, "start_line": 20,
     "doc": None, "card": {"authority": [{"name": "Database", "via": "database"}], "error": None}},
    {"kind": "doc-entry", "module": "main", "name": "serve", "member_of": "Store", "declaration_kind": "method", "exported": False, "start_line": 22,
     "doc": None, "card": {"authority": [{"name": "RequestContext", "via": "request"}, {"name": "Database", "via": "self.database"}], "error": None}},
])

ERRORS = """### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `x.gone` | `Gone` | `id: Int` | It is gone \\| for good. |
| `x.late` | `Late` (in `fixture.x.main`) | none | none |
"""

MODULES = """### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.x.errors` (exported) | none | The errors. |
| `fixture.x.main` | `main`: Console; `Store` holds Database | none |
"""

METRICS = """### Metrics

`/metrics` is served (`operations`). The head's `metrics:` counts:

| Schema | Family | Labels |
|---|---|---|
| `SignInAttempt` v1 | `sign_in_attempt_total` | `valid: Bool` |

Every family, label and value: `fortis metrics --definitions .`.
"""

DEFINITION = {"metrics": [{"name": "http_requests_total", "labels": []},
                          {"name": "sign_in_attempt_total", "schema": "SignInAttempt", "source": "metrics: SignInAttempt.v1",
                           "labels": [{"name": "valid", "field": "valid", "type": "Bool"}]}]}

ARCHITECTURE = """### Architecture

| Layer | Modules | Authority |
|---|---|---|
| domain | `orders.domain`, `pricing.prices` (from `pricing`) | none |
| application | `orders.application` | none |
| adapters | `orders.adapters` | `DatabaseOrders` holds Database, Db |
| root | `orders.main` | `main`: Console, FileSystem |

`OrderStore` (`orders.domain`) is implemented by `DatabaseOrders` (`orders.adapters`).

`fortis check` refuses an import outward (E-ARC-001), a kit in an inner layer (E-ARC-002) and authority in an inner layer (E-ARC-003).
"""


class Reading(unittest.TestCase):
    def test_a_row_is_read_back_with_its_escaped_bars(self):
        self.assertEqual(agents_check.cells("| `a` | b \\| c | d |"), ["`a`", "b | c", "d"])
        self.assertEqual(agents_check.table(ERRORS)[1], ["`x.late`", "`Late` (in `fixture.x.main`)", "none", "none"])

    def test_a_summary_is_said_whole_or_cut(self):
        self.assertTrue(agents_check.said("A b c.", "A b\nc."))
        self.assertTrue(agents_check.said("A b…", "A b c d."))
        self.assertTrue(agents_check.said("Run `a b`…", "Run `a b c` now."))
        self.assertTrue(agents_check.said("none", None))
        self.assertFalse(agents_check.said("A c.", "A b c."))
        self.assertFalse(agents_check.said("none", "A."))

    def test_the_authority_a_cell_names(self):
        self.assertEqual(agents_check.authority_names("`main`: Console, FileSystem; other functions take Database; `Store` holds Database, Db"),
                         {"Console", "FileSystem", "Database", "Db"})
        self.assertEqual(agents_check.authority_names("functions take Clock"), {"Clock"})
        self.assertEqual(agents_check.authority_names("none"), set())


class Judging(unittest.TestCase):
    def setUp(self):
        self.model = agents_check.model_of(MODEL)

    def test_errors_and_modules_agree_with_the_model(self):
        self.assertEqual(agents_check.check_errors(ERRORS, self.model), [])
        self.assertEqual(agents_check.check_modules(MODULES, self.model), [])

    def test_a_fault_in_errors_or_modules_is_caught(self):
        for fault in (ERRORS.replace("`x.gone`", "`x.went`"), ERRORS.replace("`id: Int`", "none"), ERRORS.replace("for good.", "for now."),
                      ERRORS.replace(" (in `fixture.x.main`)", ""), "\n".join(ERRORS.splitlines()[:-1])):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_errors(fault, self.model), [])
        for fault in (MODULES.replace("`main`: Console; ", ""), MODULES.replace(" (exported)", ""), MODULES.replace("| none |\n", "| Said. |\n"),
                      MODULES.replace("Database", "Network")):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_modules(fault, self.model), [])

    def test_metrics_agree_with_the_definition(self):
        self.assertEqual(agents_check.check_metrics(METRICS, DEFINITION), [])
        for fault in (METRICS.replace("v1", "v2"), METRICS.replace(": Bool", ": Int"), METRICS.replace("`sign_in_attempt_total`", "`sign_in_total`")):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_metrics(fault, DEFINITION), [])

    def test_jobs_agree_with_the_definition(self):
        section = "### Jobs\n\n| Job | Runs | Payload | Retry | Fails |\n|---|---|---|---|---|\n" \
                  "| `Shop.sendReceipt` | when enqueued: `POST /orders` | `SendReceipt` | 1 attempt | none |\n" \
                  "| `hourly` | every 1h, UTC | none | 1 attempt | none |\n"
        definition = {"metrics": [{"name": "http_requests_total", "labels": []}],
                      "records": [{"kind": "access", "fields": []},
                                  {"kind": "job", "fields": ["kind", "job"], "values": {"job": ["x.main.Shop.sendReceipt", "x.orders.hourly"]}}]}
        self.assertEqual(agents_check.check_jobs(section, definition), [])
        for fault in (section.replace("`hourly`", "`daily`"), section.replace("`Shop.sendReceipt`", "`Receipt`"),
                      "\n".join(section.splitlines()[:-1])):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_jobs(fault, definition), [])
        swapped = section.splitlines()
        swapped[-2], swapped[-1] = swapped[-1], swapped[-2]
        self.assertNotEqual(agents_check.check_jobs("\n".join(swapped), definition), [])

    def test_a_routes_scopes_and_its_callers_need_agree_with_the_document(self):
        head = "### Routes\n\n| Route | Handler | Access | Takes | Answers | `failures:` |\n|---|---|---|---|---|---|\n"
        section = head + "| `GET /scoped` | `C.scoped` | scopes `count:read`, caller `Caller` | nothing | 200 `Int` | `job.full` 503 |\n"
        document = {"paths": {"/scoped": {"get": {"operationId": "C.scoped", "security": [{"bearer": ["count:read"]}],
                                                  "responses": {"200": {}, "503": {"content": {"application/problem+json": {"schema": {"properties": {"code": {"enum": ["job.full"]}}}}}}}}}}}
        self.assertEqual(agents_check.access_of("scopes `count:read`, caller `Caller`"), (None, ["count:read"]))
        self.assertEqual(agents_check.access_of('`Rule.Role("a")`, scopes `x`, caller `C`; 5s'), ('Rule.Role("a")', ["x"]))
        self.assertEqual(agents_check.check_routes(section, document), [])
        for fault in (section.replace("count:read", "count:write"), section.replace("scopes `count:read`, caller `Caller`", "anyone"),
                      section.replace("`job.full` 503", "`job.empty` 503")):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_routes(fault, document), [])

    def test_boundaries_agree_with_the_document_and_the_cards(self):
        section = ("### Boundaries\n\n| Where | Parameter | Arrives as | The body gets | Coercion | Fails |\n|---|---|---|---|---|---|\n"
                   "| `POST /orders` | `order` | body `OrderForm` | `Order` | `orderOf` | `UnknownItem` |\n"
                   "| `Svc.handle` | `msg` | payload `Raw` | `Clean` | `clean` | `BadId` |\n")
        document = {"paths": {"/orders": {"post": {"responses": {"422": {"x-fortis-coercion": {"order": "shop.orders.orderOf"}}}}}}}
        model = ({"name": "x"}, [], [{"declaration_kind": "method", "name": "handle", "member_of": "Svc", "module": "main", "aspects": ["@job"],
                                      "card": {"head": "export try func handle(self, msg: Clean coerced by clean, run: TaskContext)"}}])
        self.assertEqual(agents_check.check_boundaries(section, document, model), [])
        for fault in (section.replace("`orderOf`", "`orderFrom`"), section.replace("| `msg` |", "| `message` |"), "\n".join(section.splitlines()[:-1])):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_boundaries(fault, document, model), [])

    def test_the_states_authority_is_its_cards(self):
        model = agents_check.model_of(MODEL)
        line = "- **Authority:** `main` takes Console. The routes reach what the state `Store` holds: Database (`self.database`).\n"
        self.assertEqual(agents_check.check_summary(line, model), [])
        self.assertNotEqual(agents_check.check_summary(line.replace("Database (", "Network ("), model), [])
        self.assertNotEqual(agents_check.check_summary(line.replace("Database (`self.database`)", "no authority"), model), [])

    def test_a_jobs_cells_are_its_declarations(self):
        section = ("### Jobs\n\n| Job | Runs | Payload | Retry | Fails |\n|---|---|---|---|---|\n"
                   "| `Shop.send` | when enqueued: `POST /orders` | `Receipt` | `{ attempts: 3, backoff: 2s }`: 3 attempts, the wait doubling from 2s | `MailRefused` |\n"
                   "| `hourly` | every 1h, UTC | none | 1 attempt | none |\n")
        definition = {"metrics": [], "records": [{"kind": "job", "values": {"job": ["x.main.Shop.send", "x.main.hourly"]}}]}
        model = ({"name": "x"}, [], [
            {"declaration_kind": "method", "name": "send", "member_of": "Shop", "module": "main", "aspects": ["@job(retry: { attempts: 3, backoff: 2s })"],
             "card": {"fails": {"can_fail": True, "identities": ["MailRefused"], "open": False}}},
            {"declaration_kind": "func", "name": "hourly", "member_of": None, "module": "main", "aspects": ["@schedule(every: 60min)"],
             "card": {"fails": {"can_fail": False, "identities": [], "open": False}}}])
        self.assertEqual(agents_check.check_jobs(section, definition, model), [])
        for fault in (section.replace("every 1h", "every 2h"), section.replace("`{ attempts: 3, backoff: 2s }`: 3 attempts, the wait doubling from 2s", "1 attempt"),
                      section.replace("`MailRefused`", "`MailLost`"), section.replace("| none | 1 attempt | none |", "| `Tick` | 1 attempt | none |")):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_jobs(fault, definition, model), [])
        self.assertEqual(agents_check.retry_said("@job(retry: { attempts: 2, backoff: 1h, maxBackoff: 1h })"), "`{ attempts: 2, backoff: 1h, maxBackoff: 1h }`: 2 attempts, 1h apart")

    def test_architecture_agrees_with_the_view(self):
        view = (ROOT / "examples" / "showcase" / "v0.6.0-orders" / "architecture.txt").read_text(encoding="utf-8")
        roots = {"domain", "application", "adapters", "main"}
        self.assertEqual(agents_check.check_architecture(ARCHITECTURE, view, "orders", roots), [])
        for fault in (ARCHITECTURE.replace(", `pricing.prices` (from `pricing`)", ""), ARCHITECTURE.replace("is implemented by", "has"),
                      ARCHITECTURE.replace("| root | `orders.main`", "| root | `orders.app`")):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_architecture(fault, view, "orders", roots), [])

    def test_routes_agree_with_the_document(self):
        section = "### Routes\n\n| Route | Handler | Access | Takes | Answers | `failures:` |\n|---|---|---|---|---|---|\n" \
                  "| `POST /notes` | `Notes.add` | anyone | body `NewNote` | 201 `Note` | none |\n"
        document = {"paths": {"/notes": {"post": {"operationId": "Notes.add", "responses": {"201": {}, "404": {"x-fortis-errors": {"notes.gone": "Gone"}}}}},
                              "/health": {"get": {"operationId": "health"}}}}
        self.assertEqual(agents_check.check_routes(section, document), [])
        self.assertEqual(agents_check.check_routes(section.replace("| none |", "| `Gone` 404 |"), document), [])
        for fault in (section.replace("Notes.add", "Notes.put"), section.replace("201", "200"), section.replace("| none |", "| `Gone` 410 |"),
                      section.replace("| anyone |", "| `Signed.In` |")):
            with self.subTest(fault):
                self.assertNotEqual(agents_check.check_routes(fault, document), [])


class Packs(unittest.TestCase):
    def test_a_tree_that_is_not_a_git_checkout_has_its_packs_found(self):
        # 1.1.0-rc.1: the public tree, as CI checks it, is no git checkout; `git ls-files` answered nothing there and
        # the step failed on finding no part. Such a tree's AGENTS.md files are read as the hygiene check reads it
        import os
        import tempfile
        from unittest import mock
        import hygiene_check
        part = "# Agents\n\n<!-- BEGIN fortis agents: x -->\nthe part\n<!-- END fortis agents -->\n"
        files = {"AGENTS.md": "# Agents\n\nno part here\n", "pkg/AGENTS.md": part, "fenced/AGENTS.md": "```\n" + part + "```\n",
                 "build/agents-check/x/AGENTS.md": part, "pkg/NOTAGENTS.md": part, "deep/er/AGENTS.md": part}
        with tempfile.TemporaryDirectory() as tree:
            for rel, text in files.items():
                os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
                with open(os.path.join(tree, rel), "w", encoding="utf-8", newline="") as f:
                    f.write(text)
            with mock.patch.object(agents_check, "ROOT", tree), mock.patch.object(hygiene_check, "ROOT", tree):
                self.assertIsNone(hygiene_check.git_files())
                self.assertEqual(agents_check.tracked_packs(), ["deep/er", "pkg"])

    def test_a_git_checkout_reads_its_tracked_files(self):
        import hygiene_check
        from unittest import mock
        with mock.patch.object(hygiene_check, "git_files", return_value=["AGENTS.md", "examples/apps/ledger/AGENTS.md"]), \
                mock.patch.object(hygiene_check, "walked_files", side_effect=AssertionError("walked a git checkout")):
            self.assertEqual(agents_check.tracked_packs(), ["examples/apps/ledger"])


if __name__ == "__main__":
    unittest.main()
