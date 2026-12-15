"""The website's own pages: the way to the docs, the docs' own colours, and every example with its address, its source and its chapter."""
import contextlib
import html
import importlib.util
import io
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from support import ROOT

PAGE = ROOT / "website" / "src" / "index.html"
NOTES = ROOT / "website" / "src" / "notes.json"
STYLE = ROOT / "docs" / "site" / "style.css"
GUIDE = "/docs/"


def luminance(colour):
    parts = [int(colour[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    parts = [x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4 for x in parts]
    return 0.2126 * parts[0] + 0.7152 * parts[1] + 0.0722 * parts[2]


def contrast(a, b):
    a, b = sorted((luminance(a), luminance(b)))
    return (b + 0.05) / (a + 0.05)


def variables(css, selector):
    """The colours that every block of the selector gives, together."""
    out = {}
    for selectors, body in re.findall(r"(?:^|(?<=[{}]))\s*([^{}@]+?)\s*\{([^{}]*)\}", re.sub(r"/\*.*?\*/", "", css, flags=re.S)):
        if selector in [s.strip() for s in selectors.split(",")]:
            out.update(re.findall(r"--([\w-]+):\s*(#[0-9a-f]{6})\b", body))
    return out


@unittest.skipUnless(PAGE.exists(), "the landing page is not in this checkout")
class Landing(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("landing_site", ROOT / "website" / "build.py")
        cls.site = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.site)
        cls.examples = cls.site.load_examples(True)
        cls.page = cls.site.landing_html(cls.examples)
        cls.css = cls.site.site_source("site.css") + cls.site.site_source("pages.css")
        cls.pages = {"/": cls.page, **cls.site.other_pages(cls.examples)}
        cls.articles = {e["id"]: re.search(r'<article class="ex" id="example-[^"]+"(.*?)</article>', cls.pages[f"/examples/{e['id']}/"], re.S).group(1) for e in cls.examples}


class Docs(Landing):
    def links(self, pattern):
        part = re.search(pattern, self.page, re.S).group(0)
        return [(html.unescape(re.sub(r"<small>.*?</small>|<[^>]+>", "", text)), href) for href, text in re.findall(r'<a [^>]*?href="([^"]+)"[^>]*>(.*?)</a>', part, re.S)]

    def test_docs_is_the_headers_first_link_and_status_is_not_one(self):
        links = self.links(r'<nav aria-label="Main">.*?</nav>')
        self.assertEqual(links[0], ("Docs", GUIDE))
        self.assertNotIn("Status", [text for text, _ in links])
        # a narrow screen hides the links that are not `keep`, and never this one
        self.assertIn('<a class="docs-link keep" href="' + GUIDE + '">Docs</a>', self.page)
        self.assertRegex(self.css, r"\.js \.bar nav a:not\(\.keep\)[^{]*\{ display: none; \}")
        self.assertIn("nav a.keep:not(.docs-link) { display: none; }", self.css)

    def test_docs_is_a_button_in_the_hero_and_in_the_menu_and_the_footer(self):
        self.assertIn(f'<a class="button" href="{GUIDE}">Read the docs</a>', re.search(r'<section class="hero.*?</section>', self.page, re.S).group(0))
        self.assertEqual(self.links(r'<nav class="menu-links".*?</nav>')[0], ("Docs", GUIDE))
        self.assertIn(("Docs", GUIDE), self.links(r"<footer .*?</footer>"))

    def test_every_page_has_the_same_header_with_itself_marked(self):
        keys = {"/": None, "/why/": "Why Fortis", "/versions/": "Versions", "/start/": "Get started"}
        for path, page in self.pages.items():
            with self.subTest(path=path):
                header = re.search(r'<nav aria-label="Main">(.*?)</nav>', page).group(1)
                self.assertEqual(re.sub(r' aria-current="page"', "", header), re.sub(r' aria-current="page"', "", re.search(r'<nav aria-label="Main">(.*?)</nav>', self.page).group(1)))
                here = re.findall(r'aria-current="page">([^<]+)<', header)
                self.assertEqual(here, [w for w in [keys.get(path, "Examples")] if w])
                self.assertEqual(len(re.findall(r"<h1\b", page)), 1)
                self.assertIn('<main id="main"', page)


class Colours(Landing):
    """One palette: the page has the docs' colours for code, in both themes, and readable on its own grounds."""
    THEMES = {"light": (":root", ":root"), "dark, by the system": (':root:not([data-theme="light"])',) * 2, "dark, chosen": (':root[data-theme="dark"]',) * 2,
              "the first screen": (".night", ':root[data-theme="dark"]')}

    def test_the_page_has_the_docs_colours_and_rules(self):
        docs = STYLE.read_text(encoding="utf-8")
        for theme, (here, there) in self.THEMES.items():
            with self.subTest(theme=theme):
                wanted = {k: v for k, v in variables(docs, there).items() if k.startswith("t-") or k in ("accept", "reject")}
                self.assertGreaterEqual(len(wanted), 16)
                found = variables(self.css, here)
                self.assertEqual({k: found.get(k) for k in wanted}, wanted)
        rules = re.findall(r"^\.t-\w+ \{[^}]*\}$", docs, re.M)
        self.assertEqual({r[3:].split(" ")[0] for r in rules}, set(self.site.docsite.highlight.CLASSES))
        for rule in rules:
            self.assertIn(rule, self.css)

    def test_the_source_of_the_page_has_no_palette_and_no_lexer_of_its_own(self):
        for path in sorted(PAGE.parent.glob("*.*")):
            source = path.read_text(encoding="utf-8")
            with self.subTest(path=path.name):
                self.assertNotRegex(source, r"--(?:t-[\w-]+|accept|reject):")
                self.assertNotRegex(source, r"(?m)^\.t-\w+ \{")
                if path.suffix == ".js":
                    self.assertNotRegex(source, r"\bt-(?:keyword|type|name|string)\b")

    def test_code_and_text_are_readable_on_every_ground(self):
        classes = dict(re.findall(r"^\.t-(\w+) \{ color: var\(--([\w-]+)\)", self.css, re.M))
        light = variables(self.css, ":root")
        dark = {**light, **variables(self.css, ':root[data-theme="dark"]')}
        self.assertEqual({k: v for k, v in dark.items()}, {**light, **variables(self.css, ':root:not([data-theme="light"])')})
        for theme, colours in (("light", light), ("dark", dark)):
            pairs = [(v, ground) for v in set(classes.values()) for ground in ("code-bg", "mark")]         # a line, and a line a note has lit
            pairs += [(colour, ground) for colour in ("ink", "muted", "accent") for ground in ("ground", "panel", "code-bar")]
            pairs += [("code-no", "code-bg"), ("mark-ink", "mark"), ("mark-ink", "panel"), ("ink", "mark"), ("muted", "mark"), ("muted", "code-bg"),
                      ("refused", "code-bg"), ("t-string", "code-bg"), ("button-ink", "button")]
            pairs += [(v, "panel") for v in classes.values()]                                              # a word of code in a note
            for ink, ground in pairs:
                with self.subTest(theme=theme, ink=ink, ground=ground):
                    self.assertGreaterEqual(contrast(colours[ink], colours[ground]), 4.5)
            night = {**colours, **variables(self.css, ".night")}
            for ink in [night[v] for v in classes.values()] + ["#ffffff", "#d3dfec", "#b9d6f5"]:
                with self.subTest(theme=theme, ink=ink, ground="navy"):
                    self.assertGreaterEqual(contrast(ink, colours["navy"]), 4.5)
            for ground in ("ground", "panel", "code-bg"):                                                 # what is not text: 3:1
                self.assertGreaterEqual(contrast(colours["focus"], colours[ground]), 3)


class Examples(Landing):
    def test_there_are_many_in_groups_and_several_are_long(self):
        self.assertGreaterEqual(len(self.examples), 14)
        self.assertGreaterEqual(sum(len(e["program"].split("\n")) >= 40 for e in self.examples), 6)
        self.assertGreaterEqual(len({e["group"] for e in self.examples}), 4)

    def test_every_example_has_a_page_that_the_gallery_and_every_index_link(self):
        wanted = [f"/examples/{e['id']}/" for e in self.site.by_group(self.examples)]
        self.assertEqual(re.findall(r'<a class="card" href="([^"]+)"', self.pages["/examples/"]), wanted)
        for path in wanted:
            with self.subTest(path=path):
                index = re.search(r'<div class="groups" id="groups">(.*?)</nav>', self.pages[path], re.S).group(1)
                self.assertEqual(re.findall(r'<li><a href="([^"]+)"', index), wanted)
                self.assertEqual(re.findall(r'<a href="([^"]+)" aria-current="page"', index), [path])

    def test_an_address_the_home_page_had_leads_to_the_examples_page(self):
        script = (PAGE.parent / "pages.js").read_text(encoding="utf-8")
        self.assertIn("location.replace(`/examples/${old[1]}/`)", script)
        self.assertLessEqual({"mean", "cleanup", "patterns", "outcomes"}, set(self.articles))      # v1.0.0's
        for name in re.search(r"\{\{featured ([\w -]+)\}\}", PAGE.read_text(encoding="utf-8")).group(1).split():
            self.assertIn(f'<article class="ex" id="example-{name}"', self.page)

    def test_every_link_within_a_page_has_its_target_once(self):
        for path, page in self.pages.items():
            with self.subTest(path=path):
                ids = re.findall(r'\bid="([^"]+)"', page)
                self.assertEqual(len(ids), len(set(ids)))
                self.assertLessEqual(set(re.findall(r'href="#([^"]+)"', page)), set(ids))

    def test_every_page_says_what_it_is(self):
        for what, pattern in (("title", r"<title>(.+?)</title>"), ("description", r'<meta name="description" content="(.+?)">'), ("address", r'<link rel="canonical" href="(.+?)">'),
                              ("picture", r'<meta property="og:image" content="(.+?)">')):
            found = {path: re.search(pattern, page).group(1) for path, page in self.pages.items()}
            self.assertEqual(len(set(found.values())), len(found), f"two pages have one {what}")
            if what == "address":
                self.assertEqual(found, {path: self.site.SITE + path for path in self.pages})

    def test_every_example_shows_its_source_as_the_docs_highlight_it(self):
        highlight = self.site.docsite.highlight
        for e in self.examples:
            with self.subTest(example=e["id"]):
                article = self.articles[e["id"]]
                self.assertEqual(self.site.shown_programs(article), [p["program"] for p in e["parts"]])
                for part in e["parts"]:
                    self.assertEqual(self.site.extract_program(part["source"]), part["program"])
                    shown = next(c for c in re.findall(r'<div class="file">.*?<code[^>]*>(.*?)</code></pre>', article, re.S) if highlight.plain(c) == part["program"])
                    self.assertEqual(re.sub(r'<span class="ln"[^>]*>(.*?)</span>(?=\n<span class="ln"|$)', r"\1", shown, flags=re.S), highlight.block(part["lang"], part["program"]))

    def test_every_example_says_why_and_leads_to_the_heading_that_teaches_it(self):
        anchors = {}
        for e in self.examples:
            with self.subTest(example=e["id"]):
                self.assertTrue(e["why"].endswith("."))
                self.assertIn(f'href="/examples/{e["id"]}.md"', self.articles[e["id"]])
                page, _, anchor = e["chapter"].partition("#")
                self.assertTrue(page.startswith("docs/guide/"))
                self.assertIn(f'href="{self.site.page_url(page)}{"#" + anchor if anchor else ""}"', self.articles[e["id"]])
                if page not in anchors:
                    rendered = self.site.docsite.Page(page, self.site.docsite.Linker(self.site.rendered_pages(), None))
                    rendered.render((ROOT / page).read_text(encoding="utf-8"))
                    anchors[page] = {heading[2] for heading in rendered.headings}
                self.assertIn(anchor, anchors[page] | {""})

    def test_a_longer_program_has_room_to_breathe(self):
        for e in self.examples:
            if len(e["program"].split("\n")) >= 20 and e["id"] != "page":       # its own empty lines do it
                with self.subTest(example=e["id"]):
                    self.assertTrue(e["parts"][0]["breathe"])
                    self.assertEqual(self.articles[e["id"]].count(" data-air>"), sum(len(p["breathe"]) for p in e["parts"]))

    def test_what_is_shown_as_output_is_the_sources_own(self):
        by_id = {e["id"]: e for e in self.examples}
        self.assertEqual(by_id["mean"]["output"], "mean of 4 readings: 25")
        self.assertIn("basket.ft:8:11: error E-OWN-020", by_id["mistake"]["output"])
        self.assertTrue(by_id["mistake"]["program"].split("\n")[7].startswith("  discard items.count()"))       # line 8, as the record says
        self.assertIn('<a href="/docs/guide/errors-ownership.html#E-OWN-020">E-OWN-020</a>', self.articles["mistake"])
        for e in json.loads(NOTES.read_text(encoding="utf-8")):
            self.assertNotIn("output", e)

    def test_the_text_editions_have_every_example(self):
        index, llms = self.site.index_md(self.examples), self.site.llms_txt(self.examples)
        for e in self.examples:
            with self.subTest(example=e["id"]):
                self.assertIn(f"(/examples/{e['id']}.md)", llms)
                for text in (index, self.site.example_md(e)):
                    for part in e["parts"]:
                        self.assertIn(part["program"], text)
                    self.assertIn(e["notes"][0]["title"], text)


class OneEntry(Landing):
    """An example is one entry of notes.json, and a wrong entry is refused."""

    def load(self, change):
        entries = json.loads(NOTES.read_text(encoding="utf-8"))
        with tempfile.TemporaryDirectory() as src:
            shutil.copytree(PAGE.parent, src, dirs_exist_ok=True)
            Path(src, "notes.json").write_text(json.dumps(change(entries)), encoding="utf-8", newline="")
            with mock.patch.object(self.site, "SRC", src):
                loaded = self.site.load_examples(True)
                return loaded, self.site.landing_html(loaded)

    def refused(self, change):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit):
            self.load(change)
        return out.getvalue()

    def test_one_entry_adds_an_example_to_its_group(self):
        def add(entries):
            new = {**next(e for e in entries if e["id"] == "fixed"), "id": "added", "title": "An added one", "group": "Effects and tests"}
            return entries + [new]
        loaded, page = self.load(add)
        self.assertEqual(len(loaded), len(self.examples) + 1)
        self.assertIn(f"See {len(loaded)} examples", page)
        ids = [e["id"] for e in self.site.by_group(loaded)]
        last = [e["id"] for e in self.examples if e["group"] == "Effects and tests"][-1]
        self.assertEqual(ids.index("added"), ids.index(last) + 1)
        self.assertIn('<a href="/examples/added/">An added one</a>', self.site.examples_nav(loaded))

    def test_a_changed_program_an_absent_line_and_an_untested_answer_are_refused(self):
        def changed(key, value, name="mean"):
            return lambda entries: [{**e, key: value} if e["id"] == name else e for e in entries]
        self.assertIn("need reviewing", self.refused(changed("sha256", "0" * 64)))
        self.assertIn("names lines that its file does not have", self.refused(changed("notes", [{"title": "t", "text": "x", "lines": [n]} for n in (1, 2, 900)])))
        self.assertIn("not between two lines of code", self.refused(changed("breathe", [2])))
        self.assertIn("three to seven", self.refused(changed("notes", [{"title": "t", "text": "x", "lines": [1]}])))
        self.assertIn("not a page of the documentation", self.refused(changed("chapter", "docs/delivery/status.md")))
        exchange = {"held_by": "docs/guide/web-service.md#5", "steps": [{"method": "GET", "path": "/orders/9", "status": 200}]}
        self.assertIn("does not test GET /orders/9", self.refused(changed("exchange", exchange, "service")))
        self.assertIn("an example comes from", self.refused(changed("source", "website/src/index.html")))
        unheld = {"breathe": [], "source": "docs/guide/web-service.md#2", "sha256": self.site.hashlib.sha256(self.site.extract_program("docs/guide/web-service.md#2").encode()).hexdigest()}
        self.assertIn("nothing to show beside the program", self.refused(lambda entries: [{**e, **unheld} if e["id"] == "capabilities" else e for e in entries]))

    def test_a_line_shown_beside_a_reason_must_hold_what_it_is_shown_for(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit):
            self.site.filled(PAGE.read_text(encoding="utf-8").replace('{{line mean 22 "catch e"}}', '{{line mean 21 "catch e"}}'), self.examples)
        self.assertIn("line 21 of mean", out.getvalue())


class Words(Landing):
    """What the page says in its owner's words, whole in the HTML whatever moves."""

    def test_the_reason_fortis_exists_is_said_whole(self):
        said = re.search(r'<p class="creed-say">(.*?)</p>', self.page, re.S).group(1)
        self.assertEqual(html.unescape(re.sub(r"<[^>]+>", "", said)).replace("\u2019", "'"),
                         "AI can think for you, but it can't know for you, and it can't take responsibility for you.")
        self.assertLess(self.page.index('id="why"'), self.page.index('class="creed'))
        self.assertLess(self.page.index('class="creed'), self.page.index('id="readers"'))

    def test_the_points_beside_it_are_for_show(self):
        field = (PAGE.parent / "field.js").read_text(encoding="utf-8")
        self.assertIn("canvas.setAttribute('aria-hidden', 'true')", field)
        self.assertIn("if (on && !still.matches)", field)                                                  # nothing is drawn again for a reader who wants it still
        self.assertIn("!document.hidden", field)
        self.assertNotIn("<canvas", self.page)
        self.assertEqual([path for path, page in self.pages.items() if self.site.asset_url("field.js") in page], ["/"])

    def test_every_footer_says_who_makes_fortis(self):
        makers = re.search(r'<section class="band" id="makers".*?</section>', self.page, re.S).group(0)
        self.assertIn("made by PickTech, a small British software consultancy", makers)
        self.assertLessEqual(len(re.sub(r"<[^>]+>", " ", makers).split()), 35)                             # a glance, not a page
        self.assertRegex(makers, r'<img src="/assets/richard-pickering\.webp" alt="[^"]+" width="160" height="160" loading="lazy"')
        self.assertEqual(re.findall(r'href="([^"]+)"', makers), [self.site.MAKER, self.site.REPOSITORY])
        for path, page in self.pages.items():
            with self.subTest(path=path):
                self.assertIn('<a href="/#makers">Who makes Fortis</a>', re.search(r"<footer .*?</footer>", page, re.S).group(0))


class Records(Landing):
    """One record for its two readers, as the guide shows it, with the values that stand in both forms tied together."""

    def test_both_forms_are_the_guides(self):
        pages = self.site.site_pages
        mistake, pay = self.site.read_source("docs/guide/errors.md#1"), self.site.read_source(self.site.PAY)
        self.assertIn("payment.declined", pay["program"])
        plain = self.site.docsite.highlight.plain
        forms = [plain(f) for f in re.findall(r'<pre class="form"[^>]*><code>(.*?)</code></pre>', pages.two_readers(self.site.own_names()), re.S)]
        texts, records = pay["after"]["text"].split("\n"), pay["after"]["json"].split("\n")
        self.assertEqual(forms, [mistake["output"], mistake["after"]["json"], texts[0], records[0], texts[1], records[1]])
        for path in ("/", "/why/", "/examples/mistake/"):
            self.assertRegex(self.pages[path], r'<div class="two(?: coded)?" data-form=')

    def test_each_record_is_beside_the_lines_that_write_it(self):
        pages, plain = self.site.site_pages, self.site.docsite.highlight.plain
        mistake, pay = self.site.read_source("docs/guide/errors.md#1")["program"].split("\n"), self.site.read_source(self.site.PAY)["program"].split("\n")
        cases = re.findall(r'<div class="two-case">(.*?)(?=<div class="two-case">|$)', pages.two_readers(self.site.own_names()), re.S)
        self.assertEqual(len(cases), 3)
        for case, program, first, last in zip(cases, (mistake, pay, pay), ("let items =", "log.info", "error Declined"), ("discard items.count()", "log.info", "}")):
            code, written = re.search(r'<div class="two-code">(.*?)</div>', case, re.S).group(1), case.split('<div class="two-stage">')[1]
            shown = []
            for number, block in re.findall(r'<code style="counter-reset:line (\d+)">(.*?)</code>', code, re.S):
                lines = plain(block).split("\n")
                own = [line.partition("  // reject:")[0].rstrip() for line in program[int(number):int(number) + len(lines)]]
                self.assertEqual([line.strip() for line in lines], [line.strip() for line in own])       # the source's own lines, at their own numbers
                shown += lines
            self.assertTrue(shown[0].startswith(first) and shown[-1].startswith(last), shown)
            ties = [name for names in re.findall(r'data-v="([^"]+)"', code) for name in names.split(" ")]
            self.assertTrue(ties)
            for name in ties:
                self.assertEqual(written.count(f'data-v="{name}"'), 2, name)                              # in the text and in the JSON
        self.assertNotIn("two-code", pages.two_readers(self.site.own_names(), "both", "mistake"))         # the example has its program already

    def test_every_command_in_a_caption_has_a_commands_colours(self):
        for path, page in self.pages.items():
            with self.subTest(path=path):
                self.assertNotRegex(page, r"<code[^>]*>(?:bin/)?fortisc? ")
                self.assertNotIn("<code>--format ", page.replace("<code>--format</code>", ""))
        shown = self.site.site_pages.two_command(self.site.own_names(), "fortis run", "pay.ft")
        self.assertIn('<span class="t-command">fortis</span> <span class="t-subcommand">run</span><span class="two-format"> <span class="t-option">--format</span>', shown)
        self.assertIn('<span class="two-word"><i>text</i><i>json</i></span>', shown)

    def test_a_value_is_tied_to_itself(self):
        text, record = "info: charged (order: 41, pence: 1250)", '{"fields": {"order": "41", "pence": "1250"}, "function": "charge", "level": "info", "message": "charged"}'
        tied = [(text[a:b], record[c:d]) for a, b, c, d in self.site.site_pages.pairs(text, record)]
        self.assertEqual(tied, [(w, w) for w in ("info", "charged", "order", "41", "pence", "1250")])       # `charge` is in the JSON alone


class Versions(Landing):
    """The timeline: every version that has notes, in order, each with the lines it changed."""

    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.entries = json.loads((PAGE.parent / "versions.json").read_text(encoding="utf-8"))

    def test_it_has_every_release_in_order(self):
        versions = [e["version"] for e in self.entries]
        self.assertEqual([f"docs/releases/{v}.md" for v in versions], self.site.EXTRA_RENDER)
        self.assertEqual(re.findall(r'<section class="version" id="([^"]+)"', self.pages["/versions/"]), versions)
        number = {14: "fourteen", 15: "fifteen", 16: "sixteen"}[len(versions)]
        for name in ("index.html", "versions.html"):
            self.assertIn(f"{number} versions", (PAGE.parent / name).read_text(encoding="utf-8").lower())
        for e in self.entries:
            if e["when"].startswith("Released"):
                self.assertIn(e["when"], (ROOT / e["notes"]).read_text(encoding="utf-8"))

    def test_a_change_is_the_difference_between_its_two_programs(self):
        pages, names = self.site.site_pages, self.site.own_names()
        for e in self.entries:
            with self.subTest(version=e["version"]):
                rows = pages.change_rows(names, e)
                self.assertTrue(any(kind == "new" for kind, *_ in rows))
                plain = lambda markup: self.site.docsite.highlight.plain(re.sub(r"</?mark>", "", markup))
                after = [plain(m) for kind, _, m, _ in rows if kind in ("same", "new")]
                self.assertEqual(after, [r[1] for r in pages.side(names, e["version"], e["after"]) if r is not pages.GAP])
                if "before" in e:
                    before = [plain(m) for kind, _, m, _ in rows if kind in ("same", "old")]
                    self.assertEqual(before, [r[1] for r in pages.side(names, e["version"], e["before"]) if r is not pages.GAP])

    def test_a_line_that_only_stands_elsewhere_is_not_new(self):
        # v0.5.0 puts limits on a handler that does not change: its route is the one line that went
        rows = self.site.site_pages.change_rows(self.site.own_names(), next(e for e in self.entries if e["version"] == "v0.5.0"))
        self.assertEqual([n for kind, n, *_ in rows if kind == "same"], [183, 184, 185, 186, 187])
        self.assertEqual([n for kind, n, *_ in rows if kind == "old"], [159])

    def test_the_home_page_says_what_the_versions_page_is(self):
        section = re.search(r'<section class="band" id="status".*?</section>', self.page, re.S).group(0)
        self.assertIn('<a class="button" href="/versions/">See how Fortis grew, version by version</a>', section)
        self.assertIn("you see it before and after", section)
        self.assertIn('<div class="morph" data-was="v0.0.1" data-now="v0.0.2">', section)

    def test_the_panel_never_scrolls_sideways(self):
        # every version's code is in the panel at once, so a hidden one's long line gave all of them its width
        self.assertIn(".pane-stage { position: relative; overflow: hidden; }", self.css)
        self.assertRegex(self.css, r"\.layer \.row > span \{[^}]*white-space: pre-wrap; overflow-wrap: anywhere;")
        self.assertNotRegex(self.css, r"\.layer[^{]*\{[^}]*(?:max-content|white-space: pre;)")

    def test_the_rail_the_versions_name_and_the_panel_start_at_one_height(self):
        for what in (r"\.pinned \.rail", r"\.pinned \.version h2", r"\.pane\.tall"):
            self.assertRegex(self.css, what + r" \{[^}]*position: sticky; top: var\(--edge\);")

    def test_the_panel_measures_its_lines_again_in_the_pages_own_typeface(self):
        # D-2393: a line that folds only in that typeface covered the next one, and the end of v0.4.0's first line was out of sight
        script = (PAGE.parent / "pages.js").read_text(encoding="utf-8")
        self.assertIn("const measured = again => document.fonts?.addEventListener?.('loadingdone', again);", script)
        for pane in ("measured(size);", "measured(resized);"):                      # the home page's change, and the timeline
            self.assertEqual(script.count(pane), 1)

    def test_the_timeline_has_its_columns_before_its_script_comes(self):
        # D-2390: the script made the three columns, after the page had been drawn with one, and everything in sight moved
        page = self.pages["/versions/"]
        start, rail = page.index('<div class="wrap timeline">'), page.index('<nav class="rail"')
        early = re.search(r"<script>(.*?)</script>", page[start:rail], re.S).group(1)
        wide = re.search(r"matchMedia\('(\(min-width: \d+px\))'\)", early).group(1)
        script = (PAGE.parent / "pages.js").read_text(encoding="utf-8")
        self.assertIn(f"wide = matchMedia('{wide}')", script)                       # one question, asked early and by the script
        self.assertIn(f"@media {wide} {{\n  /* the rail, the version's name", self.css)
        self.assertIn("if(e.target.tagName==='SCRIPT')line.classList.remove('pinned')", early)      # no script, no panel: the code is under each version
        for family in ("Instrument Sans", "Zilla Slab"):                                           # and text stands where the real typeface puts it
            self.assertRegex(self.css, rf'@font-face {{ font-family: "Near {family}";[^}}]*ascent-override: [\d.]+%; descent-override: [\d.]+%; line-gap-override: 0%; }}')

    def test_every_program_has_room_to_breathe_between_two_lines_that_are_shown(self):
        pages, names = self.site.site_pages, self.site.own_names()
        for e in self.entries:
            for k in [k for k in ("before", "after") if k in e]:
                with self.subTest(version=e["version"], side=k):
                    rows = pages.side(names, e["version"], e[k])
                    if len(rows) > 8:
                        self.assertTrue(e[k].get("breathe"))
                    self.assertEqual(pages.breathing(names, e["version"], e[k], rows), set(e[k].get("breathe", [])))
                    self.assertEqual(sorted(set(e[k].get("breathe", []))), e[k].get("breathe", []))
        first = self.entries[0]
        rows = pages.side(names, "v0.0.1", first["after"])
        for wrong in (1, 3, 10, 99):                # the first line, one under an empty line, an empty one, and none
            with contextlib.redirect_stdout(io.StringIO()) as out, self.assertRaises(SystemExit):
                pages.breathing(names, "v0.0.1", {**first["after"], "breathe": [wrong]}, rows)
            self.assertIn("not between two lines of code that are shown", out.getvalue())

    def test_every_version_still_checks_today(self):
        # the notes' own programs: one uses `mean`, which stands in the README
        mean = self.site.read_source("README.md")["program"]
        mean = mean[mean.index("export error"):mean.index("func main(")]
        for source in sorted({e[side]["source"] for e in self.entries for side in ("before", "after") if side in e and e[side]["source"].startswith("docs/releases/")}):
            with self.subTest(source=source), tempfile.TemporaryDirectory() as work:
                program = self.site.read_source(source, history=True)["program"]
                Path(work, "p.ft").write_text(program + "\n\n" + (mean if "mean(" in program else ""), encoding="utf-8", newline="")
                ran = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "check", "--format", "json", "p.ft"], cwd=work, capture_output=True, text=True, encoding="utf-8", timeout=300)
                self.assertEqual([json.loads(line)["code"] for line in ran.stdout.splitlines() if json.loads(line).get("severity") == "error"], [])


class Why(Landing):
    def test_each_reason_shows_a_program_refused_in_the_checkers_words(self):
        page = self.pages["/why/"]
        self.assertGreaterEqual(page.count('<figure class="shot broken">'), 6)
        for said in re.findall(r'<p class="verdict"><code>(.*?)</code></p>', page):
            self.assertRegex(re.sub(r"<[^>]+>", "", said), r"^\w+\.ft:\d+:\d+: error E-[A-Z]+-\d+ \[LANG-")


class Still(Landing):
    """Movement is for those who want it, and nothing waits for it."""

    def test_what_moves_asks_first(self):
        pages = re.sub(r"/\*.*?\*/", "", (PAGE.parent / "pages.css").read_text(encoding="utf-8"), flags=re.S)
        before, moving = pages.split("@media (prefers-reduced-motion: no-preference) {", 1)
        self.assertNotRegex(before, r"animation:|@keyframes")
        for body in re.findall(r"@keyframes [\w-]+ \{(.*?\})\s*\}", self.css, re.S):
            self.assertLessEqual(set(re.findall(r"([\w-]+):", body)), {"opacity", "transform"})
        self.assertIn("animation: none !important; transition: none !important;", self.css)
        script = (PAGE.parent / "pages.js").read_text(encoding="utf-8")
        for start in [m.start() for m in re.finditer(r"\.animate\(", script)]:
            self.assertIn("still.matches", script[:start].rsplit("function ", 1)[-1] + script[:start].rsplit("moving", 1)[0][-900:])


del Landing     # the cases' common ground, which has none of its own

if __name__ == "__main__":
    unittest.main()
