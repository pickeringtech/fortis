"""The editors' files (editors/): the generated grammars are current and class code as the website does (highlight.py), and the Visual
Studio Code extension's protocol works, where Node is installed. The gate's `lsp` step runs the editors' clients on the real server."""
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

from support import ROOT
import highlight
import lexer

_spec = importlib.util.spec_from_file_location("fortis_editors_tested", ROOT / "editors" / "build.py")
editors = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(editors)

# every kind of token, and every class that the website gives Fortis
SAMPLE = '''// accept
// reject: E-OWN-020
// illustrative
// the orders of a shop: "not a string", ${nor} a hole
import fortis.http.server { get }
import fortis.host { Console }

export const limit: Int<0..100> = 3
export enum Status {
  Open            // a variant has its line to itself
  Done(by: String)
}
export error Missing {
  code: "shop.missing"
  payload { id: Int, why: String }
}
export class Order implements Displayable {
  export id: Int
  names: List[String]<count: 1..>

  @get("/orders/{id}")
  export pure try func find(self, name: owned String, n: Int) (alias Order from self)? {
    let mut left = 0xff_ff
    let found = look(name: move name, at: left) or fail
    let rate = 2.50d + 1_000 * 3.5e-3 - 20ms
    defer { report found }
    if left >= 10 && !found.empty || n << 2 == 8 {
      left += 1
    }
    let text = "a \\"b\\" ${found.view.name(x: "in ${left}")} $c ${if n > 0 { give "}" } else { give "d" }} e"
    let bytes = b"\\x00 ${no}"
    let raw = """one "two" ${no}
// three"""
    return match found.state ?? Status.Open {
      Open | Done(by: _) => Order.of(id: 1, ...rest).first()
    }
  }

  cleanup(editable self) {
    discard self.close()
  }
}

func page(who: String, csrf: Html[Flow]) Html[Flow] => ```html
  <!-- a comment -->
  <p class="a ${who.trim()} b" hidden data-n='1'>Hi ${who} &amp; co, "quoted" // no comment</p>
  <input name=csrf value="${csrf}"/><br>
  ```

test "a page" {
  let small = ````html$$ <b>${plain} $${who}</b>````
  let code = ```regex (?i)^(?<year>\\d{4})-[A-Z]+?(?:a|b)*\\.x\\u{41}${who}$```
  expect find(id: -1) fails Missing
}
'''
# what the characters alone tell, with no parse tree and no declaration
LEXICAL = {"comment", "accept", "reject", "note", "string", "number", None}


def differences(text, classes):
    """[(the website's class, the other's, the text)] of each run in which they differ, blanks left out."""
    out, want = [], highlight.fortis(text)
    for i, ch in enumerate(text):
        if not ch.isspace() and classes[i] != want[i]:
            if out and out[-1][:2] == (want[i], classes[i]) and out[-1][3] == i:
                out[-1] = (*out[-1][:2], out[-1][2] + ch, i + 1)
            else:
                out.append((want[i], classes[i], ch, i + 1))
    return [(w, c, t) for w, c, t, _ in out]


class Generated(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with open(ROOT / editors.GRAMMAR, encoding="utf-8") as f:
            cls.data = json.load(f)
        cls.grammar = editors.Grammar(cls.data)

    def test_the_files_are_current(self):
        self.assertEqual(editors.stale(), [], "run python3 -I editors/build.py --write")

    def test_the_sample_has_every_token_and_class(self):
        kinds = {t.kind for t in lexer.lex(SAMPLE)}
        self.assertLessEqual({"LOWER", "UPPER", "KW", "INT", "FLOAT", "DEC", "DUR", "STR", "RAW", "BYTES", "BLOCK", "PUNCT", "REF_OPEN", "REF_CLOSE"}, kinds)
        fortis = {"keyword", "own", "effect", "aspect", "type", "function", "label", "constant", "number", "string", "comment", "name", "operator", "punctuation", "accept", "reject", "note"}
        self.assertEqual(set(highlight.fortis(SAMPLE)) - {None}, fortis)
        self.assertEqual(set(editors.SCOPES.values()), fortis)

    def test_the_grammar_classes_the_sample_as_the_website_does(self):
        self.assertEqual(differences(SAMPLE, self.grammar.classes(SAMPLE)), [])

    def test_every_keyword_has_the_websites_class(self):
        for word in sorted(lexer.KEYWORDS):
            with self.subTest(word=word):
                want = {"from": "own", "or": "effect"}.get(word) or highlight.by_kind(lexer.Token("KW", word, 1, 1))       # what they are in a type and in an expression
                self.assertEqual(set(self.grammar.classes(word)), {want})
                self.assertEqual(set(self.grammar.classes(f"order.{word}")[6:]), {"name" if word[0].islower() else "keyword"})          # LR 3.4

    def test_the_examples_differ_only_where_the_parse_tree_tells(self):
        total, differ = 0, 0
        for path in sorted((ROOT / "examples").rglob("*.ft")):
            text = path.read_text(encoding="utf-8")
            if highlight.fortis(text) is None:
                continue
            found = differences(text, self.grammar.classes(text))
            self.assertEqual([d for d in found if LEXICAL & set(d[:2])], [], path.name)
            total += sum(not c.isspace() for c in text)
            differ += sum(len(t) for _, _, t in found)
        self.assertGreater(total, 200_000)
        self.assertLess(differ / total, 0.01)

    def test_what_is_being_typed_takes_nothing_after_its_line(self):
        after = "\nlet next = 1 // end\n"
        want = self.grammar.classes(after)
        for typed in ('let a = "open', 'let a = "open ${hole', 'let a = "open ${hole { x', 'let b = b"open', "let c: Int<0..", "let d: List[Int]<count", 'let e = "${"${"'):
            with self.subTest(typed=typed):
                self.assertEqual(self.grammar.classes(typed + after)[len(typed):], want)
        # in a block of HTML, nothing after its fence
        for typed in ("<p", '<p class="a', "<p class='a ${x", "<!-- a", "${x"):
            with self.subTest(typed=typed):
                block = f"let a = ```html\n  {typed}\n  ```"
                self.assertEqual(self.grammar.classes(block + after)[len(block):], want)

    def test_every_rule_reads_in_the_editors_dialect(self):
        # the part of Oniguruma and of Python's re that is the same: no named group, no possessive or conditional, no flag
        patterns = re.findall(r'"(?:match|begin|end)": ("(?:[^"\\]|\\.)*")', json.dumps(self.data))
        self.assertGreater(len(patterns), 80)
        for p in map(json.loads, patterns):
            self.assertIsNone(re.search(r"\(\?(?!:|=|!|<=|<!)|[*+?}]\+|\\[AGKZz]", p), p)

    @unittest.skipUnless(shutil.which("nvim"), "Neovim is not installed")
    def test_vim_classes_the_sample_so_too(self):
        # `<` and `>` of a refinement are operators to Vim, a fence is its tag's colour, and HTML is its own syntax file's
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as folder:
            Path(folder, "sample.ft").write_text(SAMPLE, encoding="utf-8", newline="")
            script = os.path.join(folder, "dump.vim")
            with open(script, "w", encoding="utf-8", newline="") as f:
                f.write("syntax on\nedit sample.ft\nsyntax sync fromstart\nlet s:out = [&filetype]\n"
                        "for s:l in range(1, line('$'))\n  call add(s:out, join(map(range(1, len(getline(s:l))), 'synIDattr(synID(s:l, v:val, 1), \"name\")'), ','))\nendfor\n"
                        "call writefile(s:out, 'groups')\nqall!\n")
            env = dict(os.environ, **{f"XDG_{k}_HOME": folder for k in ("CONFIG", "DATA", "STATE", "CACHE")})
            subprocess.run(["nvim", "--headless", "--clean", "-i", "NONE", "-n", "--cmd", f"set runtimepath+={ROOT.as_posix()}/editors/vim", "-S", script], cwd=folder, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=120, check=True)
            with open(os.path.join(folder, "groups"), encoding="utf-8") as f:
                kind, *rows = f.read().split("\n")
        self.assertEqual(kind, "fortis")
        self.assertTrue(SAMPLE.isascii())                           # a group for each byte is one for each character
        classes = []
        for line, row in zip(SAMPLE.split("\n"), rows):
            named = row.split(",") if row else []
            self.assertEqual(len(named), len(line), line)
            classes += [None if n.startswith("html") or n in ("fortisHtml", "fortisRegex") else {"": "name", "fortisHole": "name", "fortisHoleMarked": "name", "fortisBraces": "name", "fortisEscape": "string"}.get(n)
                        or n.replace("fortisRegex", "fortis")[6:].lower() for n in named] + [None]
        found = [d for d in differences(SAMPLE, classes) if d[1] is not None]
        self.assertLessEqual({(w, c) for w, c, _ in found}, {("punctuation", "operator"), ("punctuation", "keyword")}, found)


class Guide(unittest.TestCase):
    def test_it_shows_the_configuration_that_is_here(self):
        page = (ROOT / "docs" / "guide" / "editors.md").read_text(encoding="utf-8")
        self.assertIn("```toml\n" + (ROOT / "editors" / "helix" / "languages.toml").read_text(encoding="utf-8") + "```\n", page)
        for line in ('vim.opt.runtimepath:append("~/fortis/editors/vim")', 'vim.lsp.enable("fortis")', "set runtimepath+=~/fortis/editors/vim", "python3 -I editors/build.py --vsix"):
            self.assertIn(f"\n{line}\n", page)


class Extension(unittest.TestCase):
    def setUp(self):
        with open(ROOT / "editors" / "vscode" / "package.json", encoding="utf-8") as f:
            self.package = json.load(f)

    def test_it_needs_no_package_and_starts_nothing_untrusted(self):
        self.assertFalse({"dependencies", "devDependencies", "scripts", "activationEvents"} & set(self.package))
        self.assertEqual(self.package["capabilities"]["untrustedWorkspaces"]["supported"], "limited")
        self.assertEqual(self.package["contributes"]["configuration"]["properties"]["fortis.path"]["scope"], "machine")          # a workspace cannot name what runs
        for name in ("extension.js", "client.js"):
            text = (ROOT / "editors" / "vscode" / name).read_text(encoding="utf-8")
            for module in re.findall(r'require\("([^"]+)"\)', text):
                self.assertTrue(module.startswith("node:") or module in ("vscode", "./client.js"), module)

    def test_the_package_is_whole_and_the_same_each_time(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as folder:
            packed = [Path(editors.vsix(os.path.join(folder, n))).read_bytes() for n in ("a.vsix", "b.vsix")]
        self.assertEqual(packed[0], packed[1])
        with zipfile.ZipFile(io.BytesIO(packed[0])) as z:
            names = set(z.namelist())
            package = json.loads(z.read("extension/package.json"))
            manifest = z.read("extension.vsixmanifest").decode("utf-8")
        self.assertEqual(package["version"], editors.version())
        self.assertIn(f'Id="fortis" Version="{editors.version()}" Publisher="{package["publisher"]}"', manifest)
        named = [package["main"], *(c["configuration"] for c in package["contributes"]["languages"]), *(g["path"] for g in package["contributes"]["grammars"]), "./client.js", "./README.md", "./LICENSE"]
        self.assertEqual({"extension/" + n[2:] for n in named} | {"extension/package.json", "extension.vsixmanifest", "[Content_Types].xml"}, names)

    @unittest.skipUnless(shutil.which("node"), "Node is not installed")
    def test_the_protocol(self):
        r = subprocess.run(["node", str(ROOT / "editors" / "vscode" / "test.js")], stdin=subprocess.DEVNULL, capture_output=True, text=True, encoding="utf-8", timeout=300)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main()
