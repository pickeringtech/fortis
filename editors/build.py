"""The editors' highlighting, made from the words and literals that the language's own lexer and the website's highlighter use
(conformance/tools/lexer.py and highlight.py), and the Visual Studio Code extension as one file.

    python3 -I editors/build.py                check that the generated files are current
    python3 -I editors/build.py --write        write them
    python3 -I editors/build.py --vsix [OUT]   pack the Visual Studio Code extension (build/fortis.vsix)

The generated files are GENERATED's: a TextMate grammar, which Visual Studio Code reads, and a Vim syntax file, which Vim and
Neovim read. Neither editor has Fortis's parser, so both class a name by the characters beside it, as highlight.py does where
a block does not parse: `name(` is called, `name:` is a label, `Name` is a type. Where only the parse tree can tell, such as a
variant written without its enum, an editor shows a type and the website a constant. tests/python/documentation/test_editors.py
holds both files to the website's classes, with `Grammar`, a small tokenizer for the rules used here.

The .vsix is the same bytes for the same sources: a zip with fixed dates, and the toolchain's version in its package.json.
Nothing is fetched, and nothing is published."""
from __future__ import annotations

import json
import os
import re
import sys
import zipfile
from xml.sax.saxutils import escape

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, os.path.join(ROOT, "conformance", "tools"))
import highlight  # noqa: E402
import lexer  # noqa: E402

VSCODE = os.path.join(HERE, "vscode")
GRAMMAR = "editors/vscode/syntaxes/fortis.tmLanguage.json"
VIM = "editors/vim/syntax/fortis.vim"

# Each scope of the grammar, and the website's class that it stands for (highlight.CLASSES). A theme colours a scope by its
# first words. An escape is a part of its string on the website; editors show it, so it has a scope of its own.
SCOPES = {
    "keyword.control.fortis": "keyword",
    "storage.modifier.ownership.fortis": "own",
    "keyword.other.effect.fortis": "effect",
    "entity.name.function.decorator.fortis": "aspect",
    "entity.name.type.fortis": "type",
    "entity.name.function.fortis": "function",
    "variable.parameter.label.fortis": "label",
    "constant.language.fortis": "constant",
    "constant.numeric.fortis": "number",
    "string.quoted.fortis": "string",
    "constant.character.escape.fortis": "string",
    "comment.line.double-slash.fortis": "comment",
    "comment.line.double-slash.accept.fortis": "accept",
    "comment.line.double-slash.reject.fortis": "reject",
    "comment.line.double-slash.note.fortis": "note",
    "variable.other.fortis": "name",
    "keyword.operator.fortis": "operator",
    "punctuation.fortis": "punctuation",
    "punctuation.section.embedded.fortis": "punctuation",
    "entity.name.tag.html.fortis": "keyword",
    "entity.other.attribute-name.html.fortis": "label",
    "string.quoted.html.fortis": "string",
    "constant.character.entity.html.fortis": "constant",
    "comment.block.html.fortis": "comment",
    "punctuation.definition.tag.html.fortis": "punctuation",
    "keyword.control.anchor.regex.fortis": "keyword",
    "constant.character.escape.regex.fortis": "constant",
    "string.regexp.class.fortis": "string",
    "entity.name.label.group.regex.fortis": "label",
    "punctuation.definition.group.regex.fortis": "punctuation",
    "keyword.operator.quantifier.regex.fortis": "operator",
    "keyword.other.sql.fortis": "keyword",
    "support.function.sql.fortis": "function",
    "string.quoted.single.sql.fortis": "string",
    "variable.other.quoted.sql.fortis": "name",
    "constant.numeric.sql.fortis": "number",
    "comment.line.double-dash.sql.fortis": "comment",
}
SCOPE = {c: s for s, c in reversed(SCOPES.items())}         # a class's first scope
REGEX = {"keyword": "keyword.control.anchor.regex.fortis", "constant": "constant.character.escape.regex.fortis", "string": "string.regexp.class.fortis",
         "label": "entity.name.label.group.regex.fortis", "punctuation": "punctuation.definition.group.regex.fortis", "operator": "keyword.operator.quantifier.regex.fortis"}
HTML = {"keyword": "entity.name.tag.html.fortis", "label": "entity.other.attribute-name.html.fortis", "string": "string.quoted.html.fortis",
        "constant": "constant.character.entity.html.fortis", "comment": "comment.block.html.fortis", "punctuation": "punctuation.definition.tag.html.fortis"}

SQL = {"keyword": "keyword.other.sql.fortis", "function": "support.function.sql.fortis", "string": "string.quoted.single.sql.fortis",
       "name": "variable.other.quoted.sql.fortis", "number": "constant.numeric.sql.fortis", "comment": "comment.line.double-dash.sql.fortis"}
# the words of sqlite blocks (LR 16.3): the inventory's keywords, and those a raw block meets most
SQL_KEYWORDS = ("select distinct from where group by having order limit offset join inner left outer on as insert into values update set "
                "delete returning and or not is null in like between case when then else end cast integer real text true false asc desc "
                "nulls first last with union intersect except exists conflict do replace").split()
SQL_FUNCTIONS = "count sum total avg min max coalesce lower upper trim length abs".split()

HEADS = ("component", "context", "explore", "view")          # the grammar's headWord
FENCE = r"(?=^[ \t]*`{3}|`{3})"                              # where HTML that is not finished yet ends
LOWER, UPPER, ANY = "[a-z_][A-Za-z0-9_]*", "[A-Z][A-Za-z0-9_]*", "[A-Za-z_][A-Za-z0-9_]*"


def words(chosen):
    return "|".join(sorted(chosen))


def keywords():
    """{class: keywords}, as highlight.by_kind classes them."""
    out = {}
    for word in sorted(lexer.KEYWORDS):
        out.setdefault(highlight.by_kind(lexer.Token("KW", word, 1, 1)), []).append(word)
    return out


def numbers():
    """The lexer's literals, in the order it tries them; each ends where no letter or digit follows."""
    return [p.pattern for _, p in lexer._NUMBERS]


def operators():
    """The lexer's marks, the longest first as it tries them: (operators of more than one character, the others, delimiters)."""
    marks = [p for p in lexer.PUNCT if p not in highlight.DELIMITERS]
    return [p for p in marks if len(p) > 1], [p for p in marks if len(p) == 1], sorted(highlight.DELIMITERS)


# ---------------------------------------------------------------------------------------------------------------
# the TextMate grammar
# ---------------------------------------------------------------------------------------------------------------

def rule(match, *classes, scopes=SCOPE):
    """A rule of one match: one class for the whole of it, or a class for each of its groups."""
    if re.compile(match).groups == 0:
        return {"name": scopes[classes[0]], "match": match}
    return {"match": match, "captures": captures(*classes, scopes=scopes)}


def captures(*classes, scopes=SCOPE):
    return {str(i): {"name": scopes[c]} for i, c in enumerate(classes, 1) if c}


def include(*names):
    return [{"include": "#" + n} for n in names]


def blocks(tag, inside, content):
    """The rules of a fenced block whose tag matches TAG (LR 3.8). A hole starts with as many `$` as the tag is marked with, and
    a block over several lines ends at a line that begins with its own fence. An inline block ends on its line."""
    out = []
    for mark, hole in ((r"\${3,}", "hole-3"), (r"\${2}", "hole-2"), ("", "hole")):
        # "punctuation, keyword": the fence, then the tag with its mark
        begin = rf"(`{{3,}})({tag}{mark})(?!\$)"
        shared = {"beginCaptures": captures("punctuation", "keyword"), "endCaptures": captures("punctuation"),
                  "contentName": content, "patterns": include(hole, *inside)}
        out.append({"begin": begin + r"[ \t]*$", "end": r"^[ \t]*(\1)(?!`)", **shared})
        out.append({"begin": begin + " ", "end": r"(?<!`)(\1)(?!`)|$", **shared})
    return out


def hole(dollars):
    """`${...}`, which holds Fortis. A hole ends on its line, so one that is being typed takes nothing after it."""
    return {"name": "meta.embedded.hole.fortis", "begin": rf"(\${{{dollars},}}\{{)", "end": r"(\})|$",
            "beginCaptures": {"1": {"name": "punctuation.section.embedded.fortis"}}, "endCaptures": {"1": {"name": "punctuation.section.embedded.fortis"}},
            "patterns": include("hole-braces", "code")}


def grammar():
    """The grammar, as the JSON that an editor reads. Rules are tried in order at each place, and the first place wins."""
    kinds = keywords()
    long, short, delimiters = operators()
    any_of = lambda marks: "|".join(re.escape(m) for m in marks)                    # noqa: E731
    arm = rf"(?:\([^()]*\))?(?:\s*\|\s*{UPPER}(?:\([^()]*\))?)*\s*(?:if\b.*)?=>"             # `Open | Done(by: who) =>`
    code = [
        ("comments", [rule(rf"//\s*{word}\b.*", c) for word, c in (("accept", "accept"), ("reject", "reject"), ("illustrative", "note"))] + [rule("//.*", "comment")]),
        ("blocks", blocks("html", ["html"], "meta.embedded.block.html.fortis") + blocks("regex", ["regex"], "meta.embedded.block.regex.fortis")
         + blocks("sqlite", ["sql"], "meta.embedded.block.sql.fortis") + blocks(LOWER, [], SCOPE["string"])),
        ("strings", [
            {"name": SCOPE["string"], "begin": '"""', "end": '"""'},
            {"name": SCOPE["string"], "begin": r'\bb"', "end": '"|$', "patterns": include("escape")},
            {"begin": '(")', "end": '(")|$', "beginCaptures": captures("string"), "endCaptures": captures("string"), "patterns": [
                *include("escape", "hole"), rule(r'(?:[^"\\$]|\$(?!\$*\{))+', "string")]}]),
        ("numbers", [rule(rf"\b(?:{p})(?![A-Za-z0-9_])", "number") for p in numbers()]),
        ("aspects", [rule(rf"@{ANY}", "aspect"), rule(rf"\b(aspect)\s+({ANY})", "keyword", "aspect")]),
        ("declarations", [
            rule(rf"\b(func)\s+({ANY})", "keyword", "function"),
            rule(rf"\b(const)\s+({ANY})", "keyword", "constant"),
            rule(rf"\b(let)\s+(mut)\s+({LOWER})", "keyword", "own", "name"),
            rule(rf"\b(let)\s+(?!(?:mut|present)\b)({LOWER})", "keyword", "name"),     # `if let present(x)` tests an optional (X-1414)
            {"begin": rf"\b(enum)\s+({UPPER})", "end": r"(\})", "beginCaptures": captures("keyword", "type"), "endCaptures": captures("punctuation"),
             "patterns": [*include("comments"), rule(rf"(?:^|(?<=\{{))\s*({UPPER})", "constant"), {"begin": r"(\()", "end": r"(\))", "beginCaptures": captures("punctuation"),
                          "endCaptures": captures("punctuation"), "patterns": include("code")}, *include("code")]}]),
        # the words that are keywords only where they stand (highlight.CONTEXTUAL)
        ("contextual", [
            rule(r"\b(cleanup)(?=\s*\()", "keyword"),
            rule(r"^(extend)(?=\s+(?:[A-Z({]|dynamic\b|fn\b))", "keyword"),
            rule(r"\b(convert)\s+(from|to)\b", "keyword", "keyword"),
            rule(r"\b(examples)(?=\s*\{)", "keyword"),
            rule(rf"\b(server|client|hybrid)(?=\s+(?:{words(HEADS)})\b)", "keyword"),
            rule(r"\b(inject)\s+(lazy)\b", "keyword", "keyword"),
            rule(rf"^\s*(key)(?=\s+{LOWER}\s*:)", "keyword"),
            rule(r"\b(payload)(?=\s*\{)", "label"),
            rule(r"\b(requires|excludes)\s+(capability)\b", "keyword", "keyword"),
            rule(r"(?<=[A-Za-z0-9_)\]>}\"] )(fails)\b(?!\s*[=.(:,?])", "effect"),
            rule(r"\b(matches)\s+(snapshot)\b", "keyword", "keyword"),
            rule(r"\b(coercion)(?=\s+func\b)", "effect"),
            rule(r"\b(coerced)\s+(by)\b", "keyword", "keyword"),
            rule(rf"\b(required)\s*(:)\s*(?!(?:{words(lexer.KEYWORDS)})\b)({LOWER})", "keyword", "punctuation", "constant"),
            rule(rf"\b(forbids)\s+({LOWER})", "keyword", "effect"),
            rule(r"\b(from)\s+(static)\b", "own", "own"),
            rule(r"\b(from)\b", "own"), rule(r"\b(or)\b", "effect")]),
        ("members", [
            rule(r"\.\.\.|\.\.<|\.\.", "operator"),
            rule(rf"({UPPER})(\.)({UPPER})", "type", "punctuation", "constant"),
            rule(rf"([\])>])(\.)({UPPER})", "punctuation", "punctuation", "constant"),
            rule(rf"(\?\.)\s*({ANY})(?=\()", "operator", "function"), rule(rf"(\?\.)\s*({LOWER})", "operator", "name"),
            rule(rf"(\.)\s*({LOWER})(?=\()", "punctuation", "function"), rule(rf"(\.)\s*({LOWER})", "punctuation", "name")]),
        ("keywords", [rule(rf"\b(?:{words(w)})\b", c) for c, w in kinds.items()]),
        ("names", [rule(rf"\b{LOWER}(?=\()", "function"), rule(rf"\b{LOWER}(?=\s*:)", "label"), rule(rf"\b{LOWER}", "name")]),
        ("types", [
            rule(rf"(?:^\s*|(?<=\| ))({UPPER})(?={arm})", "constant"),
            {"begin": rf"\b({UPPER})\s*(<)(?![<=])", "end": r"(>)|$", "beginCaptures": captures("type", "punctuation"), "endCaptures": captures("punctuation"), "patterns": include("code")},
            {"begin": r"(\])(<)(?![<=])", "end": r"(>)|$", "beginCaptures": captures("punctuation", "punctuation"), "endCaptures": captures("punctuation"), "patterns": include("code")},
            rule(rf"\b{UPPER}", "type")]),
        ("marks", [rule(any_of(long), "operator"), rule(any_of(short), "operator"), rule(any_of(delimiters), "punctuation")]),
    ]
    within = {
        # the seven escapes of LR 3.6; a backslash before any other character is no escape, and is shown as its string (D-1911)
        "escape": rule(r'\\[\\"$ntr0]', "string", scopes={"string": "constant.character.escape.fortis"}),
        "hole": hole(1), "hole-2": hole(2), "hole-3": hole(3),
        "hole-braces": {"begin": r"(\{)", "end": r"(\})|$", "beginCaptures": captures("punctuation"), "endCaptures": captures("punctuation"), "patterns": include("hole-braces", "code")},
        # highlight.regex_: escapes, classes, repetition, anchors, flags and group names; the pattern's own scalars have no scope
        "regex": {"patterns": [
            rule(r"\(\?[a-z]+\)", "keyword", scopes=REGEX), rule(r"\\[AzbB]|[\^$]", "keyword", scopes=REGEX),
            rule(r"\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]*\}?|.)", "constant", scopes=REGEX),
            rule(r"\[\^?\]?(?:\\.|[^\]\\`])*\]?", "string", scopes=REGEX),
            rule(r"(\(\?<)([A-Za-z_]\w*)(>)", "punctuation", "label", "punctuation", scopes=REGEX),
            rule(r"\(\?:|[()]", "punctuation", scopes=REGEX), rule(r"(?:[+*?]|\{\d+(?:,\d*)?\})\??|\|", "operator", scopes=REGEX)]},
        # highlight.html_: tags, attributes and their values, comments and character references; a page's own words have no scope
        "html": {"patterns": [
            {"name": HTML["comment"], "begin": "<!--", "end": f"-->|{FENCE}"},
            rule(r"&(?:#[0-9]+|#x[0-9a-fA-F]+|[A-Za-z0-9_]+);", "constant", scopes=HTML),
            {"begin": r"(</?)(!?[A-Za-z][A-Za-z0-9_:-]*)", "end": f"(/?>)|{FENCE}", "beginCaptures": captures("punctuation", "keyword", scopes=HTML), "endCaptures": captures("punctuation", scopes=HTML),
             "patterns": [*include("hole"), *({"begin": f"({q})", "end": f"({q})|{FENCE}", "beginCaptures": captures("string", scopes=HTML), "endCaptures": captures("string", scopes=HTML),
                                               "patterns": [*include("hole"), rule(rf"(?:[^{q}$`]|`(?!``)|\$(?!\$*\{{))+", "string", scopes=HTML)]} for q in "\"'"),
                          rule(r"(=)\s*([^\s\"'>=$`]+)", "punctuation", "string", scopes=HTML), rule(r"[^\s=/\"'>$`]+", "label", scopes=HTML), rule("=", "punctuation", scopes=HTML)]}]},
        # sqlite blocks: keywords and functions in lower or upper case, '…' strings with '', "…" names, numbers and -- comments
        "sql": {"patterns": [
            {"name": SQL["comment"], "match": r"--.*?(?=`{3}|$)"},
            {"begin": "(')", "end": f"(')|{FENCE}", "beginCaptures": captures("string", scopes=SQL), "endCaptures": captures("string", scopes=SQL),
             "patterns": [*include("hole"), rule(r"(?:[^'$`]|`(?!``)|\$(?!\$*\{))+", "string", scopes=SQL)]},
            {"begin": '(")', "end": f'(")|{FENCE}', "beginCaptures": captures("name", scopes=SQL), "endCaptures": captures("name", scopes=SQL),
             "patterns": [rule(r'(?:[^"$`]|`(?!``)|\$(?!\$*\{))+', "name", scopes=SQL)]},
            rule(rf"\b(?:{'|'.join(w for f in SQL_FUNCTIONS for w in (f, f.upper()))})\b(?=\s*\()", "function", scopes=SQL),
            rule(rf"\b(?:{'|'.join(w for k in SQL_KEYWORDS for w in (k, k.upper()))})\b", "keyword", scopes=SQL),
            rule(r"\b[0-9]+(?:\.[0-9]+)?\b", "number", scopes=SQL)]},
    }
    return {"comment": "Generated by editors/build.py from the language's own tables: change them, then run python3 -I editors/build.py --write.",
            "name": "Fortis", "scopeName": "source.fortis", "fileTypes": ["ft"], "patterns": include("code"),
            "repository": {"code": {"patterns": include(*(name for name, _ in code))}, **{name: {"patterns": rules} for name, rules in code}, **within}}


class Grammar:
    """A tokenizer for the TextMate rules that `grammar` uses: match, begin and end (with a `\\1` in the end), captures, names,
    content names and includes of the grammar's own rules. It reads a line at a time, as an editor does."""

    def __init__(self, data):
        self.data, self.compiled, self.flat = data, {}, {}

    def regex(self, pattern):
        if pattern not in self.compiled:
            self.compiled[pattern] = re.compile(pattern)
        return self.compiled[pattern]

    def rules(self, patterns):
        """The rules of a list, its includes replaced by what they name."""
        key = id(patterns)
        if key not in self.flat:
            out, seen = [], set()

            def add(items):
                for p in items:
                    if "include" in p:
                        if p["include"] not in seen:
                            seen.add(p["include"])
                            add([self.data["repository"][p["include"][1:]]])
                    elif "match" in p or "begin" in p:
                        out.append(p)
                    else:
                        add(p["patterns"])
            add(patterns)
            self.flat[key] = out
        return self.flat[key]

    def scopes(self, text):
        """The innermost scope of each character that names a class (SCOPES), or None."""
        out, stack, at = [None] * len(text), [], 0

        def paint(start, end, name):
            if name in SCOPES:
                out[at + start:at + end] = [name] * (end - start)

        def within():
            names = [s for _, _, r in stack for s in (r.get("name"), r.get("contentName")) if s]
            return next((s for s in reversed(names) if s in SCOPES or s.startswith("meta.")), None)

        def groups(m, rules):
            for g, r in rules.items():
                if m.group(int(g)) is not None:
                    paint(m.start(int(g)), m.end(int(g)), r["name"])
        for line in text.split("\n"):
            i, stuck = 0, set()
            while i <= len(line):
                end, patterns = (stack[-1][0], stack[-1][1]) if stack else (None, self.data["patterns"])
                found = self.regex(end).search(line, i) if end else None
                best = None
                for r in self.rules(patterns):
                    m = self.regex(r.get("match") or r["begin"]).search(line, i)
                    if m and (best is None or m.start() < best[0].start()):
                        best = (m, r)
                        if m.start() == i:
                            break
                if found and (best is None or found.start() <= best[0].start()):
                    paint(i, found.start(), within())
                    top = stack.pop()[2]
                    paint(found.start(), found.end(), top.get("name"))
                    groups(found, top.get("endCaptures", {}))
                    if found.end() == i and not stack:
                        if i == len(line):
                            break
                    i = found.end()
                    continue
                if best is None:
                    paint(i, len(line), within())
                    break
                m, r = best
                paint(i, m.start(), within())
                if m.end() == i and (i, id(r)) in stuck:
                    raise AssertionError(f"a rule that reads nothing: {r}")
                stuck.add((i, id(r)))
                paint(m.start(), m.end(), within())
                paint(m.start(), m.end(), r.get("name"))
                groups(m, r.get("captures") or r.get("beginCaptures") or {})
                if "begin" in r:
                    close = re.sub(r"\\(\d)", lambda g: re.escape(m.group(int(g.group(1)))), r["end"])
                    stack.append((close, r.get("patterns", []), r))
                i = m.end()
            at += len(line) + 1
        return out

    def classes(self, text):
        """The website's class of each character."""
        return [s and SCOPES[s] for s in self.scopes(text)]


# ---------------------------------------------------------------------------------------------------------------
# the Vim syntax file
# ---------------------------------------------------------------------------------------------------------------

# the standard groups (`:help group-name`) that the website's classes are linked to
VIM_GROUPS = {"keyword": "Statement", "own": "StorageClass", "effect": "Exception", "aspect": "PreProc", "type": "Type", "function": "Function", "label": "Identifier",
              "constant": "Constant", "number": "Number", "string": "String", "comment": "Comment", "accept": "SpecialComment", "reject": "SpecialComment",
              "note": "SpecialComment", "operator": "Operator", "punctuation": "Delimiter"}


def group(c):
    return "fortis" + c.capitalize()


def vim():
    """The syntax file, in Vim's "very magic" patterns. The last of its matches that start at a place wins, so the plain ones are
    first."""
    long, short, delimiters = operators()
    out = ['" Vim syntax file for Fortis (.ft).',
           '" Generated by editors/build.py from the language\'s own tables: change them, then run python3 -I editors/build.py --write.', "",
           "if exists('b:current_syntax')", "  finish", "endif", "",
           '" the HTML of html blocks; its files change what a word is, and Fortis needs its own',
           "syntax include @fortisHtml syntax/html.vim", "unlet! b:current_syntax",
           '" the SQL of sqlite blocks (LR 16.3)',
           "syntax include @fortisSql syntax/sql.vim", "unlet! b:current_syntax", "syntax iskeyword @,48-57,_", "syntax case match", "syntax sync minlines=200", "",
           '" marks, then names by the characters beside them']

    def match(c, pattern):
        out.append(f"syntax match {group(c)} /\\v{pattern}/")

    def marks(chosen):
        return "|".join(re.sub(r"(\W)", r"\\\1", m) for m in chosen)
    variant = rf"{UPPER}%(\([^()]*\))?"
    match("punctuation", marks(delimiters))
    match("operator", marks(short))
    match("operator", marks(long))
    match("type", rf"<{UPPER}")
    match("constant", rf"(<{UPPER}\.)@<={UPPER}")
    match("constant", rf"%(^\s*|\| )@<={UPPER}\ze%(\([^()]*\))?%(\s*\|\s*{variant})*\s*%(if>.*)?\=\>")
    match("constant", rf"^\s*\zs{UPPER}\ze%(\([^()]*\))?\s*%(\/\/.*)?$")                                  # an enum's variant has its line to itself
    match("label", rf"<{LOWER}\ze\s*:")
    match("function", rf"<{LOWER}\ze\(")
    for p in reversed(numbers()):
        match("number", "<%(" + p.replace("(?:", "%(") + ")>")
    no_dot = r"(%(^|[^.])\.\s*)@<!"
    out += ["", '" keywords, where no `.` is before them: after one, they are names']
    for c, w in keywords().items():
        match(c, rf"{no_dot}<%({words(w)})>")
    for c, pattern in (("own", no_dot + r"(convert\s+)@<!<from%(\s+static)?>"), ("effect", no_dot + "<or>"), ("effect", r"(\S )@<=<fails>%(\s*[=.(:,?])@!"), ("effect", rf"(<forbids\s+)@<={LOWER}"),
                       ("keyword", r"<cleanup>\ze\s*\("), ("keyword", r"^\zsextend\ze\s+%(\u|[({]|dynamic>|fn>)"), ("keyword", r"<convert\s+%(from|to)>"), ("keyword", r"<examples>\ze\s*\{"), ("keyword", r"<matches\s+snapshot>"), ("effect", r"<coercion>\ze\s+func>"), ("keyword", r"<coerced\s+by>"), ("keyword", rf"^\s*\zskey\ze\s+{LOWER}\s*:"),
                       ("label", r"<payload>\ze\s*\{"), ("constant", rf"(<required:\s*)@<=%(success|failure)@!{LOWER}")):
        match(c, pattern)
    out += ["", '" what a declaration names']
    match("function", rf"(<func\s+)@<={ANY}")
    match("constant", rf"(<const\s+)@<={ANY}")
    match("name", rf"(<let\s+%(mut\s+)?)@<=%(mut>|present>)@!{LOWER}")
    match("aspect", rf"(<aspect\s+)@<={ANY}")
    match("aspect", rf"\@{ANY}")
    hole = r"syntax region {} matchgroup=fortisPunctuation start=/\$\{{{},}}{{/ end=/}}/ contained oneline contains=TOP"
    out += ["", '" strings, holes and fenced blocks; a tag marked `$$` has holes that begin so (LR 3.8)',
            r'syntax match fortisEscape /\\[\\"$ntr0]/ contained',     # LR 3.6's seven escapes (D-1911)
            hole.format("fortisHole", 1) + " containedin=htmlString,htmlTag,htmlValue",
            hole.format("fortisHoleMarked", 2),
            r"syntax region fortisBraces matchgroup=fortisPunctuation start=/{/ end=/}/ oneline contains=TOP",
            r'syntax region fortisString start=/"/ skip=/\\./ end=/"/ oneline contains=fortisEscape,fortisHole',
            r'syntax region fortisString start=/\<b"/ skip=/\\./ end=/"/ oneline contains=fortisEscape',
            'syntax region fortisString start=/"""/ end=/"""/',
            '" a regex block\'s pattern, as highlight.regex_ classes it; the last match that starts at a place wins',
            r"syntax match fortisRegexOperator /\v%([+*?]|\{\d+%(,\d*)?\})\??|\|/ contained",
            r"syntax match fortisRegexPunctuation /\v\(\?:|[()]/ contained",
            r"syntax match fortisRegexPunctuation /\v\(\?\<[A-Za-z_]\w*\>/ contained contains=fortisRegexLabel",
            r"syntax match fortisRegexLabel /\v%(\(\?\<)@<=[A-Za-z_]\w*/ contained",
            r"syntax match fortisRegexString /\v\[\^?\]?%(\\.|[^\]\\`])*\]?/ contained",
            r"syntax match fortisRegexConstant /\v\\%(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]*\}?|.)/ contained",
            r"syntax match fortisRegexKeyword /\v\\[AzbB]|[\^$]|\(\?[a-z]+\)/ contained",
            "syntax cluster fortisRegexItems contains=fortisRegexOperator,fortisRegexPunctuation,fortisRegexString,fortisRegexConstant,fortisRegexKeyword",
            *(rf"syntax region {name} matchgroup=fortisKeyword start=/\z(`\{{3,}}\){tag}{start}/ {end} keepend contains={inner}{more}"
              for name, word, more in (("fortisString", "[a-z_][A-Za-z0-9_]*", ""), ("fortisRegex", "regex", ",@fortisRegexItems"), ("fortisHtml", "html", ",@fortisHtml"),
                                       ("fortisSql", "sqlite", ",@fortisSql"))
              for tag, inner in ((word, "fortisHole"), (word + r"\$\{2,}", "fortisHoleMarked"))
              for start, end in ((r"\s*$", r"end=/^\s*\z1`\@!/"), (" ", r"end=/`\@1<!\z1`\@!/ oneline"))),
            "", '" comments, and the verdict of a documentation example',
            r"syntax match fortisComment /\/\/.*/ contains=@Spell"]
    for word, c in (("accept", "accept"), ("reject", "reject"), ("illustrative", "note")):
        match(c, rf"\/\/\s*{word}>.*")
    regex = (f"highlight default link fortisRegex{c.capitalize()} {group(c)}" for c in ("keyword", "constant", "string", "label", "punctuation", "operator"))
    out += ["", *(f"highlight default link {group(c)} {g}" for c, g in VIM_GROUPS.items()), *regex, "highlight default link fortisEscape SpecialChar", "",
            "let b:current_syntax = 'fortis'", ""]
    return "\n".join(out)


# ---------------------------------------------------------------------------------------------------------------
# the files
# ---------------------------------------------------------------------------------------------------------------

GENERATED = {GRAMMAR: lambda: json.dumps(grammar(), indent=1, ensure_ascii=False) + "\n", VIM: vim}


def stale():
    """The generated files that are not what their generator gives."""
    out = []
    for path, text in GENERATED.items():
        try:
            with open(os.path.join(ROOT, path), encoding="utf-8", newline="") as f:
                same = f.read().replace("\r\n", "\n") == text()
        except FileNotFoundError:
            same = False
        out += [] if same else [path]
    return out


def version():
    """The toolchain's version, which the extension is packed with."""
    with open(os.path.join(ROOT, "compiler", "Cargo.toml"), encoding="utf-8") as f:
        return re.search(r'^version = "([^"]+)"', f.read(), re.M).group(1)


def vsix_files():
    """{name in the package: bytes} of the extension: what its package.json's `files` names, and the repository's licence."""
    with open(os.path.join(VSCODE, "package.json"), encoding="utf-8") as f:
        package = json.load(f)
    package["version"] = version()
    out = {"extension/package.json": (json.dumps(package, indent=2, ensure_ascii=False) + "\n").encode("utf-8")}
    for name in package["files"]:
        with open(os.path.join(ROOT if name == "LICENSE" else VSCODE, *name.split("/")), "rb") as f:
            out["extension/" + name] = f.read()
    kinds = {"json": "application/json", "js": "application/javascript", "md": "text/markdown", "png": "image/png", "vsixmanifest": "text/xml"}
    out["[Content_Types].xml"] = ('<?xml version="1.0" encoding="utf-8"?>\n<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
                                  + "".join(f'<Default Extension=".{e}" ContentType="{t}"/>' for e, t in sorted(kinds.items()))
                                  + '<Override PartName="/extension/LICENSE" ContentType="text/plain"/></Types>\n').encode("utf-8")
    prop = lambda key, value: f'<Property Id="Microsoft.VisualStudio.{key}" Value="{escape(value, {chr(34): "&quot;"})}"/>'          # noqa: E731
    asset = lambda kind, path: f'<Asset Type="Microsoft.VisualStudio.{kind}" Path="extension/{path}" Addressable="true"/>'             # noqa: E731
    out["extension.vsixmanifest"] = f'''<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
<Metadata>
<Identity Language="en-US" Id="{package["name"]}" Version="{package["version"]}" Publisher="{package["publisher"]}"/>
<DisplayName>{escape(package["displayName"])}</DisplayName>
<Description xml:space="preserve">{escape(package["description"])}</Description>
<Categories>{escape(",".join(package["categories"]))}</Categories>
<License>extension/LICENSE</License>
<Properties>{prop("Code.Engine", package["engines"]["vscode"])}{prop("Code.ExtensionKind", "workspace")}</Properties>
</Metadata>
<Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
<Dependencies/>
<Assets>{asset("Code.Manifest", "package.json")}{asset("Services.Content.Details", "README.md")}{asset("Services.Content.License", "LICENSE")}</Assets>
</PackageManifest>
'''.encode("utf-8")
    return out


def vsix(path):
    """Write the extension to PATH."""
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    files = vsix_files()
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name in sorted(files, key=lambda n: (n.startswith("extension/"), n)):
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.compress_type, info.external_attr, info.create_system = zipfile.ZIP_DEFLATED, 0o644 << 16, 3
            z.writestr(info, files[name])
    return path


def main(argv):
    if argv[:1] == ["--vsix"] and len(argv) < 3:
        path = vsix(argv[1] if argv[1:] else os.path.join(ROOT, "build", "fortis.vsix"))
        print(f"editors: {os.path.relpath(path)}\ninstall it with: code --install-extension {os.path.relpath(path)}")
        return 0
    if argv == ["--write"]:
        for path, text in GENERATED.items():
            os.makedirs(os.path.dirname(os.path.join(ROOT, path)), exist_ok=True)
            with open(os.path.join(ROOT, path), "w", encoding="utf-8", newline="") as f:
                f.write(text())
            print(f"editors: wrote {path}")
        return 0
    if argv:
        print("usage: python3 -I editors/build.py [--write | --vsix [OUT]]", file=sys.stderr)
        return 2
    old = stale()
    for path in old:
        print(f"editors: {path} is not what editors/build.py generates: run python3 -I editors/build.py --write")
    print("editors: " + ("FAILED" if old else "OK"))
    return 1 if old else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
