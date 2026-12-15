"""A page of the documentation: where it is, its text, what is on it and the pages beside it; its code under a bar that says what the
checkers say; and the same look as the rest of the website (D-2340, D-2352)."""
import html
import importlib.util
import json
import re
import tempfile
import unittest
from unittest import mock

from support import ROOT

_spec = importlib.util.spec_from_file_location("fortis_docsite_pages", ROOT / "conformance" / "tools" / "site.py")
docsite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(docsite)

STYLE = (ROOT / "docs" / "site" / "style.css").read_text(encoding="utf-8")
SCRIPT = (ROOT / "docs" / "site" / "site.js").read_text(encoding="utf-8")


def rules(css):
    """The rules of a sheet, each as one line of words."""
    return {" ".join(r.split()) for r in re.findall(r"[^{}]+\{[^{}]*\}", re.sub(r"/\*.*?\*/", "", css, flags=re.S))}


class Pages(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        (ROOT / "build").mkdir(exist_ok=True)
        cls.folder = tempfile.TemporaryDirectory(dir=ROOT / "build")
        cls.addClassCleanup(cls.folder.cleanup)
        cls.out = ROOT / "build" / cls.folder.name / "site"
        # the colours of Fortis code need fortisc, which a checkout may not have built: these tests are about what is around it
        with mock.patch.object(docsite, "highlight_all", lambda blocks, work: {}):
            cls.pages = docsite.render_site(str(cls.out))[0]

    def read(self, name):
        return (self.out / name).read_text(encoding="utf-8")

    def test_every_page_is_in_the_list_of_its_set_once_and_is_marked_there(self):
        for page in self.pages:
            here = docsite.address(page[:-3] + ".html")
            with self.subTest(page=page):
                side = re.search(r'<nav class="side".*?</nav>', self.read(here), re.S).group()
                self.assertEqual(side.count("aria-current=page"), 1)
                self.assertEqual(side.count("aria-current=true"), 1)
                links = re.findall(r'<li><a href="([^"]+)"', side)
                self.assertEqual(len(set(links)), len(links))

    def test_an_id_is_used_once_on_a_page(self):
        for page in [docsite.address(p[:-3] + ".html") for p in self.pages] + ["index.html"]:
            ids = re.findall(r'\sid="([^"]+)"', re.sub(r"<pre>.*?</pre>", "", self.read(page), flags=re.S))
            with self.subTest(page=page):
                self.assertEqual(sorted(i for i in set(ids) if ids.count(i) > 1), [])

    def test_the_chapters_are_grouped_and_in_order(self):
        side = re.search(r'<nav class="side".*?</nav>', self.read("agent/index.html"), re.S).group()
        self.assertEqual(re.findall(r"<summary>([^<]+)", side), ["Start here", "The language", "Build something", "Error codes", "Look it up"])
        chapters = [h for h in re.findall(r'<li><a href="(\d\d-[^"]+)"', side)]
        self.assertEqual(chapters, sorted(chapters, key=lambda c: (int(c[:2]), chapters.index(c))))

    def test_a_page_says_where_it_is_and_what_is_beside_it(self):
        page = self.read("guide/06-types.html")
        crumbs = re.search(r'<ol class="crumbs">(.*?)</ol>', page).group(1)
        self.assertEqual(re.sub(r"<[^>]+>", " ", crumbs).split(), ["Docs", "Guide", "Types"])
        self.assertIn('<a class="prev" href="05-statements.html"><small>Previous</small>Statements and expressions</a>', page)
        self.assertIn('<a class="next" href="06-proofs.html"><small>Next</small>', page)
        self.assertIn('<a class="where" href="#docs-chapters">', page)                # without a script, the list is under the page
        self.assertIn('id="docs-chapters"', page)

    def test_on_this_page_lists_its_headings(self):
        page = self.read("guide/06-types.html")
        article = re.search(r'<article class="text">.*?</article>', page, re.S).group()
        headings = re.findall(r'<h[23] id="([^"]+)"', article)
        toc = re.search(r'<aside class="toc">.*?</aside>', page, re.S).group()
        self.assertEqual(re.findall(r'href="#([^"]+)"', toc), headings)
        self.assertEqual((toc.count("<ol>"), toc.count("<li>")), (toc.count("</ol>"), toc.count("</li>")))
        self.assertIn('<a href="#E-OWN-020"><code>E-OWN-020</code> ', self.read("guide/errors-ownership.html"))

    def test_code_stands_under_what_the_checkers_say_of_it(self):
        page = self.read("guide/errors-ownership.html")
        self.assertRegex(page, r'<div class="code reject" data-lang="fortis"><p class="code-bar"><span>Fortis</span><span class="verdict">Refused: <a class="code" href="#E-OWN-020">E-OWN-020</a></span>')
        self.assertIn('<span class="verdict">Accepted</span>', page)
        self.assertRegex(page, r'<span class="hit">[^\n]*// reject: E-OWN-020</span>\n')
        self.assertIn("<b>guide.billing/src/invoices.ft</b>", self.read("guide/04-modules.html"))
        # every block has its copy button, and what a page shows is the source's text
        self.assertEqual(page.count('<button class="take"'), page.count("<pre><code>"))
        block = re.search(r'data-lang="fortis">.*?<pre><code>(.*?)</code></pre>', page, re.S).group(1)
        self.assertIn(docsite.highlight.plain(block), (ROOT / "docs/guide/errors-ownership.md").read_text(encoding="utf-8"))

    def test_the_tools_records_have_their_parts_and_a_programs_own_output_is_plain(self):
        page = self.read("guide/errors.html")
        self.assertRegex(page, r'<span class="t-place">basket\.ft:8:11</span>.*<span class="t-reject">error</span> <span class="t-code">E-OWN-020</span>')
        own = [b for p in self.pages for b in re.findall(r'<div class="code accept".*?</div>\n<div class="code result" data-lang="output">(.*?)</div>', self.read(docsite.address(p[:-3] + ".html")), re.S)]
        self.assertGreater(len(own), 100)
        self.assertEqual([b for b in own if 'class="t-' in b], [])

    def test_a_wide_table_is_read_a_row_at_a_time_on_a_phone(self):
        page = docsite.Page("README.md", docsite.Linker(["README.md"], None))
        wide = page.render("| Command | `Output` | Use |\n|---|---|---|\n| a | the records of a check, a line each | b |\n")
        self.assertIn('<div class="table stacks">', wide)
        self.assertIn('<td data-th="Output">the records', wide)
        self.assertIn('<div class="table"><table>', page.render("| A | B | C |\n|---|---|---|\n| 1 | 2 | 3 |\n"))

    def test_the_front_page_leads_to_every_chapter(self):
        page = self.read("index.html")
        links = set(re.findall(r'href="([^"#]+)"', page))
        for p in self.pages:
            if re.fullmatch(r"docs/guide/(\d\d-.*|tour|web-.*|data|production|scale|errors|library|from-.*)\.md", p):
                self.assertIn(docsite.address(p[:-3] + ".html"), links)
        # pasted whole into a new terminal, its lines work: `fortis` is on the path before it is used (X-1368)
        lines = docsite.START.split("\n")
        self.assertEqual(lines[:2], ["curl -fsSL https://fortis.picktech.co.uk/install.sh | sh", 'export PATH="$HOME/.fortis/bin:$PATH"'])
        self.assertIn('<span class="t-command">fortis</span> <span class="t-subcommand">run</span>', page)

    def test_the_search_index_is_loaded_only_when_it_is_wanted(self):
        page = self.read("guide/06-types.html")
        name = re.search(r'data-search="(search-[0-9a-f]{8}\.js)"', page).group(1)
        self.assertNotIn(f'src="../{name}"', page)
        index = json.loads(self.read(name).removeprefix("window.FORTIS_SEARCH = ").rstrip(";\n"))
        self.assertIn("reference/language.html#LANG-07-04", {e["u"] for e in index})
        self.assertFalse([e for e in index if "Copy" == e["x"][:4]])
        for e in index:
            self.assertTrue((self.out / e["u"].partition("#")[0]).is_file())

    def test_escape_closes_the_search_at_the_first_press(self):
        # D-2391: in Chromium and Firefox the first press only emptied the box, though the box says "esc close"
        keys = re.search(r'input\.addEventListener\("keydown", event => \{(.*?)\n    \}\);', SCRIPT, re.S).group(1)
        self.assertRegex(keys, r'if \(event\.key === "Escape" && !event\.isComposing\) \{ event\.preventDefault\(\); box\.close\(\); \}')
        self.assertIn('["esc", "close"]', SCRIPT)

    def test_a_page_needs_no_script_and_fetches_nothing_from_outside(self):
        for name in ("index.html", "guide/06-types.html", "reference/index.html"):
            page = self.read(name)
            self.assertEqual(re.findall(r'(?:href|src)="(?:https?:)?//[^"]*"', page), [])
            self.assertIn('<a class="skip" href="#main">', page)
            self.assertIn('<main id="main"', page)
        self.assertNotRegex(STYLE, r"url\(|@import")
        self.assertRegex(STYLE, r"\.find \{ display: none;")                       # a button that only a script can answer
        self.assertIn(".js .find { display: flex; }", STYLE)


def luminance(colour):
    parts = [int(colour[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    parts = [x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4 for x in parts]
    return 0.2126 * parts[0] + 0.7152 * parts[1] + 0.0722 * parts[2]


class Look(unittest.TestCase):
    def test_text_and_code_are_readable_on_every_ground(self):
        # WCAG 2 AA, 4.5:1: code on its bar's colour (in prose), on a lit line and in a block; the page's words on what is behind them
        shell = (ROOT / "docs" / "site" / "shell.css").read_text(encoding="utf-8")
        light, _, dark = (dict(re.findall(r"--([\w-]+): (#[0-9a-f]{6});", a + b)) for a, b in
                          zip(re.findall(r":root[^{,]* \{(.*?)\}", shell, re.S), re.findall(r":root[^{,]* \{(.*?)\}", STYLE, re.S)))
        classes = set(re.findall(r"^\.t-\w+ \{ color: var\(--([\w-]+)\)", STYLE, re.M))
        pairs = [(c, ground) for c in classes for ground in ("code-bg", "code-bar", "mark")]
        pairs += [(c, ground) for c in ("ink", "muted", "accent") for ground in ("ground", "panel", "code-bar", "code-bg")] + [("mark-ink", "mark"), ("reject", "code-bar"), ("accept", "panel")]
        for theme, colours in (("light", light), ("dark", dark)):
            for ink, ground in pairs:
                with self.subTest(theme=theme, ink=ink, ground=ground):
                    a, b = sorted((luminance(colours[ink]), luminance(colours[ground])))
                    self.assertGreaterEqual((b + 0.05) / (a + 0.05), 4.5)

    def test_a_page_fits_a_narrow_screen(self):
        # a column of `1fr` is as wide as its widest line of code, and the whole page scrolled sideways
        narrow = STYLE.split("@media (max-width: 980px)", 1)[1]
        self.assertIn(".layout { grid-template-columns: minmax(0, 1fr); }", narrow)
        # D-2392: so was the search's, in Firefox and WebKit, and its box scrolled sideways under the results
        self.assertIn(".search[open] { display: grid; grid-template: auto minmax(0, 1fr) auto / minmax(0, 1fr); }", STYLE)
        # the list of chapters is out of sight there until it is opened
        self.assertRegex(narrow, r"\.js \.side \{[^}]*visibility: hidden;")
        self.assertIn('matchMedia("(max-width: 980px)")', SCRIPT)

    @unittest.skipUnless((ROOT / "website" / "src" / "site.css").exists(), "the website is not in this checkout")
    def test_the_offline_site_has_the_websites_look(self):
        website = rules((ROOT / "website" / "src" / "site.css").read_text(encoding="utf-8"))
        offline = rules((ROOT / "docs" / "site" / "shell.css").read_text(encoding="utf-8"))
        self.assertGreater(len(offline), 30)
        self.assertEqual(offline - website, set())

    @unittest.skipUnless((ROOT / "website" / "build.py").exists(), "the website is not in this checkout")
    def test_the_website_puts_its_own_head_header_and_footer_around_a_page(self):
        spec = importlib.util.spec_from_file_location("docs_pages_site", ROOT / "website" / "build.py")
        site = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(site)
        shell, assets = site.WebsiteShell(), {"style.css": "style-1.css", "site.js": "site-1.js", "search.js": "search-1.js"}
        head = shell.head("docs/guide/README.md", "The Fortis guide", "..", assets)
        self.assertIn('<link rel="canonical" href="https://fortis.picktech.co.uk/docs/guide/">', head)
        self.assertLess(head.index(site.asset_url("site.css")), head.index("../style-1.css"))
        self.assertIn(html.escape(site.FONTS), head)
        self.assertIn('<link rel="canonical" href="https://fortis.picktech.co.uk/docs/">', shell.head(None, "Documentation", ".", assets))
        self.assertIn(docsite.FIND, shell.header(".."))
        self.assertRegex(shell.header(".."), r'href="[^"]+" aria-current="page">Docs')
        self.assertIn('<script src="../site-1.js"></script>', shell.footer("..", assets))


if __name__ == "__main__":
    unittest.main()
