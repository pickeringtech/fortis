"""The guide's error pages hold every diagnostic code of the specification, each with an example, and the site's links to a
code go to the entry in the guide and to the row in the agent mode."""
import importlib.util
import re
import unittest

from support import ROOT

_spec = importlib.util.spec_from_file_location("fortis_docsite_errors", ROOT / "conformance" / "tools" / "site.py")
docsite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(docsite)
from cite_check import github_anchor  # noqa: E402  (site.py puts conformance/tools on the path)
from docset_check import fences  # noqa: E402

GUIDE = ROOT / "docs" / "guide"
CODE = re.compile(r"\b[EW]-[A-Z]{2,4}-\d{3}\b")
HEADING = re.compile(r"## ([EW]-[A-Z]{2,4}-\d{3}): (.+) \(((?:LR|Platform) [\d., ]+)\)")
NOT_REPORTED = "## Codes that no tool reports yet"
# what `fortis check PATH` cannot give: a warning or an error about a manifest, a lockfile or a target, another command's
# finding, a limit, or a fault of the toolchain. Their entries show the input and what the tool printed.
SHOWN = {"E-NAM-008", "E-NAM-010", "E-NAM-011", "E-NAM-012", "E-NAM-013", "E-REF-004", "E-NAM-020", "E-NAM-021", "E-NAM-030", "E-NAM-031", "E-NAM-032", "E-ARC-004",
         "E-EFF-030", "E-EFF-040", "E-HTTP-006", "E-TRC-001", "E-TRC-002", "E-TRC-003", "E-TRC-004", "E-DOC-001", "E-DOC-002", "E-DOC-003", "E-DOC-004", "E-LIM-001", "E-LIM-002", "E-LIM-003",
         "E-LIM-004", "E-LIM-005", "E-INT-001", "E-INT-002", "E-INT-003", "E-INT-004", "E-TEL-001", "E-TEL-002", "E-TEL-003", "E-TEL-004",
         "E-TEL-005", "E-TEL-006", "E-TEL-007", "E-TEL-008", "E-TEL-009", "E-TEL-010", "E-TEL-011", "E-TEL-012", "E-TEL-013"}


def read(path):
    return path.read_text(encoding="utf-8")


def entries():
    """[(page, heading line, its blocks, its text)] for every `##` section of every error page."""
    out = []
    for path in sorted(GUIDE.glob("errors-*.md")):
        text = read(path)
        lines, blocks = text.split("\n"), fences(text)
        fenced = {i for b in blocks for i in range(b["open"], b["close"] + 1)}
        starts = [i for i, l in enumerate(lines) if l.startswith("## ") and i not in fenced]
        for i, end in zip(starts, starts[1:] + [len(lines)]):
            out.append((path.name, lines[i], [b for b in blocks if i < b["open"] < end], "\n".join(lines[i + 1:end])))
    return out


class Entries(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.entries = entries()
        cls.index = read(GUIDE / "errors.md")

    def test_every_code_has_one_entry_or_is_listed_as_not_reported(self):
        catalogue = set()
        for page in ("Fortis_Language_Reference.md", "Fortis_Platform_Specification.md", "agent/codes.md"):
            catalogue |= set(CODE.findall(read(ROOT / "docs" / page)))
        have = [HEADING.fullmatch(h).group(1) for _, h, _, _ in self.entries]
        listed = re.findall(r"^\| ([EW]-[A-Z]{2,4}-\d{3}) \|", self.index.split(NOT_REPORTED, 1)[1], re.M)
        self.assertEqual(len(have), len(set(have)), "a code has two entries")
        self.assertEqual(sorted(have + listed), sorted(catalogue))

    def test_every_entry_shows_its_code_and_points_to_its_rule(self):
        shown = set()
        for page, heading, blocks, text in self.entries:
            code = HEADING.fullmatch(heading).group(1)
            with self.subTest(code=code):
                rejected = [b for b in blocks if b["lang"] == "fortis" and re.match(rf"// reject: .*\b{code}\b", b["lines"][0])]
                if not rejected:
                    shown.add(code)
                    self.assertTrue(any(b["lang"] in ("console", "text", "yaml", "fortis") for b in blocks), "no example")
                elif not any(b["lang"] == "fortis" and b["lines"][0].startswith("// accept") for b in blocks):
                    self.fail("a rejected program and no corrected one")
                more = text.split("*Read more:*")
                self.assertEqual(len(more), 2, "one `Read more` line")
                self.assertRegex(more[1], r"\]\([\w-]+\.md")                 # a chapter of the guide
                self.assertRegex(more[1], r"\b(?:LR|Platform) (?:\d|[A-E]\b)")  # the rule
        self.assertEqual(shown, SHOWN)

    def test_the_index_is_the_headings(self):
        rows = re.findall(r"^\| \[([EW]-[\w-]+)\]\(([^)]+)\) \| (.+) \| ([^|]+) \|$", self.index, re.M)
        want = {}
        for page, heading, _, _ in self.entries:
            code, title, section = HEADING.fullmatch(heading).groups()
            want[code] = (code, f"{page}#{github_anchor(heading[3:])}", title, section)
        self.assertEqual(sorted(rows), sorted(want.values()))

    def test_the_guide_lists_every_page(self):
        readme = read(GUIDE / "README.md")
        for path in sorted(GUIDE.glob("errors*.md")):
            self.assertIn(f"({path.name})", readme)


class Links(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.linker = docsite.Linker(docsite.pages(), docsite.CODE_INDEX)

    def link(self, page, code):
        return re.search(r'href="([^"]+)"', docsite.Page(page, self.linker).inline(f"see `{code}`")).group(1)

    def test_a_code_leads_to_the_mode_of_the_page(self):
        self.assertEqual(self.link("docs/guide/07-ownership.md", "E-OWN-001"), "errors-ownership.html#E-OWN-001")
        self.assertEqual(self.link("docs/agent/07-ownership.md", "E-OWN-001"), "codes.html#E-OWN-001")
        self.assertEqual(self.link("README.md", "E-OWN-001"), "guide/errors-ownership.html#E-OWN-001")
        self.assertEqual(self.link("docs/Fortis_Language_Reference.md", "E-OWN-001"), "../guide/errors-ownership.html#E-OWN-001")
        self.assertEqual(self.link("docs/guide/errors-ownership.md", "E-OWN-001"), "#E-OWN-001")
        # the agent mode's index has no row of its own for this one
        self.assertEqual(self.link("docs/agent/web-service.md", "E-HTTP-001"), "../guide/errors-kits.html#E-HTTP-001")

    def test_a_code_without_an_entry_stays_words(self):
        self.assertNotIn("href", docsite.Page("docs/guide/data.md", self.linker).inline("`W-DATA-001` and E-XXX-999"))

    def test_an_entry_has_its_code_and_its_heading_as_addresses(self):
        html = docsite.Page("docs/guide/errors-ownership.md", self.linker).render("## E-OWN-001: a title (LR 7.5)\n\ntext\n")
        self.assertIn('<h2 id="E-OWN-001"><span id="e-own-001-a-title-lr-75"></span>E-OWN-001: a title (LR 7.5)', html)
        # a chapter's own heading about a code is no entry
        html = docsite.Page("docs/agent/10-outcomes.md", self.linker).render("## E-OWN-001: a title (LR 7.5)\n")
        self.assertIn('<h2 id="e-own-001-a-title-lr-75">', html)

    def test_the_two_indexes_are_each_others_counterpart(self):
        cover = {p: docsite.covers(p) for p in docsite.pages()}
        human = [p for p in docsite.pages() if docsite.mode_of(p) == "human"]
        agent = [p for p in docsite.pages() if docsite.mode_of(p) == "agent"]
        self.assertEqual(docsite.counterpart_of(docsite.CODE_INDEX, human, cover), docsite.ERROR_INDEX)
        self.assertEqual(docsite.counterpart_of(docsite.ERROR_INDEX, agent, cover), docsite.CODE_INDEX)
        self.assertEqual(docsite.counterpart_of("docs/guide/errors-types.md", agent, cover), docsite.CODE_INDEX)
        self.assertEqual(docsite.counterpart_of("docs/guide/07-ownership.md", agent, cover), "docs/agent/07-ownership.md")


class LexicalExamples(unittest.TestCase):
    def test_an_example_that_does_not_lex_is_classed_around_its_fault(self):
        text = "// reject: E-SYN-010\nfunc f() {\n  discard ```html <p>     // reject: E-SYN-010\n}"
        self.assertIsNone(docsite.highlight.fortis(text))
        classes = docsite.lexical_example(text)
        self.assertEqual(len(classes), len(text))
        html = docsite.highlight.to_html(text, classes)
        self.assertEqual(docsite.highlight.plain(html), text)
        self.assertIn('<span class="t-keyword">func</span>', html)
        self.assertIn('  discard ```html &lt;p&gt;     <span class="t-reject">// reject: E-SYN-010</span>', html)

    def test_any_other_block_that_does_not_lex_has_none(self):
        self.assertIsNone(docsite.lexical_example("// accept\nfunc f() { discard ```html <p> }"))


if __name__ == "__main__":
    unittest.main()
