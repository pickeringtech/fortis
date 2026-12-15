"""`fortis doc`'s pages (conformance/tools/docpages.py; P16, X-1411): from a recorded documentation model, with no compiler, the
pages in the site's look and the agent-mode file. tests/cases/docpages/shop.jsonl is a small library's model, written as
`fortisc doc --model` prints one; shop.agent.md and shop.orders.article.html are what its pages hold (FORTIS_UPDATE_GOLDEN=1
writes them again)."""
import contextlib
import io
import json
import os
import re
import subprocess
import tempfile
import unittest
from unittest import mock

from support import ROOT
import docpages

CASES = ROOT / "tests" / "cases" / "docpages"
UPDATE = os.environ.get("FORTIS_UPDATE_GOLDEN") == "1"


def shop():
    return docpages.read_model((CASES / "shop.jsonl").read_text(encoding="utf-8").split("\n"))


def entry(**fields):
    rec = {"kind": "doc-entry", "module": "m", "name": "f", "declaration": "m.f", "declaration_kind": "func", "head": "export func f()",
           "file": "src/m.ft", "line": 1, "column": 1}
    rec.update(fields)
    return docpages.entry_of(rec)


class Golden(unittest.TestCase):
    def same(self, name, text):
        path = CASES / name
        if UPDATE:
            path.write_text(text, encoding="utf-8", newline="")
        self.assertEqual(text, path.read_text(encoding="utf-8"), f"{name} changed; FORTIS_UPDATE_GOLDEN=1 writes it again")

    def test_the_agent_mode_file(self):
        self.same("shop.agent.md", docpages.agent_md(shop()))

    def test_a_module_page(self):
        page = docpages.pages(shop())["shop.orders.html"]
        self.same("shop.orders.article.html", re.search(r"<article class=\"text\">.*?</article>", page, re.S).group(0) + "\n")


class Model(unittest.TestCase):
    def test_it_reads_each_kind_of_record_and_keeps_the_lines(self):
        m = shop()
        self.assertEqual(m.name, "shop")
        self.assertEqual(m.version, "1.2.0")
        self.assertEqual([(x["module"], x["qualified"], x["page"], x["path"]) for x in m.modules],
                         [("errors", "shop.errors", "shop.errors.html", "src/errors.ft"), ("orders", "shop.orders", "shop.orders.html", "src/orders.ft")])
        self.assertEqual([e["qualified"] for e in m.by_module["orders"]],
                         ["Line", "Line.pence", "Line.quantity", "total", "linePrice", "printReceipt"])
        self.assertEqual([r["code"] for r in m.records], ["E-DOC-001"])
        self.assertEqual(len(m.lines), 11)
        self.assertEqual(m.urls["orders.Line.pence"], "shop.orders.html#Line.pence")
        self.assertEqual(m.urls["errors.EmptyCart"], "shop.errors.html#EmptyCart")

    def test_a_line_that_is_not_a_json_record_is_refused(self):
        with self.assertRaisesRegex(ValueError, "line 2 of the model is not JSON"):
            docpages.read_model(['{"kind":"doc-package","name":"p"}', "fortisc: no such command"])
        with self.assertRaisesRegex(ValueError, "line 1 of the model is not a record"):
            docpages.read_model(["[1]"])

    def test_an_entry(self):
        e = shop().by_module["orders"][3]
        self.assertEqual((e["name"], e["owner"], e["kind"], e["anchor"], e["page"], e["line"]), ("total", None, "func", "total", "shop.orders.html", 29))
        self.assertEqual(e["examples"][0]["title"], "two lines")
        self.assertEqual(e["implements"], ["PRC-02"])
        self.assertEqual(e["summary"], "The total of a cart's `lines`, in pence; see `linePrice` for one line.")

    def test_an_entry_with_no_documentation(self):
        e = entry(member_of="Line", name="quantity", declaration="m.Line.quantity", declaration_kind="field", doc=None, card=None)
        self.assertEqual((e["doc"], e["summary"], e["references"], e["anchor"]), ("", "", [], "Line.quantity"))

    def test_a_module_that_only_entries_name_still_has_a_page(self):
        m = docpages.read_model(['{"kind":"doc-package","name":"p"}',
                                 '{"kind":"doc-entry","module":"a","name":"f","head":"export func f()","file":"src/a.ft","line":1}'])
        self.assertEqual([x["page"] for x in m.modules], ["a.html"])


class Summary(unittest.TestCase):
    def test_the_first_sentence_or_the_first_paragraph(self):
        self.assertEqual(docpages.summary("A name. Built only by `parse`."), "A name.")
        self.assertEqual(docpages.summary("Sorts, e.g. by key. then more"), "Sorts, e.g. by key. then more")
        self.assertEqual(docpages.summary("One line\nand its second.\n\nAnother paragraph."), "One line and its second.")
        self.assertEqual(docpages.summary("The format:\n```text\nx\n```"), "The format:")
        self.assertEqual(docpages.summary(""), "")
        # D-2840: a sentence does not end inside a code span
        self.assertEqual(docpages.summary("Greets whoever you name: `fortis run . Ada`. Then more."), "Greets whoever you name: `fortis run . Ada`.")
        self.assertEqual(docpages.summary("Run `a. B` and `c`. Done."), "Run `a. B` and `c`.")


class Text(unittest.TestCase):
    def test_what_the_subset_leaves_out_is_shown_as_text(self):
        for line in ("# Heading", "| a | b |", "> quote", "<b>bold</b>", "---", "  ## indented"):
            with self.subTest(line=line):
                html = docpages.rendered(line, "m.html", docpages.Linker())
                self.assertTrue(html.startswith("<p>"), html)
                self.assertNotIn("<b>", html)
        self.assertIn("<ul><li>one</li><li>two</li></ul>", docpages.rendered("- one\n- two", "m.html", docpages.Linker()))

    def test_a_fenced_block_is_shown_as_written_and_never_linked(self):
        html = docpages.rendered("Before.\n\n```text\n# not escaped `Line`\n```", "m.html", docpages.Linker(), {0: ("Line", "m.html#Line")})
        self.assertIn("<pre><code># not escaped `Line`</code></pre>", html)
        self.assertNotIn('href="m.html#Line"', html)

    def test_a_resolved_span_links_to_its_entry_and_a_parameter_is_marked(self):
        html = docpages.rendered("See `Line.price()` and `line`, and `other`.", "m.html", docpages.Linker(),
                                 {0: ("Line.price()", "m.html#Line.price"), 2: ("another", "m.html#another")}, ["line"])
        self.assertIn('<a href="m.html#Line.price"><code>Line.price()</code></a>', html)
        self.assertIn('<code class="param">line</code>', html)
        self.assertIn("<code>other</code>", html)

    def test_a_link_out_of_the_pages_keeps_its_words(self):
        linker = docpages.Linker()
        html = docpages.rendered("[the guide](docs/guide.md), [a page](m.html#x) and [a site](https://example.com/)", "m.html", linker)
        self.assertIn("the guide, ", html)
        self.assertIn('<a href="m.html#x">a page</a>', html)
        self.assertIn('<a href="https://example.com/">a site</a>', html)

    def test_citations_rules_and_codes_link_to_the_published_documentation(self):
        html = docpages.rendered("As LR 8.1 and 10.3 say (LANG-08-01, PROG-PRD-24), E-NAM-001 and E-ZZZ-999.", "m.html", docpages.Linker())
        self.assertRegex(html, r'<a class="cite" href="https://fortis\.picktech\.co\.uk/docs/reference/language\.html#8\d*-[\w-]+">LR 8\.1</a>')
        self.assertIn('href="https://fortis.picktech.co.uk/docs/reference/language.html#LANG-08-01"', html)
        self.assertIn("PROG-PRD-24", html)
        self.assertNotIn("#PROG-PRD-24", html)
        self.assertIn('<a class="code" href="https://fortis.picktech.co.uk/docs/agent/codes.html#E-NAM-001">E-NAM-001</a>', html)
        self.assertNotIn("#E-ZZZ-999", html)


class Card(unittest.TestCase):
    def test_a_function_card(self):
        card = {"authority": [{"name": "Console", "via": "console"}, {"name": "FileSystem", "via": "fileSystem"}],
                "effects": [{"name": "io"}, {"name": "mutate"}, {"name": "alloc"}], "claims": ["try", "PublicApi"],
                "fails": {"can_fail": True, "identities": ["JournalHasErrors"], "open": True}, "cost": {"alloc": True, "block": True}}
        self.assertEqual(docpages.card_rows(entry(card=card)), [
            ("Authority", "Console (console), FileSystem (fileSystem)"), ("Effects", "PublicApi, io, mutate"),
            ("Fails", "`JournalHasErrors`, and others: the set is open"), ("Cost", "allocates; blocks the thread")])

    def test_a_row_with_nothing_to_say_says_none(self):
        self.assertEqual(docpages.card_rows(entry(card={"fails": None, "cost": {}})),
                         [("Authority", "none"), ("Effects", "none"), ("Fails", "none"), ("Cost", "none")])
        self.assertEqual(docpages.card_rows(entry(card=None)), [])

    def test_failures(self):
        self.assertEqual(docpages.fails_text({"can_fail": True, "identities": ["NoQuotes"], "open": False, "written": True, "callers_see_open": False}), "`NoQuotes`")
        self.assertEqual(docpages.fails_text({"can_fail": True, "identities": ["A", "B"], "open": False, "written": False, "callers_see_open": True}),
                         "`A`, `B`; callers in other modules see it open: write `fails A or B` to promise it")
        self.assertEqual(docpages.fails_text({"can_fail": True, "identities": [], "open": True}), "open: it can fail with failures no error declares")
        self.assertEqual(docpages.fails_text({"can_fail": False, "identities": [], "open": False}), "none")
        self.assertEqual(docpages.fails_text(None), "none")

    def test_cost_shows_a_stated_complexity_as_stated(self):
        self.assertEqual(docpages.cost_text({"alloc": True, "suspend": True, "stated": "O(n log n)"}), "allocates; suspends; O(n log n), stated")
        self.assertEqual(docpages.cost_text({"noalloc": True}), "`noalloc`")

    def test_a_type_card_and_an_error_card(self):
        self.assertEqual(docpages.card_rows(entry(declaration_kind="class", card={"authority": [{"name": "Database", "via": "self.database"}], "cleanup": True})),
                         [("Authority", "Database (self.database)"), ("Cleanup", "destroying a value runs a cleanup")])
        error = {"authority": [], "cleanup": None, "error": {"code": "ledger.usage", "payload": "problem: UsageProblem, argument: Int"}}
        self.assertEqual(docpages.card_rows(entry(declaration_kind="error", card=error)),
                         [("Authority", "none"), ("Code", "`ledger.usage`, payload `problem: UsageProblem, argument: Int`")])

    def test_examples_and_implements_rows(self):
        rows = dict(docpages.card_rows(entry(card={}, examples=[{"title": "a", "line": 3, "end_line": 3, "text": "test \"a\" {}"}], implements=["P-1", "P-2"])))
        self.assertEqual((rows["Examples"], rows["Implements"]), ("“a”", "P-1, P-2"))


class Pages(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        (ROOT / "build").mkdir(exist_ok=True)
        cls.folder = tempfile.TemporaryDirectory(dir=ROOT / "build")
        cls.addClassCleanup(cls.folder.cleanup)
        cls.out = os.path.join(cls.folder.name, "doc")
        cls.count = docpages.write(shop(), cls.out, "1.1.0")

    def read(self, name):
        with open(os.path.join(self.out, name), encoding="utf-8") as f:
            return f.read()

    def test_every_file_is_written_and_every_link_resolves(self):
        self.assertEqual(self.count, 3)
        for name in ("index.html", "shop.errors.html", "shop.orders.html", "agent.md", "model.jsonl", "search.js",
                     *(f"assets/{a}" for a in (*docpages.ASSETS, "package.css"))):
            self.assertTrue(os.path.isfile(os.path.join(self.out, name)), name)
        problems, n = docpages.check(self.out)
        self.assertEqual(problems, [])
        self.assertGreater(n, 50)

    def test_the_pages_have_the_sites_look(self):
        page = self.read("shop.orders.html")
        for part in ('<body class="docs mode-spec" data-root="." data-search="search.js">', '<nav class="side" id="docs-chapters"',
                     '<aside class="toc">', '<article class="text">', 'href="./assets/style.css"', 'src="./assets/site.js"',
                     '<a class="brand" href="./index.html">shop</a>', "made by <code>fortis doc</code> with Fortis 1.1.0"):
            self.assertIn(part, page)
        with open(os.path.join(docpages.ROOT, "docs", "site", "style.css"), encoding="utf-8") as f:
            self.assertEqual(self.read("assets/style.css"), f.read())

    def test_the_errors_module_is_the_errors_page(self):
        page = self.read("shop.errors.html")
        self.assertIn("<h1>Errors</h1>", page)
        self.assertIn('<h2 id="errors">Errors', page)
        self.assertIn('<li><a href="shop.errors.html" aria-current=page>Errors</a></li>', page)
        index = self.read("index.html")
        self.assertIn('<a href="shop.errors.html#EmptyCart"><code>EmptyCart</code></a></td><td><code>shop.empty_cart</code>', index)

    def test_the_package_page(self):
        index = self.read("index.html")
        self.assertIn("<h1>shop</h1>", index)
        self.assertIn("<th scope=\"row\">Authority</th><td>Console</td>", index)
        self.assertIn("The guide is not part of the pages.", index)        # the README's link out of the pages keeps its words
        self.assertIn('<a href="shop.orders.html"><code>shop.orders</code></a></td><td>Carts and their totals.</td>', index)

    def test_the_search_index_has_the_package_its_modules_and_entries(self):
        text = self.read("search.js")
        index = json.loads(text[len("window.FORTIS_SEARCH = "):-2])
        self.assertEqual({e["m"] for e in index}, {"home", "spec"})
        self.assertIn({"u": "shop.orders.html#total", "p": "shop.orders", "h": "total"}, [{k: e[k] for k in "uph"} for e in index])
        self.assertNotIn("`", text)

    def test_the_model_is_kept_as_it_was_read(self):
        self.assertEqual(self.read("model.jsonl"), (CASES / "shop.jsonl").read_text(encoding="utf-8"))

    def test_a_run_that_fails_leaves_the_last_pages(self):
        before = self.read("index.html")
        with mock.patch.object(docpages, "agent_md", side_effect=RuntimeError("stop")):
            with self.assertRaises(RuntimeError):
                docpages.write(shop(), self.out)
        self.assertEqual(self.read("index.html"), before)
        self.assertEqual(sorted(os.listdir(os.path.dirname(self.out))), ["doc"])

    def test_the_directory_is_replaced_whole(self):
        out = os.path.join(self.folder.name, "again")
        os.makedirs(out)
        with open(os.path.join(out, "old.html"), "w", encoding="utf-8", newline="") as f:
            f.write("old")
        docpages.write(shop(), out)
        self.assertNotIn("old.html", os.listdir(out))


class Corpus(unittest.TestCase):
    """The documentation corpus's model (conformance/doc/drift/expect.jsonl, what `fortisc doc --model` prints for a package
    whose comments went stale), rendered: the schema both streams hold to."""

    def test_the_drift_packages_pages_build_and_link_what_resolves(self):
        with open(ROOT / "conformance" / "doc" / "drift" / "expect.jsonl", encoding="utf-8") as f:
            model = docpages.read_model(f.read().split("\n"))
        self.assertEqual([m["page"] for m in model.modules], ["drift.checkout.names.html", "drift.checkout.orders.html"])
        self.assertEqual({r["code"] for r in model.records}, {"E-DOC-001", "E-DOC-002", "E-DOC-003"})
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as d:
            out = os.path.join(d, "doc")
            self.assertEqual(docpages.write(model, out), 3)
            self.assertEqual(docpages.check(out)[0], [])
            with open(os.path.join(out, "drift.checkout.orders.html"), encoding="utf-8") as f:
                page = f.read()
            with open(os.path.join(out, "drift.checkout.names.html"), encoding="utf-8") as f:
                names = f.read()
        # a claim that resolves links to its entry; a span that names nothing stays code
        self.assertIn('fails <a href="drift.checkout.orders.html#EmptyCart"><code>EmptyCart</code></a>', page)
        self.assertIn("see <code>Line.price</code> for one line", page)
        self.assertIn("Built only by <code>Name.parse</code>", names)
        self.assertIn('<section class="entry" id="Name.from">', names)
        # the block that does not parse is still shown, as written
        self.assertIn("let best = cheapestLine(lines) or fail\n", re.sub(r"<[^>]+>", "", page))


class Command(unittest.TestCase):
    def test_it_renders_a_model_on_disk_and_checks_its_links(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as d:
            out = os.path.join(d, "doc")
            with mock.patch("sys.stdout") as stdout:
                self.assertEqual(docpages.main([str(CASES / "shop.jsonl"), "--out", out]), 0)
            said = "".join(c.args[0] for c in stdout.write.call_args_list)
            self.assertIn("docpages: 3 pages and agent.md for shop", said)
            self.assertIn("0 broken", said)

    def test_it_needs_a_model_and_a_folder(self):
        with mock.patch("sys.stderr"):
            self.assertEqual(docpages.main([]), 2)
            self.assertEqual(docpages.main([str(CASES / "shop.jsonl")]), 2)


class FortisDoc(unittest.TestCase):
    """bin/fortis's `doc`, with what fortisc prints given to it: the model, or a check's records."""

    @classmethod
    def setUpClass(cls):
        import runpy
        # the command's own globals (run_path gives back a copy of them), so that what is set here is what it reads
        cls.command = runpy.run_path(str(ROOT / "bin" / "fortis"))["command_main"].__globals__
        cls.command["FORTISC"] = str(ROOT / "bin" / "fortis")          # a file that exists: fortisc itself is not run here
        (ROOT / "build").mkdir(exist_ok=True)
        cls.folder = tempfile.TemporaryDirectory(dir=ROOT / "build")
        cls.addClassCleanup(cls.folder.cleanup)

    def run_doc(self, args, stdout, code=0):
        package = os.path.join(self.folder.name, f"shop{len(os.listdir(self.folder.name))}")
        os.makedirs(os.path.join(package, "src"))
        given = subprocess.CompletedProcess([], code, stdout=stdout, stderr="")
        out = io.StringIO()
        with mock.patch("subprocess.run", return_value=given) as run, contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            status = self.command["command_main"](["doc", package, *args])
        return status, out.getvalue(), run, package

    def test_it_writes_the_pages_and_prints_the_records_and_a_summary(self):
        status, out, run, package = self.run_doc(["--format", "json", "--private", "--lint-level", "strict"],
                                                 (CASES / "shop.jsonl").read_text(encoding="utf-8"))
        self.assertEqual(status, 0)
        self.assertEqual(run.call_args.args[0][1:], ["doc", package, "--model", "--private", "--lint-level", "strict"])
        lines = [json.loads(l) for l in out.splitlines()]
        self.assertEqual([l.get("code") or l["kind"] for l in lines], ["E-DOC-001", "doc-summary"])
        self.assertEqual({k: lines[1][k] for k in ("pages", "warnings")}, {"pages": 3, "warnings": 1})
        self.assertTrue(lines[1]["index"].endswith("/build/doc/index.html"))
        self.assertTrue(os.path.isfile(os.path.join(package, "build", "doc", "agent.md")))

    def test_the_text_form(self):
        status, out, _, package = self.run_doc(["--format", "text", "--out", os.path.join(self.folder.name, "pages")],
                                               (CASES / "shop.jsonl").read_text(encoding="utf-8"))
        self.assertEqual(status, 0)
        self.assertIn("E-DOC-001", out)
        self.assertIn("fortis doc: 3 pages and agent.md for shop, 1 warning; open ", out)
        self.assertTrue(os.path.isfile(os.path.join(self.folder.name, "pages", "index.html")))
        self.assertFalse(os.path.exists(os.path.join(package, "build")))

    def test_a_package_that_does_not_check_writes_nothing(self):
        record = {"file": "src/a.ft", "line": 1, "column": 1, "severity": "error", "code": "E-NAM-001", "rule": "LANG-04-01", "class": "Name",
                  "status": "violated", "message": "unknown name `x`", "fields": {"name": "x", "candidates": []}}
        status, out, _, package = self.run_doc(["--format", "json"], json.dumps(record) + "\n", code=1)
        self.assertEqual(status, 1)
        self.assertEqual(json.loads(out)["code"], "E-NAM-001")
        self.assertFalse(os.path.exists(os.path.join(package, "build")))

    def test_model_is_fortiscs_own(self):
        seen = []
        with mock.patch.dict(self.command, {"production": lambda cmd, rest: seen.append((cmd, rest)) or 0}):
            self.assertEqual(self.command["command_main"](["doc", ".", "--model"]), 0)
        self.assertEqual(seen, [("doc", [".", "--model"])])


if __name__ == "__main__":
    unittest.main()
