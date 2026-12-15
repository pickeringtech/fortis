"""The documentation site's syntax highlighting (conformance/tools/site.py), at build time, with no third-party package
and no script in the page.

**Fortis** is classed by the language's own reference lexer and grammar (lexer.py, the generated parser): what a name
is comes from the parse tree, never from its spelling. A block the grammar refuses (an example of a syntax error, or an
outline with `…` in it) is still lexed, and its names are classed by the tokens beside them (`func` before, `(` or `:`
after). The classes are few, each one a thing a reader looks for (X-345):

  keyword      the structure: func, let, if, match, import
  own          ownership at the point it happens: copy, move, alias, editable, owned, mut, and a loan's `from`
  effect       what a function may do and how failure flows: pure, noalloc, async, await, try, fail, or fail, catch, report
  aspect       @get, @observe
  type         a type, interface or error
  function     a function or method, where it is declared and where it is called
  label        a name before its colon: a field, a parameter, an argument's label, a key
  constant     true, false, null, an enum's variant, a const
  number, string, comment, name, operator, punctuation
  accept, reject, note    an example's verdict comment: `// accept`, `// reject: E-OWN-020`, `// illustrative`
  command, subcommand, option, path    a shell's: `fortis`, `check`, `--format`, `src/main.ft`
  prompt, output    in a transcript (a `console` block): its `$`, and what was printed
  warning, info, pass, code, place, quiet, field, quoted    the parts of a record's text, with reject and string (RECORD)

A string's `${...}` holes and a fenced block's are classed as the Fortis they hold, and a fenced `html` or `sql` block as
that language. **YAML, shell, transcripts, JSON, TOML, SQL and HTML** have small scanners of their own with the same classes.

Every function here paints a class on each character of a text, so the text itself is never rebuilt: `to_html` escapes
the source and puts tags around it, and stripping them gives the source back (`plain`).
"""
from __future__ import annotations

import html
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
for _p in (ROOT, HERE):
    if _p not in sys.path:
        sys.path.insert(0, _p)
import lexer  # noqa: E402
import parser  # noqa: E402
import record_colour  # noqa: E402

CLASSES = ("keyword", "own", "effect", "aspect", "type", "function", "label", "constant", "number", "string", "comment", "name",
           "operator", "punctuation", "accept", "reject", "note", "command", "subcommand", "option", "path", "prompt", "output",
           "warning", "info", "pass", "code", "place", "quiet", "field", "quoted")

OWN = {"copy", "move", "alias", "editable", "owned", "mut"}
EFFECT = {"pure", "noalloc", "async", "await", "try", "recovers", "trusted", "fail", "recover", "catch", "report", "discard"}
VALUES = {"true", "false", "null"}
DELIMITERS = {"(", ")", "[", "]", "{", "}", ",", ".", ":"}
NUMBERS = {"INT", "FLOAT", "DEC", "DUR"}
TEXTS = {"STR", "RAW", "BYTES", "TEMPLATE", "BLOCK"}

# `fortisc view --json`'s class of a token, and the classes here that refine it (site.py holds each block to this)
REFINES = {
    "keyword": {"keyword", "own", "effect", "constant", "name", "function", "label"},   # a keyword may be a member's name (LR 3.4)
    "type": {"type", "constant", "label"},
    "name": {"name", "function", "label", "constant", "aspect", "keyword", "effect", "own"},   # contextual words: fails, key, static
    "number": {"number"},
    "punctuation": {"punctuation", "operator", "aspect"},
    "comment": {"comment", "accept", "reject", "note"},
    "string": set(CLASSES) | {None},        # its holes, and an embedded language, whose own text has no class
}


# ---------------------------------------------------------------------------------------------------------------
# painting
# ---------------------------------------------------------------------------------------------------------------

def to_html(text, classes):
    """The text as HTML, a span around each run of one class on one line; unclassed characters stay bare."""
    out, i, n = [], 0, len(text)
    while i < n:
        j, c = i + 1, classes[i]
        while j < n and classes[j] == c and text[j] != "\n" and text[i] != "\n":
            j += 1
        piece = html.escape(text[i:j], quote=False)
        out.append(f'<span class="t-{c}">{piece}</span>' if c and text[i] != "\n" and piece.strip() else piece)
        i = j
    return "".join(out)


def plain(markup):
    """The source a highlighted block shows and copies: its markup without the tags."""
    return html.unescape(re.sub(r"</?span[^>]*>", "", markup))


def paint(classes, start, end, c):
    for i in range(start, end):
        classes[i] = c


# ---------------------------------------------------------------------------------------------------------------
# Fortis
# ---------------------------------------------------------------------------------------------------------------

def by_kind(t):
    """A token's class from the lexer alone."""
    if t.kind == "KW":
        return "own" if t.text in OWN else "effect" if t.text in EFFECT else "constant" if t.text in VALUES else "keyword"
    if t.kind == "UPPER":
        return "type"
    if t.kind == "LOWER":
        return "name"
    if t.kind in NUMBERS:
        return "number"
    if t.kind in TEXTS:
        return "string"
    if t.kind in ("REF_OPEN", "REF_CLOSE") or t.text in DELIMITERS:
        return "punctuation"
    return "operator"


def is_token(n):
    return isinstance(n, lexer.Token)


def first_of(n):
    """A node's first token."""
    while n is not None and not is_token(n):
        n = next((c for c in n[1] if is_token(c) or first_of(c) is not None), None)
    return n


def only(n):
    """The one token a node holds, or None."""
    while not is_token(n):
        if n is None or len(n[1]) != 1:
            return None
        n = n[1][0]
    return n


# rules in which a name directly before ":" is a label
LABELLED = {"fieldDecl", "fieldList", "param", "lambdaParam", "injectDecl", "modelKey", "modelTable", "headEntry", "observationItem", "errorDecl", "arg",
            "constArg", "patternField", "recordLit", "constTerm", "pattern", "destructurePattern", "refineBody", "label", "aspectPart", "interfaceMember"}
# the grammar's contextual words, which the lexer gives as names: {rule: {word: class}}
CONTEXTUAL = {"cleanupDecl": {"cleanup": "keyword"}, "convertDecl": {"convert": "keyword", "to": "keyword"}, "upperIdentList": {"convert": "keyword"},
              "examplesBlock": {"examples": "keyword"}, "headBlock": {"server": "keyword", "client": "keyword", "hybrid": "keyword"},
              "injectDecl": {"lazy": "keyword"}, "modelKey": {"key": "keyword"}, "errorDecl": {"payload": "label"}, "failureClause": {"fails": "effect"},
              "expectStmt": {"fails": "effect", "matches": "keyword", "snapshot": "keyword"}, "origin": {"static": "own"}, "contractItem": {"capability": "keyword"},
              "extendDecl": {"extend": "keyword"},
              "modifiers": {"coercion": "effect"}, "coercedBy": {"coerced": "keyword", "by": "keyword"}}    # parameter coercions (LR 8.5, X-1413)


class Roles:
    """What each token of a parse tree is, by its position: the class the grammar gives it."""

    def __init__(self):
        self.of = {}
        self.variants, self.types, self.consts = set(), set(), set()
        self.bare_types, self.bare_names, self.arm_names = [], [], []

    def put(self, t, c):
        if t is not None:
            self.of[(t.line, t.col)] = c

    def finish(self):
        """What the block itself declares: its enums' variants and its consts, wherever it writes them."""
        variants = self.variants - self.types
        for t in self.bare_types:
            if t.text in variants:
                self.put(t, "constant")
        for t in self.arm_names:
            if t.text not in self.types:
                self.put(t, "constant")
        for t in self.bare_names:
            if t.text in self.consts and (t.line, t.col) not in self.of:
                self.put(t, "constant")
        return self.of

    def walk(self, node, within=""):
        rule, kids = node
        getattr(self, "on_" + rule, lambda *_: None)(kids, within)
        words = CONTEXTUAL.get(rule)
        for i, c in enumerate(kids):
            if not is_token(c):
                if rule != "headBody":
                    self.walk(c, rule)
                continue
            after = kids[i + 1] if i + 1 < len(kids) and is_token(kids[i + 1]) else None
            if rule in LABELLED and c.kind == "LOWER" and after is not None and after.text == ":":
                self.put(c, "label")
            elif words and c.kind == "LOWER" and c.text in words and (c.line, c.col) not in self.of:
                self.put(c, words[c.text])
        if rule == "headBody":                  # a kit's own body: no grammar of ours
            self.of.update(by_neighbours(all_tokens(node)))

    def on_ident(self, kids, within):
        # a record literal's key, or a name an import lists; a variant map's keys are variants (6.7)
        if within in ("recordLit", "constTerm"):
            if kids[0].kind == "LOWER":
                self.put(kids[0], "label")
            else:
                self.bare_types.append(kids[0])

    def on_memberName(self, kids, within):
        # a keyword here is a name (LR 3.4)
        if kids and is_token(kids[0]) and (kids[0].line, kids[0].col) not in self.of:
            self.put(kids[0], "name")

    def declared(self, kids, word, c):
        for i, t in enumerate(kids[:-1]):
            if is_token(t) and t.text == word:
                name = first_of(kids[i + 1])
                self.put(name, c)
                return name
        return None

    def on_funcHead(self, kids, within):
        self.declared(kids, "func", "function")

    on_methodHead = on_funcHead

    def on_aspectUse(self, kids, within):
        for t in kids[:2]:
            self.put(t, "aspect")

    def on_aspectDecl(self, kids, within):
        self.declared(kids, "aspect", "aspect")
        self.declared(kids, "=", "aspect")

    def on_constDecl(self, kids, within):
        name = self.declared(kids, "const", "constant")
        if name is not None and within == "declaration":
            self.consts.add(name.text)

    def on_interfaceMember(self, kids, within):
        self.declared(kids, "const", "constant")

    on_implementMember = on_interfaceMember

    def type_named(self, word):
        def on(kids, within):
            for i, t in enumerate(kids[:-1]):
                if is_token(t) and t.text == word and is_token(kids[i + 1]):
                    self.types.add(kids[i + 1].text)
                    return
        return on

    def __getattr__(self, name):
        word = {"on_classDecl": "class", "on_enumDecl": "enum", "on_errorDecl": "error", "on_interfaceDecl": "interface", "on_mixinDecl": "mixin",
                "on_contractDecl": "contract", "on_observationDecl": "observation", "on_typeDecl": "type"}.get(name)
        if word is None:
            raise AttributeError(name)
        return self.type_named(word)

    def on_variant(self, kids, within):
        self.put(kids[0], "constant")
        self.variants.add(kids[0].text)

    def on_effectName(self, kids, within):
        self.put(kids[0], "effect")

    def on_outcomeExpr(self, kids, within):
        for t in kids:
            if is_token(t) and t.text == "or":
                self.put(t, "effect")

    def on_loanType(self, kids, within):
        for t in kids:
            if is_token(t) and t.text == "from":
                self.put(t, "own")

    on_fnType = on_loanType

    def on_methodCall(self, kids, within):
        self.put(first_of(next((k for k in kids if not is_token(k) and k[0] == "memberName"), None)), "function")

    def on_postfixExpr(self, kids, within):
        if len(kids) > 1 and not is_token(kids[1]) and is_token(kids[1][1][0]) and kids[1][1][0].text == "(":
            t = only(kids[0])
            if t is not None and t.kind == "LOWER":
                self.put(t, "function")

    def on_markerExpr(self, kids, within):
        # the place is read whole before the call: in `move counter.finish()` its last name is what is called
        if len(kids) > 2 and is_token(kids[2]) and kids[2].text == "(":
            t = all_tokens(kids[1])[-1]
            if t.text not in ("self", "]"):
                self.put(t, "function")

    def on_primaryExpr(self, kids, within):
        head = kids[0]
        if is_token(head):
            if head.kind == "LOWER" and len(kids) == 1:
                self.bare_names.append(head)
            return
        if head[0] != "typeRef":
            return
        if len(kids) == 1 or (is_token(kids[1]) and kids[1].text == "("):
            t = only(head)
            if t is not None:
                self.bare_types.append(t)
        elif len(kids) > 2 and is_token(kids[1]) and kids[1].text == ".":
            member = first_of(kids[2])
            if member.kind == "UPPER":
                self.put(member, "constant")                # Enum.Variant
            else:
                called = len(kids) > 3 and is_token(kids[3]) and kids[3].text == "("
                self.put(member, "function" if called else "name")

    on_constTerm = on_primaryExpr

    def on_pattern(self, kids, within):
        head = kids[0]
        if is_token(head) and head.kind == "UPPER" and within in ("matchArm", "pattern", "patternField", "ifStmt", "ifExpr", "whileStmt"):
            self.arm_names.append(head)

    def on_observationItem(self, kids, within):
        for i, t in enumerate(kids):
            if is_token(t) and t.kind == "LOWER" and i >= 2 and is_token(kids[i - 2]) and kids[i - 2].text == "required":
                self.put(t, "constant")


def all_tokens(node):
    if is_token(node):
        return [node]
    return [t for c in node[1] for t in all_tokens(c)]


def by_neighbours(toks):
    """The classes the tokens beside a name give it, where there is no parse tree: {position: class}."""
    out = {}
    toks = [t for t in toks if t.kind not in ("NL", "EOF")]
    for i, t in enumerate(toks):
        before, after = toks[i - 1] if i else None, toks[i + 1] if i + 1 < len(toks) else None
        here = (t.line, t.col)
        member = before is not None and before.text in (".", "?.")
        if t.kind in ("LOWER", "KW") and before is not None and before.text == "@":
            out[(before.line, before.col)] = out[here] = "aspect"
        elif t.kind in ("LOWER", "KW") and (member or t.kind == "LOWER"):
            if before is not None and before.text == "func":
                out[here] = "function"
            elif after is not None and after.text == "(" and (after.line, after.col) == (t.line, t.col + len(t.text)):
                out[here] = "function"
            elif after is not None and after.text == ":" and not member and not (before is not None and before.text in ("let", "mut")):
                out[here] = "label"
            elif member:
                out[here] = "name"
            elif t.text == "fails":
                out[here] = "effect"
        elif t.text == "or" and after is not None and after.text in ("fail", "recover"):
            out[here] = "effect"
    return out


def lexed(text):
    """(tokens, text) of a block: where the lexer refuses a character (`…` in an outline, a `;` in an example of one), the
    character is read as a space, in the returned text too. None when it will not lex that way either."""
    chars = text
    for _ in range(200):
        try:
            return lexer.lex(chars + "\n"), chars
        except lexer.LexError as e:
            if e.code not in ("E-SYN-000", "E-SYN-001"):
                return None
            starts = line_starts(chars)
            at = starts[e.line - 1] + e.col - 1 if e.line <= len(starts) else len(chars)
            if at >= len(chars) or chars[at].isspace() or chars[at] in "\"`":      # an unclosed string or fence
                return None
            chars = chars[:at] + " " + chars[at + 1:]
    return None


def parsed(text, toks, starts=("module", "block")):
    """The block's classes from its parse tree, by position: a module, or the statements of a body. None when neither."""
    for start in starts:
        shift = 0
        if start == "block":
            got = lexed("{\n" + text + "\n}")
            if got is None:
                continue
            toks, shift = got[0], 1
        try:
            tree = parser.generated_module_parse(toks, start, written=True)    # the text as written (X-1379)
        except Exception:  # noqa: BLE001  (the generated parser's own failure type, and a lexer's inside a head body)
            continue
        roles = Roles()
        roles.walk(tree)
        return {(line - shift, col): c for (line, col), c in roles.finish().items()}
    return None


def line_starts(text):
    out = [0]
    for m in re.finditer("\n", text):
        out.append(m.end())
    return out


VERDICT = re.compile(r"//\s*(accept|reject|illustrative)\b")


def fortis(text, starts=("module", "block")):
    """A class for each character of Fortis source, or None when it does not lex."""
    got = lexed(text)
    if got is None:
        return None
    toks, read = got
    roles = parsed(read, toks, starts)
    if roles is None:
        roles = by_neighbours(toks)
    at, classes = line_starts(text), [None] * len(text)
    covered = [False] * len(text)
    for t in toks:
        if t.kind in ("NL", "EOF"):
            continue
        start = at[t.line - 1] + t.col - 1
        end = start + len(t.text)
        if read[start:end] != t.text:
            return None                     # a token that is not its source: nothing is painted on a guess
        paint(covered, start, end, True)
        paint(classes, start, end, roles.get((t.line, t.col)) or by_kind(t))
        if t.kind in TEXTS:
            embedded(text, classes, t, start, end, at)
    # what no token covers is a comment, or blank, or a character the lexer refused
    for k, start in enumerate(at):
        end = at[k + 1] - 1 if k + 1 < len(at) else len(text)
        i = start
        while i < end:
            if not covered[i] and text.startswith("//", i) and not covered[i + 1]:
                m = VERDICT.match(text, i)
                paint(classes, i, end, {"accept": "accept", "reject": "reject", "illustrative": "note"}[m.group(1)] if m else "comment")
                break
            i += 1
    return classes


def embedded(text, classes, t, start, end, at):
    """Inside a string or a fenced block: the holes as the Fortis they hold, and a block of a language known here."""
    holes = []
    for src, line, col in t.interps or ():
        lo = at[line - 1] + col - 1
        if text[lo:lo + len(src)] != src:
            return
        open_ = lo - 1
        while open_ > start and text[open_ - 1] == "$":
            open_ -= 1
        holes.append((open_, lo, lo + len(src), src))
    if t.kind == "BLOCK":
        m = re.match(r"(`+)(\w+)(\$*)", t.text)
        paint(classes, start, start + len(m.group(1)), "punctuation")
        paint(classes, start + len(m.group(1)), start + m.end(), "keyword")
        close = end - len(m.group(1))
        paint(classes, close, end, "punctuation")
        scan = LANGUAGES.get(m.group(2))
        if scan:
            body = list(text[start + m.end():close])
            for open_, _, stop, _ in holes:                     # a hole is one opaque word of the language around it
                for i in range(open_, stop + 1):
                    body[i - start - m.end()] = "\ue000"
            for i, c in enumerate(scan("".join(body))):
                classes[start + m.end() + i] = c
    for open_, lo, stop, src in holes:
        paint(classes, open_, lo, "punctuation")
        paint(classes, stop, stop + 1, "punctuation")
        inner = fortis(src, ("expr",))
        paint(classes, lo, stop, "name")
        for i, c in enumerate(inner or ()):
            classes[lo + i] = c


# ---------------------------------------------------------------------------------------------------------------
# the other languages
# ---------------------------------------------------------------------------------------------------------------

def scanned(rules):
    """A scanner from (class, pattern) rules tried in order at each position; a group named by a class paints that part."""
    compiled = [(c, re.compile(p, re.M)) for c, p in rules]

    def scan(text):
        classes, i = [None] * len(text), 0
        while i < len(text):
            for c, p in compiled:
                m = p.match(text, i)
                if m and m.end() > i:
                    if c:
                        paint(classes, m.start(), m.end(), c)
                    for g, v in m.groupdict().items():
                        if v is not None:
                            paint(classes, m.start(g), m.end(g), g.rstrip("_0123456789"))
                    i = m.end()
                    break
            else:
                i += 1
        return classes
    return scan


STRINGS = r'"(?:[^"\\\n]|\\.)*"'
NUMBER = r"-?\b\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?\b"

json_ = scanned([
    (None, rf'(?P<label>{STRINGS})(?=\s*:)'), ("string", STRINGS), ("number", NUMBER), ("constant", r"\b(?:true|false|null)\b"),
    ("punctuation", r"[{}\[\],:]")])

toml = scanned([
    ("comment", r"#.*"), ("type", r"^[ \t]*\[\[?[^\]\n]+\]\]?"), (None, r'^[ \t]*(?P<label>(?:[\w.-]+|"[^"\n]*"))(?=[ \t]*=)'),
    ("string", r'"""[\s\S]*?"""|' + STRINGS + r"|'[^'\n]*'"), ("constant", r"\b(?:true|false)\b"), ("number", NUMBER),
    (None, r"(?P<label>[\w-]+)(?=[ \t]*=)"), (None, r"[\w.-]+"), ("operator", "="), ("punctuation", r"[\[\]{},.]")])

SQL_WORDS = """add all alter and as asc begin between by cascade case check column commit constraint create cross default delete desc distinct drop else end
exists foreign from group having if in index inner insert into is join key left like limit not null offset on or order outer primary references
rollback select set table then transaction union unique update using values view when where with without rowid strict returning pragma""".split()
SQL_TYPES = "integer text real blob numeric boolean varchar timestamp date".split()
sql = scanned([
    ("comment", r"--.*|/\*[\s\S]*?\*/"), ("string", r"'(?:[^']|'')*'"), ("label", r'"[^"\n]*"'), ("constant", r"\?\d*|[:@$]\w+"),
    ("keyword", r"(?i:\b(?:" + "|".join(SQL_WORDS) + r")\b)"), ("type", r"(?i:\b(?:" + "|".join(SQL_TYPES) + r")\b)"),
    ("function", r"\b\w+(?=\()"), ("number", NUMBER), ("name", r"\w+"), ("operator", r"[=<>!+*/%|-]+"), ("punctuation", r"[(),;.]")])


# A `regex` block's pattern (LR 16.2): escapes and `\d`-style classes as constants, `[…]` as strings, repetition and
# `|` as operators, anchors and a flag group as keywords, a named group's name as a label, the other parentheses as
# punctuation; the pattern's own scalars have no class. editors/build.py's `regex` rules say the same.
regex_ = scanned([
    ("keyword", r"\(\?[a-z]+\)"), ("keyword", r"\\[AzbB]|[\^$]"), ("constant", r"\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]*\}?|.)"),
    ("string", r"\[\^?\]?(?:\\.|[^\]\\\n`])*\]?"), (None, r"(?P<punctuation>\(\?<)(?P<label>[A-Za-z_]\w*)(?P<punctuation_1>>)"),
    ("punctuation", r"\(\?:|[()]"), ("operator", r"(?:[+*?]|\{\d+(?:,\d*)?\})\??|\|")])


def html_(text):
    """HTML, a fragment or a page: the tags, their attributes and values, comments and character references."""
    classes = [None] * len(text)
    for m in re.finditer(r"(?P<comment><!--[\s\S]*?-->)|(?P<tag><(?P<slash>/?)(?P<name>!?[A-Za-z][\w:-]*)(?P<rest>(?:[^<>\"']|\"[^\"]*\"|'[^']*')*)>)|(?P<ref>&(?:#\d+|#x[0-9a-fA-F]+|\w+);)", text):
        if m.group("comment"):
            paint(classes, m.start(), m.end(), "comment")
        elif m.group("ref"):
            paint(classes, m.start(), m.end(), "constant")
        else:
            paint(classes, m.start(), m.end(), "punctuation")
            paint(classes, m.start("name"), m.end("name"), "keyword")
            for a in re.finditer(r"(?P<attr>[^\s=/\"'>\ue000]+)(?:(?P<eq>\s*=\s*)(?P<value>\"[^\"]*\"|'[^']*'|[^\s\"'>]+))?", m.group("rest")):
                paint(classes, m.start("rest") + a.start("attr"), m.start("rest") + a.end("attr"), "label")
                if a.group("value"):
                    paint(classes, m.start("rest") + a.start("value"), m.start("rest") + a.end("value"), "string")
    return classes


def yaml(text):
    """YAML as the manifests and lockfiles write it: comments, keys, scalars, flow lists and maps, and block scalars."""
    classes, at = [None] * len(text), 0
    block = None                            # the indent of the key whose block scalar (`|`, `>`) is open
    value = scanned([
        ("string", r"""'(?:[^'\n]|'')*'|""" + STRINGS), (None, r"""(?<![^\s{,\[])(?P<label>[\w.$/@-]+|"[^"\n]*")(?=:(?:\s|$))"""),
        ("constant", r"(?<![^\s\[{,:])(?:true|false|null|~)(?![^\s\]},])"), ("number", r"(?<![^\s\[{,:])-?\d[\d_]*(?:\.\d+)?(?![^\s\]},])"),
        ("punctuation", r"[\[\]{},]|:(?=\s|$)|-(?=\s|$)|[|>][+-]?$"), ("string", r"[^\s\[\]{},:#'\"][^\s\[\]{},]*(?<!:)")])
    for line in text.split("\n"):
        indent = len(line) - len(line.lstrip(" "))
        if block is not None and line.strip() and indent <= block:
            block = None
        if block is not None:
            paint(classes, at + indent, at + len(line), "string")
        else:
            cut = next((m.start() for m in re.finditer(r"(?:^|(?<=\s))#", line) if quotes_closed(line[:m.start()])), len(line))
            for i, c in enumerate(value(line[:cut])):
                classes[at + i] = c
            paint(classes, at + cut, at + len(line), "comment")
            if re.search(r":\s+[|>][+-]?\s*$", line[:cut]):
                block = indent
        at += len(line) + 1
    return classes


def quotes_closed(s):
    return len(re.findall(r'(?<!\\)"', s)) % 2 == 0 and s.count("'") % 2 == 0


SH_WORDS = {"if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case", "esac", "function", "export", "local", "return", "set", "time"}
# The programs whose first word says what they do, and those words. A code span in prose is a command only when it is one of these
# programs with one of its words or an option: `fortis` alone, `fortis.host` and `fortisc 1.0.0` are names.
PROGRAMS = {
    "fortis": "build check diff dev effects elaborate explain fmt lock lsp mcp migrate new package review run scaffold skill test trace view",
    "fortisc": "build check daemon dev diff effects elaborate explain fmt lock lsp mcp migrate native new review run syntax test trace view vm",
    "cargo": "add bench build check clippy doc fetch fmt install metadata run test update vendor",
    "git": "add archive branch checkout clone commit diff fetch init log merge pull push show status switch tag worktree",
    "docker": "build buildx compose exec image images inspect login logs network ps pull push rm run stop tag volume",
}
PROGRAMS = {program: set(words.split()) for program, words in PROGRAMS.items()}
TWO_WORDS = {("fortis", "skill"), ("git", "worktree"), ("docker", "buildx"), ("docker", "compose"), ("docker", "image"), ("docker", "network"), ("docker", "volume")}
# what a block of commands begins with: a page shows none of these plain (test_highlight.py)
COMMAND = re.compile(r"\s*(?:[$%] +)?(?:[\w.-]*/)*(?:fortis|fortisc|cargo|git|docker|python3|pip|curl|npm|npx|rustup|podman|apt-get|brew|sudo)(?= +[\w./$'\"<\[-])")
PATH = re.compile(r"\.{1,2}|~?[\w.@:*{}…-]*/\S*|[\w*-][\w.*-]*\.(?:ft|md|json|ya?ml|toml|txt|lock|log|py|rs|sh|sql|html|db|env|crt|key|pem|csv)(?::[\w:]+)?")


def word_of(classes, start, word):
    """A word after the command: an option, a path, or a name to be replaced (`FILE.ft`, `DIR`, `[ARGS…]`); any other is plain."""
    inner = word.strip("[]")
    if inner != word and inner:
        at = word.index(inner)
        paint(classes, start, start + at, "punctuation")
        paint(classes, start + at + len(inner), start + len(word), "punctuation")
        start, word = start + at, inner
    option = re.match(r"--?[A-Za-z][\w-]*|--$", word)
    if option:
        paint(classes, start, start + option.end(), "option")
    elif re.fullmatch(r"[A-Z][A-Z0-9_]*(?:(?:\.ft|[:/.…]+)(?:[A-Z]\w*)?)*", word):
        paint(classes, start, start + len(word), "label")
    elif PATH.fullmatch(word):
        paint(classes, start, start + len(word), "path")


def sh(text):
    """Shell: the command at the start of each simple command, what it is told to do (`fortis check`, `git worktree add`), its
    options, paths, strings, variables, redirections and comments."""
    classes, i, command, named, program = [None] * len(text), 0, True, False, None
    tokens = re.compile(r"""(?P<comment>(?:(?<=\s)|^)\#.*)|(?P<string>"(?:[^"\\]|\\.)*"|'[^']*')|(?P<constant>\$(?:\{[^}]*\}|\w+|[?@#*!$]))|(?P<newline>\n)
        |(?P<joined>\\\n)|(?P<or>(?<=[\w\]])\|(?=[\w\[]))|(?P<operator>&&|\|\||[|;&]|\d?>>?(?:&\d)?|<<?-?)|(?P<punctuation>[(){}])|(?P<word>(?:[^\s"'$|;&<>(){}\\]|\\.)+|\$(?=\s))""", re.X | re.M)
    while i < len(text):
        m = tokens.match(text, i)
        if not m:
            i += 1
            continue
        kind, word = m.lastgroup, m.group()
        if kind == "word":
            if word == "$" or (word == "%" and command):
                paint(classes, i, m.end(), "prompt")
            elif (command or named) and re.match(r"\w+=", word):
                paint(classes, i, i + word.index("="), "label")
            elif command:
                paint(classes, i, m.end(), "keyword" if word in SH_WORDS else "command")
                command = word in SH_WORDS - {"for", "in", "case", "export", "local", "set", "return"}
                named = word in ("export", "local")
                program = word.rsplit("/", 1)[-1]
            elif word in PROGRAMS.get(program, ()):
                paint(classes, i, m.end(), "subcommand")
                program = (program, word)
            elif program in TWO_WORDS and re.fullmatch(r"[a-z]+", word):
                paint(classes, i, m.end(), "subcommand")
                program = None
            else:
                word_of(classes, i, word)
                program = program if word.startswith(("-", "+")) else None
        elif kind == "newline":
            command, named, program = True, False, None
        elif kind == "or":                      # `FILE|DIR`: one or the other, not a pipe
            paint(classes, i, m.end(), "punctuation")
        elif kind == "operator":
            paint(classes, i, m.end(), kind)
            command = word in ("&&", "||", "|", ";", "&") and not re.match(r"\s*[A-Z]+\b(?!=)", text[m.end():])      # `NEW | BASE`
        elif kind != "joined":
            paint(classes, i, m.end(), kind)
            command = command and kind in ("comment", "punctuation")
            if kind == "string":
                for v in re.finditer(r"\$(?:\{[^}]*\}|\w+)", word if word[0] == '"' else ""):
                    paint(classes, i + v.start(), i + v.end(), "constant")
        i = m.end()
    return classes


# A record's text has the parts and the hierarchy it has on a terminal (record_colour.py, X-1363): {part: class}
RECORD = {"error": "reject", "warning": "warning", "info": "info", "pass": "pass", "code": "code", "place": "place", "quiet": "quiet", "label": "field", "value": "string",
          "name": "quoted"}


def record(text, plain=None):
    """The classes of a text that may hold records: each record's parts are record_colour's, and any other line has the class PLAIN.
    A line is a record's own when it has a word that says how bad it is; its fields and its correction are the lines after it."""
    classes, inside = [], False
    for k, line in enumerate(text.split("\n")):
        found = record_colour.spans(line)
        parts = {part for part, _ in found if part}
        inside = bool(parts & {"error", "warning", "info", "pass"}) or (inside and bool(parts))
        classes += [None] if k else []
        for part, piece in found if inside else [(None, line)]:
            classes += [RECORD[part] if part else None if inside else plain] * len(piece)
    return classes


def console(text):
    """A transcript: each line after a `$ ` is a command (and the lines that a `\\` joins to it), and every other line is what was
    printed: a record, a line that a change adds or takes away, or plain output."""
    classes, diff = [], "\n@@ " in text
    printed = record(text, "output")
    for m in re.finditer(r"(\$ (?:.*\\\n)*.*)|(.*)", text):
        if m.start() > len(classes):
            classes.append(None)                # the line's end
        line = m.group()
        changed = {"+": "accept", "-": "reject"}.get(line[:1]) if diff else None
        classes += sh(line) if m.group(1) else [changed] * len(line) if changed else printed[m.start():m.end()]
    return classes


def output(text):
    """What a tool printed: its records have their parts, and the rest is plain."""
    classes = record(text)
    return classes if any(classes) else None


def records(text):
    """The toolchain's records: JSON, one object a line. A block with any other line is plain."""
    for line in text.split("\n"):
        if line.strip():
            try:
                json.loads(line)
            except ValueError:
                return None
    return json_(text)


def dockerfile(text):
    """A Dockerfile: each line's instruction, a stage's `AS`, options, strings and comments; a RUN's command is shell's."""
    classes = [None] * len(text)
    for m in re.finditer(r"^[ \t]*(?:(#.*)|([A-Za-z]+)\b((?:\\\n|.)*))$", text, re.M):
        if m.group(1):
            paint(classes, *m.span(1), "comment")
            continue
        paint(classes, *m.span(2), "keyword")
        word, rest, at = m.group(2).upper(), m.group(3), m.start(3)
        if word == "RUN":
            classes[at:m.end(3)] = sh(rest)
            continue
        for part in re.finditer(r'"(?:[^"\\]|\\.)*"|(?<=\s)--[\w-]+|\$(?:\{[^}]*\}|\w+)|(?<=\s)(?i:as)(?=\s)|(?<=\s)\w+(?==)', rest):
            t = part.group()
            c = "string" if t[0] == '"' else "constant" if t[0] == "$" else "option" if t[0] == "-" else "label" if word in ("ENV", "ARG", "LABEL") else "keyword" if word == "FROM" else None
            if c:
                paint(classes, at + part.start(), at + part.end(), c)
    return classes


LANGUAGES = {"json": json_, "toml": toml, "sql": sql, "html": html_, "regex": regex_, "yaml": yaml, "sh": sh, "dockerfile": dockerfile, "records": records,
             "console": console, "output": output, "text": output}


def block(lang, text):
    """A block of a language known here as highlighted HTML, or None: the block is shown as it is."""
    classes = (fortis if lang == "fortis" else LANGUAGES.get(lang, lambda _: None))(text)
    return None if classes is None else to_html(text, classes)


# ---------------------------------------------------------------------------------------------------------------
# code in prose
# ---------------------------------------------------------------------------------------------------------------

# Keywords of Fortis that are also, in these pages, a command, a check, a file format's word or a plain English one: alone in
# prose they stay plain.
PLAIN_WORDS = {"test", "view", "model", "component", "context", "application", "explore", "action", "resource", "embed", "record", "version", "encoding", "on",
               "from", "with", "as", "is", "in", "or", "before", "after", "once", "required", "property", "cases", "bench", "fuzz", "type", "error", "success",
               "failure", "present", "metadata", "needs", "provide", "inject", "scope", "true", "false", "null"}
# what a declaration or statement written whole in prose begins with, after any effect words
DECLARES = {"func", "fn", "let", "class", "enum", "interface", "mixin", "implement", "contract", "aspect", "observation", "match", "import", "export", "const",
            "expect", "defer", "discard", "capture", "return", "if", "for", "while"}


def command(text):
    """Whether a code span is a command: one of PROGRAMS with one of its words or an option, or Python given an option, after any
    variables it is given (`KEY=1 fortis run app`) and a `cd`."""
    m = re.match(r"(?:\$ )?(?:cd \S+ && )?(?:[A-Z][A-Z0-9_]*=\S+ +)*(?:[\w.-]+/)*([a-z]+[0-9]?) +(--?[A-Za-z][\w-]*|[a-z]+)(?![\w.:/-])", text)
    if not m or "\n" in text:
        return False
    program, word = m.groups()
    return word in PROGRAMS.get(program, ()) or (word.startswith("-") and (program in PROGRAMS or program == "python3"))


def inline(text):
    """A code span in prose as highlighted HTML when it can only be Fortis, else None, and the span stays plain. It can only
    be Fortis when it is words of the language that are no other word of these pages (`editable`, `or fail`, `let mut`), or
    a whole declaration, head, statement or marked place that the grammar accepts and such words begin
    (`pure func count(self) Int`, `move order`).
    A type or a name alone is never coloured: in prose its colour would read as a link's. A command (`fortis check FILE`) is
    coloured as the shell's."""
    if command(text):
        return to_html(text, sh(text))
    if not text or "\n" in text or "…" in text:
        return None
    try:
        read = lexer.lex(text + "\n")
    except lexer.LexError:
        return None
    toks = [t for t in read if t.kind not in ("NL", "EOF")]
    if not toks or toks[0].kind != "KW":
        return None
    if all(t.kind == "KW" for t in toks):
        if len(toks) == 1 and toks[0].text in PLAIN_WORDS or all(t.text in PLAIN_WORDS for t in toks):
            return None
        return to_html(text, fortis(text))
    begins = next((t.text for t in toks if t.text not in EFFECT), None)
    if toks[0].text in PLAIN_WORDS or (begins not in DECLARES and toks[0].text not in OWN | EFFECT):
        return None
    for start in ("module", "funcHead", "methodHead", "statement", "type", "expr"):
        if accepts(read, start):
            return to_html(text, fortis(text, (start,)))
    return None


def accepts(toks, start):
    """Whether the grammar's rule START reads the tokens, which end with a file's line end as the generated parser expects."""
    try:
        parser.generated_module_parse(toks, start, written=True)
        return True
    except Exception:  # noqa: BLE001  (the generated parser's own failure type)
        return False
