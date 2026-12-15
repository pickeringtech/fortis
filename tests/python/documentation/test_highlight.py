"""The documentation site's highlighting (conformance/tools/highlight.py): what each class is given to, in Fortis and in the
other languages the pages show; that it never changes a block's text; and that every colour can be read in both themes."""
import html
import importlib.util
import json
import re
import tempfile
import unittest
from unittest import mock

from support import ROOT
import highlight
import record_colour

# by its path: `site` is also a module of the standard library
_spec = importlib.util.spec_from_file_location("fortis_docsite_tested", ROOT / "conformance" / "tools" / "site.py")
docsite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(docsite)


def runs(text, classes):
    """[(text, class)] of each run of one class, blanks left out."""
    out = []
    for part, c in ((m.group(2), m.group(1)) for m in re.finditer(r'<span class="t-(\w+)">(.*?)</span>', highlight.to_html(text, classes))):
        out.append((html.unescape(part), c))
    return out


def classed(text, *starts):
    return dict(runs(text, highlight.fortis(text, *([starts] if starts else []))))


PROGRAM = '''// accept
import fortis.http.server { get }

const limit: Int = 3
enum Status {
  Open
  Done(by: String)
}
class Order implements Displayable {
  export id: Int
  @get("/orders")
  export pure try func find(self, name: owned String) (alias Order from self)? {
    let mut left = limit
    let found = look(name: move name, at: left) or fail
    defer { report found }
    return match found.state {
      Open => Order.of(id: 1).first()
      Done(by: who) => null
    }
  }
}
'''


class Fortis(unittest.TestCase):
    def test_the_grammar_says_what_a_name_is(self):
        got = runs(PROGRAM, highlight.fortis(PROGRAM))
        for text, c in (("// accept", "accept"), ("import", "keyword"), ("limit", "constant"), ("Status", "type"), ("Open", "constant"), ("by", "label"), ("id", "label"),
                        ("@get", "aspect"), ("pure try", None), ("pure", "effect"), ("try", "effect"), ("find", "function"), ("name", "label"), ("owned", "own"), ("alias", "own"),
                        ("from", "own"), ("mut", "own"), ("look", "function"), ("move", "own"), ("or", "effect"), ("fail", "effect"), ("report", "effect"), ("of", "function"),
                        ("first", "function"), ("Order", "type"), ("null", "constant"), ("state", "name"), ("=>", "operator"), ("1", "number"), ('"/orders"', "string")):
            with self.subTest(text=text):
                self.assertEqual((text, c) in got, c is not None)
        # one name, three things: the parameter before its colon, the argument's label, and the value
        self.assertEqual([c for t, c in got if t == "name"], ["label", "label", "name"])
        # `limit` where it is declared and where it is used; `server` is a module's name, not the head prefix
        self.assertEqual([c for t, c in got if t == "limit"], ["constant", "constant"])
        self.assertNotIn(("Open", "type"), got)

    def test_a_call_after_a_marker_is_a_call(self):
        # `move counter.finish()`: the place is read whole, and its last name is called; a marked place alone is none
        for text, want in (("move counter.finish()", "function"), ("editable left.next.bump(1)", "function"), ("move run()", "function"), ("move counter.total", "name")):
            with self.subTest(text=text):
                program = f"func f() {{\n  let x = {text}\n}}\n"
                name = re.search(r"(\w+)(?:\(.*)?$", text).group(1)
                self.assertIn((name, want), runs(program, highlight.fortis(program)))

    def test_an_optionals_test_is_read_as_written(self):
        # `if let present(x) = e` and `while let` (X-1414): the words are keywords, the binding a name, the call a call,
        # and a variant in the test's pattern a constant, as in a match arm
        program = ("func f(o: Int?, q: editable List[Int], form: Form) {\n  if let present(x) = o {\n    use(x)\n  }\n"
                   "  while let present(n) = q.pop() {\n  }\n  if let Valid(e) = form {\n  }\n}\n")
        got = runs(program, highlight.fortis(program))
        for text, c in (("let", "keyword"), ("present", "keyword"), ("pop", "function"), ("Valid", "constant"), ("while", "keyword")):
            with self.subTest(text=text):
                self.assertIn((text, c), got)

    def test_a_map_literals_keys_are_values(self):
        # `[k: v]` (X-1415): a key is an expression, so a lower-case key is a name, never a record's label, its `:` is
        # punctuation, and `[:]` is one bracket pair
        program = 'func f(name: String) Int {\n  let m: Map[String, Int] = [name: 1, "b": 2]\n  let e: Map[Int, Int] = [:]\n  return 0\n}\n'
        got = runs(program, highlight.fortis(program))
        self.assertEqual([c for t, c in got if t == "name"], ["label", "name"])
        for text, c in (('"b"', "string"), ("[:]", "punctuation")):
            with self.subTest(text=text):
                self.assertIn((text, c), got)
        self.assertEqual({c for t, c in got if t == ":"}, {"punctuation"})

    def test_a_keyword_that_is_a_members_name_is_a_name(self):
        # LR 3.4
        self.assertEqual(classed("let s = String.from(v)\n")["from"], "function")
        self.assertEqual(classed("let s = order.view\n")["view"], "name")

    def test_holes_hold_fortis_and_the_string_goes_on_after_them(self):
        got = runs('let s = "a ${show(x: n)} b"\n', highlight.fortis('let s = "a ${show(x: n)} b"\n'))
        self.assertEqual(got[3:], [('"a ', "string"), ("${", "punctuation"), ("show", "function"), ("(", "punctuation"), ("x", "label"), (":", "punctuation"),
                                   ("n", "name"), (")}", "punctuation"), (' b"', "string")])

    def test_an_embedded_block_is_its_own_language(self):
        text = "func page(who: String) Html[Flow] => ```html\n<p class=\"a\">Hi ${who.trim()} &amp; co</p>\n```\n"
        got = runs(text, highlight.fortis(text))
        for pair in (("html", "keyword"), ("p", "keyword"), ("class", "label"), ('"a"', "string"), ("who", "name"), ("trim", "function"), ("&amp;", "constant")):
            self.assertIn(pair, got)
        self.assertNotIn("Hi", [t for t, _ in got])            # the page's own words have no class

    def test_what_the_grammar_refuses_is_classed_by_its_neighbours(self):
        for text, want in (("// reject: E-SYN-001\nfunc main() {\n  let a = read(x: 1); let b = 2\n}\n", {"// reject: E-SYN-001": "reject", "main": "function", "read": "function", "x": "label", "a": "name"}),
                           ("// illustrative\n[@aspect(args) …]\n[export] [pure] func name(params) { body }\n", {"// illustrative": "note", "name": "function", "pure": "effect", "@aspect": "aspect"}),
                           ("func main() {\n  let match = 1 or fail\n}\n", {"or fail": None, "or": "effect", "main": "function"})):
            got = classed(text)
            for t, c in want.items():
                with self.subTest(text=t):
                    self.assertEqual(got.get(t), c)

    def test_a_text_that_does_not_lex_is_left_alone(self):
        self.assertIsNone(highlight.fortis('let s = "never closed\n'))
        self.assertIsNone(highlight.block("fortis", 'let s = "never closed\n'))

    def test_the_classes_are_held_to_the_production_lexers(self):
        text = "let a = b(1)\n"
        spans = {1: [(1, 3, "keyword"), (5, 1, "name"), (7, 1, "punctuation"), (9, 1, "name"), (10, 1, "punctuation"), (11, 1, "number"), (12, 1, "punctuation")]}
        classes = highlight.fortis(text)
        self.assertTrue(docsite.refines(text, classes, spans))
        self.assertFalse(docsite.refines(text, classes, {1: [(1, 3, "type")]}))
        self.assertFalse(docsite.refines(text, ["string"] * len(text), spans))


class Others(unittest.TestCase):
    def check(self, lang, text, want):
        markup = highlight.block(lang, text)
        self.assertEqual(highlight.plain(markup), text)
        got = [(html.unescape(t), c) for c, t in re.findall(r'<span class="t-(\w+)">(.*?)</span>', markup)]
        for pair in want:
            with self.subTest(lang=lang, pair=pair):
                self.assertIn(pair, got)
        return got

    def test_yaml(self):
        got = self.check("yaml", 'name: shop.app   # the "package"\nedition: 1\nexports: [prices, "a b"]\non: true\nnote: |\n  any: text # kept\nurl: http://x/y#z\n- k: v\n',
                         [("name", "label"), ("shop.app", "string"), ('# the "package"', "comment"), ("1", "number"), ("prices", "string"), ('"a b"', "string"),
                          ("true", "constant"), ("any: text # kept", "string"), ("http://x/y#z", "string"), ("k", "label")])
        self.assertNotIn(("any", "label"), got)

    def test_shell(self):
        self.check("sh", 'cd a && cargo build --release  # all\nexport KEY="$HOME/x" B=1\nfortis run --port=80 \'a b\' | tee log\n',
                   [("cd", "command"), ("&&", "operator"), ("cargo", "command"), ("build", "subcommand"), ("--release", "option"), ("# all", "comment"), ("export", "keyword"),
                    ("KEY", "label"), ("$HOME", "constant"), ("B", "label"), ("fortis", "command"), ("run", "subcommand"), ("--port", "option"), ("'a b'", "string"),
                    ("|", "operator"), ("tee", "command")])
        got = self.check("sh", "git worktree add ../base BASE\ncompiler/target/release/fortisc vm --stdout a.ft\ndocker run --rm -p 80:80 ghcr.io/x/y:1.0\nfortis check FILE.ft|DIR [--format json]\n",
                         [("git", "command"), ("worktree", "subcommand"), ("add", "subcommand"), ("../base", "path"), ("BASE", "label"), ("compiler/target/release/fortisc", "command"),
                          ("vm", "subcommand"), ("--stdout", "option"), ("a.ft", "path"), ("ghcr.io/x/y:1.0", "path"), ("FILE.ft", "label"), ("|", "punctuation"), ("DIR", "label"),
                          ("--format", "option")])
        self.assertNotIn("json", [t for t, _ in got])           # an option's value is a plain word

    def test_a_transcript_tells_its_prompt_its_commands_and_its_output_apart(self):
        got = self.check("console", "$ fortis check shop \\\n  --format text\na.ft:1:1: error E-OWN-001 [LANG-07-05] (Ownership, violated): `x` is used\n    place: \"x\"\nfortis run: 2 files\n",
                         [("$", "prompt"), ("fortis", "command"), ("check", "subcommand"), ("--format", "option"), ("a.ft:1:1", "place"), ("error", "reject"), ("E-OWN-001", "code"),
                          ("`x`", "quoted"), ("place", "field"), (' "x"', "string"), ("fortis run: 2 files", "output")])
        self.assertEqual(len([c for _, c in got if c == "command"]), 1)
        self.check("console", "$ fortis review a b\n@@ -1 +1 @@\n-old\n+new", [("@@ -1 +1 @@", "output"), ("-old", "reject"), ("+new", "accept")])

    def test_a_record_has_the_parts_it_has_on_a_terminal(self):
        # the table that holds `fortis` and `fortisc` to one rule holds the site to it too
        cases = json.loads((ROOT / "tests" / "cases" / "records" / "colour.json").read_text(encoding="utf-8"))
        self.assertEqual(set(highlight.RECORD), set(record_colour.ANSI))
        self.assertLessEqual(set(highlight.RECORD.values()), set(highlight.CLASSES))
        self.assertEqual(len(set(highlight.RECORD.values())), len(highlight.RECORD))
        records = 0
        for case in cases:
            text, spans = case["input"]["text"], case["expect"]["spans"]
            want = [highlight.RECORD.get(part) for part, piece in spans for _ in piece]
            if {part for part, _ in spans} & {"error", "warning", "info", "pass"}:
                records += 1
                with self.subTest(case["name"]):
                    self.assertEqual([c for c, ch in zip(highlight.record(text), text) if ch != "\n"], [c for c, ch in zip(want, text) if ch != "\n"])
        self.assertGreater(records, 12)

    def test_output_that_is_no_record_is_plain(self):
        for text in ("mean of 4 readings: 25", "    total: 3\n    tax: 1", "orders\n  note: none", "a: 1"):
            with self.subTest(text=text):
                self.assertIsNone(highlight.block("output", text))

    def test_json_and_records(self):
        self.check("json", '{"a": [1, -2.5e3, true, null], "b": "c: \\"d\\""}', [('"a"', "label"), ("1", "number"), ("-2.5e3", "number"), ("true", "constant"), ('"c: \\"d\\""', "string")])
        self.check("records", '{"kind": "x"}\n{"kind": "y"}', [('"kind"', "label"), ('"y"', "string")])
        self.assertIsNone(highlight.block("records", "kind=x; code=y"))

    def test_toml_sql_and_html(self):
        self.check("toml", '[a.b]\nx = "y" # z\nn = 1\non = true\n', [("[a.b]", "type"), ("x", "label"), ('"y"', "string"), ("# z", "comment"), ("1", "number"), ("true", "constant")])
        self.check("sql", "select name from t where id = ? and s = 'it''s' -- why\n", [("select", "keyword"), ("name", "name"), ("?", "constant"), ("'it''s'", "string"), ("-- why", "comment")])
        self.check("html", '<!-- c --><a href="/x" disabled>T &lt;</a>', [("<!-- c -->", "comment"), ("a", "keyword"), ("href", "label"), ('"/x"', "string"), ("disabled", "label"), ("&lt;", "constant")])

    def test_dockerfile(self):
        self.check("dockerfile", "# why\nARG BASE=alpine:3\nFROM ${BASE} AS build\nRUN fortis test /app && \\\n  fortis build /app --out /s\nFROM b:1\nCOPY --from=build /s /s\nCMD [\"/s\"]\n",
                   [("# why", "comment"), ("ARG", "keyword"), ("BASE", "label"), ("FROM", "keyword"), ("${BASE}", "constant"), ("AS", "keyword"), ("RUN", "keyword"), ("fortis", "command"),
                    ("&&", "operator"), ("--out", "option"), ("COPY", "keyword"), ("--from", "option"), ("CMD", "keyword"), ('"/s"', "string")])

    def test_a_language_not_known_is_shown_as_it_is(self):
        for lang in ("text", "output", "lua", "markdown", ""):
            self.assertIsNone(highlight.block(lang, "a: 1"))


class Prose(unittest.TestCase):
    def test_only_what_can_be_nothing_else_is_coloured(self):
        for text in ("editable", "or fail", "let mut", "pure func count(self) Int", "move order", "editable self", "copy t[0]", "fn once", "let x = f(1)"):
            with self.subTest(text=text):
                got = highlight.inline(text)
                self.assertIsNotNone(got)
                self.assertEqual(highlight.plain(got), text)
        for text in ("test", "view", "from", "null", "main", "String", "Outcome[T]", "conformance/tools/site.py", "E-OWN-001", "a.b", "fortis", "fortis.host", "fortisc 1.0.0", "fortis-runtime", "cargo", "git", "docker/example", "bin/fortis", "fortis lock: locked", "import time; x", "try it and see",
                     "let …", "", "record", "copy-on-write", "--release"):
            with self.subTest(text=text):
                self.assertIsNone(highlight.inline(text))

    def test_a_command_is_coloured_as_the_shells(self):
        for text in ("fortis check", "fortis check FILE", "bin/fortis run mean.ft", "fortis --version", "fortisc vm F", "fortis run FILE.ft [ARGS…]", "docker stop -t 35", "cargo test",
                     "git show BASE:path > old.ft", "FORTIS_DEV_ROOT=data fortis run app", "cd compiler && cargo build --release", "python3 -I conformance/tools/site.py"):
            with self.subTest(text=text):
                got = highlight.inline(text)
                self.assertIn('<span class="t-command">', got or "")
                self.assertEqual(highlight.plain(got), text)

    def test_a_heading_keeps_its_anchor(self):
        page = docsite.Page("README.md", docsite.Linker(["README.md"], None))
        self.assertIn('id="using-editable-and-let-mut"', page.render("## Using `editable` and `let mut`\n"))


class Pages(unittest.TestCase):
    def blocks(self):
        # with the release notes, which the website publishes beside the documentation
        pages = docsite.pages() + sorted(p.relative_to(ROOT).as_posix() for p in (ROOT / "docs" / "releases").glob("v*.md"))
        linker = docsite.Linker(pages, None)
        for p in pages:
            page = docsite.Page(p, linker)
            with open(ROOT / p, encoding="utf-8") as f:
                page.render(f.read())
            for index, lang, code in page.code_blocks:
                yield p, index, lang, code

    def test_every_block_of_every_page_keeps_its_text(self):
        seen = {}
        for p, index, lang, code in self.blocks():
            markup = highlight.block(lang, code)
            if markup is None and lang == "fortis" and docsite.lexical_example(code):
                markup = highlight.to_html(code, docsite.lexical_example(code))    # its error is that it does not lex
            if markup is None:
                self.assertIn(lang, ("output", "text", "lua", "markdown", "records", ""), (p, index))
                continue
            seen[lang] = seen.get(lang, 0) + 1
            if highlight.plain(markup) != code or set(re.findall(r'class="t-(\w+)"', markup)) - set(highlight.CLASSES):
                self.fail(f"{p}, block {index} ({lang})")
        self.assertGreater(seen["fortis"], 700)
        self.assertGreater(seen["yaml"], 20)

    def test_no_block_that_starts_with_a_command_is_shown_plain(self):
        for command in ("fortis check x", "$ fortisc vm f", "docker run x", "git clone y", "cargo build", "./compiler/target/release/fortisc vm --stdout f", "curl -s x"):
            self.assertRegex(command, highlight.COMMAND)
        commands = 0
        for p, index, lang, code in self.blocks():
            first = next((line for line in code.split("\n") if line.strip() and not line.startswith("#")), "")
            if highlight.COMMAND.match(first):
                commands += 1
                with self.subTest(page=p, block=index, line=first):
                    self.assertIn(lang, ("sh", "console"))
                    self.assertIn('class="t-command"', highlight.block(lang, code))
            elif lang not in ("sh", "console", "markdown"):
                self.assertNotRegex(code, r"(?m)^\$ \w", (p, index))            # a transcript that another line opens
        self.assertGreater(commands, 35)

    def test_a_highlighting_that_changes_the_text_stops_the_build(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as out, mock.patch.object(highlight, "block", lambda lang, code: "<span>other</span>"), \
                mock.patch.object(docsite, "highlight_all", lambda blocks, work: {}):
            with self.assertRaisesRegex(AssertionError, "its highlighting changes its text"):
                docsite.render_site(out + "/site")


def luminance(colour):
    parts = [int(colour[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    parts = [x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4 for x in parts]
    return 0.2126 * parts[0] + 0.7152 * parts[1] + 0.0722 * parts[2]


class Colours(unittest.TestCase):
    """WCAG 2 AA: 4.5:1 for text, on the background code has in blocks and in prose."""
    def test_every_class_is_readable_in_both_themes(self):
        css = (ROOT / "docs" / "site" / "style.css").read_text(encoding="utf-8")
        themes = [dict(re.findall(r"--([\w-]+): (#[0-9a-f]{6});", body)) for body in re.findall(r":root[^{,]* \{(.*?)\}", css, re.S)]
        self.assertEqual(len(themes), 3)
        chosen = themes.pop()
        self.assertEqual(chosen, themes[1])           # dark by the system's theme, and dark by the reader's choice
        rules = dict(re.findall(r"^\.t-(\w+) \{ color: var\(--([\w-]+)\)", css, re.M))
        self.assertEqual(set(rules), set(highlight.CLASSES))
        for theme, colours in zip(("light", "dark"), themes):
            ground = luminance(colours["code-bg"])
            for name, variable in rules.items():
                with self.subTest(theme=theme, name=name):
                    ink = luminance(colours[variable])
                    self.assertGreaterEqual((max(ink, ground) + 0.05) / (min(ink, ground) + 0.05), 4.5)


if __name__ == "__main__":
    unittest.main()
