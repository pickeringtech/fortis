"""`fortis doc`'s pages (P16, X-1411, for review): a package's reference documentation, in the documentation site's look and in
agent mode, from its documentation model (`fortisc doc --model`, LR 3.7).

  python3 -I conformance/tools/docpages.py MODEL.jsonl --out DIR [--json]

bin/fortis runs `fortisc doc DIR --model` and gives its records to `write`; this command renders a model that is already on
disk. The model is JSON lines: one `doc-package` record, one `doc-module` for each module, one `doc-entry` for each declaration
documented (its head, place, documentation text, summary, resolved references, attached examples, `implements` lines and
summary card), and the package's `E-DOC` records (the diagnostic schema). What a record does not carry is left out of the
page, never guessed.

The pages are the documentation site's (site.py): its Markdown renderer (`site.Page`), its Fortis highlighting, classed by the
reference lexer and grammar (highlight.py), its stylesheets and script (docs/site), its search and its link check. Written to
DIR:

  index.html           the package: its name, version and edition, its README.md as written, its modules with their summaries
                       (and layers, when project.yaml declares an architecture), its errors, and the authority its entries take
  MODULE.html          one page for each module, named by its module path: the module's documentation, then its entries in
                       four groups (Types, Functions, Constants, Aspects and contracts), each in source order, with the
                       members of a type under it. An entry is its head, its summary card, its documentation and its
                       examples, and ends with its file and line. A module in `src/errors.ft` is the package's Errors page
  agent.md             agent mode: for each module, its summary and one table with a row for each entry (docs/agent/library.md's form)
  model.jsonl          the model the pages were made from
  search.js            the search index, in site.js's form
  assets/              the site's stylesheets and scripts, and this package's own sheet, so the pages work offline

A code span that the model resolved to a documented entry links to it; one naming a parameter is shown in a parameter's
colour. A citation (`LR 7.3`), a rule ID and a diagnostic code link to the published documentation, as the site links them.
In documentation text a heading, a table, a block quote, a rule and HTML are shown as text (LR 3.7).
"""
from __future__ import annotations

import html
import importlib.util
import json
import os
import posixpath
import re
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
import highlight  # noqa: E402

# conformance/tools/site.py, the documentation site's renderer: by its file, since `site` is also Python's own module
_spec = importlib.util.spec_from_file_location("fortis_docsite_pages_of_a_package", os.path.join(HERE, "site.py"))
docsite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(docsite)

SITE = "https://fortis.picktech.co.uk"
# where the published documentation has each specification (site.address), and the page of the agent mode's code index
SPEC_URLS = {"LR": (SITE + "/docs/reference/language.html", "docs/Fortis_Language_Reference.md"),
             "Platform": (SITE + "/docs/reference/platform.html", "docs/Fortis_Platform_Specification.md")}
RULE_URLS = {"LANG": "LR", "PLAT": "Platform"}
CODES_URL = SITE + "/docs/agent/codes.html"
CODES_PAGE = os.path.join(ROOT, "docs", "agent", "codes.md")
ASSETS = ("shell.css", "style.css", "site.js", "theme.js")

# the groups of a module page, in order, by the kind of a top-level entry (LR 3.7; design 3.3)
GROUPS = (("Types", ("class", "enum", "error", "interface", "mixin", "type", "observation", "implement")),
          ("Functions", ("func",)),
          ("Constants", ("const",)),
          ("Aspects and contracts", ("aspect", "contract")))
TYPES = GROUPS[0][1]
# what an entry is called under its name, and a member beside its type's name
KIND_WORDS = {"func": "function", "const": "constant", "implement": "implementation", "conversion": "conversion"}


# ---------------------------------------------------------------------------------------------------------------
# the model (reference/schemas/doc.schema.json; conformance/doc/README.md)
# ---------------------------------------------------------------------------------------------------------------

class Model:
    """A documentation model: the package, its modules in order, each module's entries in source order, and the records."""

    def __init__(self, package, modules, entries, records, lines=()):
        self.package = package
        self.modules = modules
        self.entries = entries
        self.records = records
        self.lines = list(lines)
        pages = {m["module"]: m["page"] for m in modules}
        for e in entries:
            e["page"] = pages.get(e["module"]) or page_name(e["module"])
        self.by_module = {m["module"]: [e for e in entries if e["module"] == m["module"]] for m in modules}
        # each entry's address: its module's page, and its name there (`pilot.ledger.account.html#AccountName.parse`)
        self.urls = {e["declaration"]: f"{e['page']}#{e['anchor']}" for e in entries}

    @property
    def name(self):
        return self.package.get("name") or "package"

    @property
    def version(self):
        return str(self.package.get("version") or "")


def read_model(lines):
    """A Model from the lines `fortisc doc --model` printed: one `doc-package` record, the `doc-module` and `doc-entry`
    records, and the `E-DOC` records (diagnostic records, which have no `kind`). A line that is not JSON is an error of the
    model."""
    package, modules, entries, records, kept = {}, [], [], [], []
    for n, line in enumerate(lines, 1):
        if not line.strip():
            continue
        try:
            rec = json.loads(line)
        except ValueError as error:
            raise ValueError(f"line {n} of the model is not JSON: {error}") from None
        if not isinstance(rec, dict):
            raise ValueError(f"line {n} of the model is not a record")
        kept.append(line.rstrip("\r\n"))
        kind = rec.get("kind")
        if kind == "doc-package":
            package = rec
        elif kind == "doc-module":
            modules.append(module_of(rec))
        elif kind == "doc-entry":
            entries.append(entry_of(rec))
        elif "code" in rec and "severity" in rec:
            records.append(rec)
    named = {m["module"] for m in modules}
    for e in entries:                     # an entry whose module has no record of its own still has a page
        if e["module"] not in named:
            named.add(e["module"])
            modules.append(module_of({"module": e["module"], "file": e["path"]}))
    # a file as the package names it (`src/account.ft`), not as the command was given the package
    base = (package.get("path") or "").replace(os.sep, "/").rstrip("/")
    if base and base != "." and package.get("form") != "file":
        for x in modules + entries:
            if x["path"].replace(os.sep, "/").startswith(base + "/"):
                x["path"] = x["path"].replace(os.sep, "/")[len(base) + 1:]
    return Model(package, modules, entries, records, kept)


def doc_of(doc):
    """A `doc` object's text, summary and references, or empty ones for no documentation."""
    doc = doc or {}
    text = doc.get("text") or ""
    return text, doc.get("summary") or summary(text), list(doc.get("references") or [])


def module_of(rec):
    text, said, references = doc_of(rec.get("doc"))
    module = rec.get("module") or ""
    qualified = rec.get("qualified") or module
    return {"module": module, "qualified": qualified, "page": page_name(qualified), "path": rec.get("file") or "",
            "doc": text, "summary": said, "references": references, "layer": rec.get("layer")}


def entry_of(rec):
    """One entry, from a `doc-entry` record, with the fields the pages read."""
    name, owner, module = rec.get("name") or "", rec.get("member_of"), rec.get("module") or ""
    qualified = f"{owner}.{name}" if owner else name
    declaration = rec.get("declaration") or f"{module}.{qualified}"
    text, said, references = doc_of(rec.get("doc"))
    # the entry's name on its page: its declaration less its module (`AccountName.parse`)
    anchor = declaration[len(module) + 1:] if module and declaration.startswith(module + ".") else qualified
    return {"module": module, "name": name, "owner": owner, "qualified": qualified, "kind": rec.get("declaration_kind") or "func",
            "head": rec.get("head") or name, "aspects": list(rec.get("aspects") or []), "path": rec.get("file") or "",
            "line": rec.get("line") or 0, "column": rec.get("column") or 0, "generated": bool(rec.get("generated")),
            "public": rec.get("public", True) is not False, "doc": text, "summary": said, "references": references,
            "examples": [{"title": x.get("title", ""), "text": x.get("text", "")} for x in rec.get("examples") or [] if isinstance(x, dict)],
            "implements": [str(x) for x in rec.get("implements") or []], "card": rec.get("card"),
            "declaration": declaration, "anchor": anchor}


def summary(text):
    """The first sentence of documentation (LR 3.7): up to the first `. ` before a capital letter, or the end of its first
    paragraph. The model gives it; this is for a text it does not."""
    para = []
    for line in (text or "").split("\n"):
        if not line.strip():
            if para:
                break
            continue
        if line.lstrip().startswith("```"):
            break
        para.append(line.strip())
    joined = " ".join(para)
    # a `. ` inside a code span ends no sentence (`fortis run . Ada`; D-2840)
    code = False
    for i, c in enumerate(joined):
        if c == "`":
            code = not code
        elif c == "." and not code and joined[i + 1:i + 2] == " " and joined[i + 2:i + 3].isupper():
            return joined[:i + 1]
    return joined


def page_name(module):
    return f"{module}.html"


# ---------------------------------------------------------------------------------------------------------------
# a summary card's rows, for both modes (design 4.1)
# ---------------------------------------------------------------------------------------------------------------

def names(items):
    """Authorities or effects by name, an authority with the parameter or field that brings it: `Console (console)`."""
    return [x if isinstance(x, str) else f"{x.get('name', '')} ({x['via']})" if x.get("via") else str(x.get("name", "")) for x in items or []]


def card_rows(entry):
    """[(row, value)] of an entry's card: Authority, then Effects, Fails and Cost for a function, Cleanup for a class or enum,
    Code for an error, then Examples and Implements where it has them. A row with nothing to say says `none`; an entry
    without a card (a field, a constant, a variant) has no rows."""
    card = entry.get("card")
    if card is None:
        return []
    is_type = entry["kind"] in TYPES
    rows = [("Authority", ", ".join(names(card.get("authority"))) or "none")]
    if is_type:
        if card.get("cleanup") is not None:
            rows.append(("Cleanup", "destroying a value runs a cleanup" if card["cleanup"] else "none"))
        if card.get("error"):
            code, payload = card["error"].get("code"), card["error"].get("payload")
            rows.append(("Code", (f"`{code}`" if code else "none") + (f", payload `{payload}`" if payload else "")))
    else:
        # what the head already writes (`try`, `async`) is not repeated; the contracts and `pure` or `noalloc` are
        claims = [c for c in (card.get("claims") or []) if c not in ("try", "async")]
        effects = [e for e in names(card.get("effects")) if e not in ("alloc", "block", "suspend", "fail")]     # Cost and Fails say those
        rows.append(("Effects", ", ".join(dict.fromkeys(claims + effects)) or "none"))
        rows.append(("Fails", fails_text(card.get("fails"))))
        rows.append(("Cost", cost_text(card.get("cost"))))
    examples = [x["title"] for x in entry["examples"]] or [str(x) for x in card.get("examples") or []]
    if examples:
        rows.append(("Examples", ", ".join(f"“{t}”" for t in examples)))
    implements = entry["implements"] or [str(x) for x in card.get("implements") or []]
    if implements:
        rows.append(("Implements", ", ".join(implements)))
    return rows


def fails_text(fails):
    """The Fails row: `none` for a function that cannot fail; else its identities, whether the set is open, and, for a set
    closed in its module with no `fails` clause, that callers in other modules see it open (LR 8.4, X-805)."""
    if not fails or not fails.get("can_fail", True):
        return "none"
    identities = [str(i) for i in fails.get("identities") or []]
    shown = ", ".join(f"`{i}`" for i in identities)
    if fails.get("open"):
        return f"{shown}, and others: the set is open" if shown else "open: it can fail with failures no error declares"
    if not shown:
        return "none"
    if fails.get("callers_see_open", not fails.get("written")):
        return f"{shown}; callers in other modules see it open: write `fails {' or '.join(identities)}` to promise it"
    return shown


def cost_text(cost):
    if not cost:
        return "none"
    parts = [word for key, word in (("alloc", "allocates"), ("block", "blocks the thread"), ("suspend", "suspends")) if cost.get(key)]
    if cost.get("noalloc"):
        parts.append("`noalloc`")
    if cost.get("stated"):
        parts.append(f"{cost['stated']}, stated")
    return "; ".join(parts) or "none"


# ---------------------------------------------------------------------------------------------------------------
# documentation text
# ---------------------------------------------------------------------------------------------------------------

SPAN = re.compile(r"(`+)(?!`)(.+?)(?<!`)\1(?!`)")


def as_text(line):
    """A documentation line whose Markdown is not part of LR 3.7's subset, kept as text: a heading, a table row, a block
    quote, a rule or HTML is escaped at its start, so the renderer shows its characters."""
    s = line.lstrip()
    lead = line[:len(line) - len(s)]
    if re.match(r"(#{1,6}\s|#{1,6}$|>|\||<|(-{3,}|\*{3,}|_{3,})\s*$)", s):
        return f"{lead}\\{s}"
    return line


def span_links(model, references):
    """{span index: address} for each reference the model resolved to a documented entry (doc.references: `span` is the
    span's index among the text's code spans, fenced blocks left out), and the names of the parameters referred to."""
    links, params = {}, []
    for r in references:
        target = r.get("target") or {}
        if target.get("kind") == "declaration" and target.get("entry", True) and model.urls.get(target.get("declaration")):
            links[r.get("span")] = (r.get("text"), model.urls[target["declaration"]])
        elif target.get("kind") == "parameter" and r.get("text"):
            params.append(r["text"])
    return links, params


def prepared(text, links):
    """Documentation text ready for site.Page: outside fenced blocks, what the subset leaves out is text, and each code span
    that LINKS ({span index: (its text, address)}) resolves becomes a link to its entry. Spans are counted as the model
    counts them, in order, fenced blocks left out; a span is linked only if its text is the one the model read there."""
    out, fence, count = [], None, [0]
    for line in (text or "").split("\n"):
        opening = re.match(r"\s*(`{3,})", line)
        if fence:
            if line.strip().startswith(fence) and not line.strip().strip("`"):
                fence = None
            out.append(line)
            continue
        if opening:
            fence = opening.group(1)
            out.append(line)
            continue

        shown = as_text(line)

        def link(m):
            k = count[0]
            count[0] += 1
            said, url = links.get(k, (None, None))
            inside = shown[:m.start()].endswith("[")          # a span that is already a link's words stays as it is
            return f"[{m.group(0)}]({url})" if url and said == m.group(2) and not inside else m.group(0)
        out.append(SPAN.sub(link, shown))
    return out


class Linker:
    """site.Page's linker for a package's pages: an address in the pages stays as it is; a relative link out of them (a
    README's link to a file of the package) becomes its words; citations, rule IDs and codes link to the published
    documentation."""
    PLAIN = "#\x00plain"

    def __init__(self):
        self.sections = {}
        self.codes = None

    def href(self, page, target):
        if re.match(r"^[a-z]+:", target) or target.startswith("#"):
            return target
        path = target.partition("#")[0]
        return target if path.endswith(".html") and "/" not in path else self.PLAIN

    def section_anchor(self, doc, part):
        url, path = SPEC_URLS[doc]
        if doc not in self.sections:
            full = os.path.join(ROOT, path)
            self.sections[doc] = docsite.spec_sections(path) if os.path.exists(full) else {}
        sec = self.sections[doc].get(part)
        return f"{url}#{sec[2]}" if sec else url

    def autolink(self, page, text, keep):
        def cite(m):
            doc = m.group(1)
            if doc not in SPEC_URLS:
                return m.group(0)
            parts = re.split(r"(,\s*|\s+and\s+)", m.group(2))
            out = []
            for k, part in enumerate(parts):
                if k % 2:
                    out.append(part)
                    continue
                label = f"{doc} {part}" if k == 0 else part
                out.append(keep(f'<a class="cite" href="{html.escape(self.section_anchor(doc, part))}">{label}</a>'))
            return "".join(out)
        text = docsite.CITE.sub(cite, text)

        def rule(m):
            rid = m.group(1)
            doc = RULE_URLS.get(rid.split("-")[0])
            return keep(f'<a class="rule" href="{SPEC_URLS[doc][0]}#{rid}">{rid}</a>') if doc else rid
        return self.link_codes(page, docsite.RULE_ID.sub(rule, text), keep)

    def link_codes(self, page, text, keep):
        if self.codes is None:
            self.codes = set()
            if os.path.exists(CODES_PAGE):
                for line in open(CODES_PAGE, encoding="utf-8"):
                    m = re.match(r"^\|\s*`?(E-[A-Z]{2,4}-\d{3})`?\s*\|", line)
                    if m:
                        self.codes.add(m.group(1))
        return docsite.CODE_ID.sub(lambda m: keep(f'<a class="code" href="{CODES_URL}#{m.group(0)}">{m.group(0)}</a>')
                                   if m.group(0) in self.codes else m.group(0), text)


def rendered(text, page, linker, links=None, params=()):
    """Documentation text as HTML, by the site's renderer: its fenced blocks in the site's code blocks, the parameters PARAMS
    in a parameter's colour."""
    pg = docsite.Page(page, linker)
    body = pg.blocks(prepared(text, links or {}))
    body = re.sub(rf'<a href="{re.escape(html.escape(Linker.PLAIN))}">((?:[^<]|<(?!/a>))*)</a>', lambda m: m.group(1), body)

    def block(m):
        _, lang, code = pg.code_blocks[int(m.group(1))]
        return code_block(lang, code)
    body = re.sub(r"\x01CODE(\d+)\x01", block, body)
    if params:
        body = re.sub(r"<code>(" + "|".join(re.escape(p) for p in params) + r")</code>", r'<code class="param">\1</code>', body)
    return body


def code_block(lang, code, bar=None, verdict=""):
    """A block of code in the site's form (site.code_block), under a bar that says what it is."""
    inner = highlight.block(lang, code) if lang in ("fortis", "yaml", "json", "toml", "sql", "html", "sh", "console") else None
    if inner is None or highlight.plain(inner) != code:
        inner = html.escape(code, quote=False)
    label = bar or f"<span>{html.escape(docsite.LABELS.get(lang, lang))}</span>"
    said = f'<span class="verdict">{verdict}</span>' if verdict else ""
    kind = " accept" if verdict else ""
    return (f'<div class="code{kind}" data-lang="{html.escape(lang or "text")}"><p class="code-bar">{label}{said}<button class="take" type="button">Copy</button></p>'
            f"<pre><code>{inner}</code></pre></div>")


# ---------------------------------------------------------------------------------------------------------------
# the pages
# ---------------------------------------------------------------------------------------------------------------

# the package's own sheet: the card, a parameter's colour, an entry's place; in the site's colours
PACKAGE_CSS = """/* fortis doc's sheet for a package's pages (conformance/tools/docpages.py), after the documentation site's own. */
.text code.param { color: var(--t-label); font-style: italic; }
.text .entry { margin-block: 28px 36px; }
.text .entry .entry { margin-block: 20px 24px; padding-left: 18px; border-left: 2px solid var(--rule); }
.text .entry > :is(h3, h4) { margin-bottom: 6px; }
.text .entry > :is(h3, h4) small { margin-left: 10px; color: var(--muted); font: 500 15px/1.4 var(--body); }
.text .card { margin: 12px 0 14px; }
.text .card th { width: 9em; text-align: left; font-weight: 600; color: var(--muted); }
.text .summaries td:first-child { white-space: nowrap; }
"""


class Shell(docsite.Shell):
    """What is around a package's page: the site's own shell, with the package's name and version in the header."""
    styles = ("shell.css", "style.css", "package.css")

    def __init__(self, package, version, toolchain=""):
        self.package, self.version, self.toolchain = package, version, toolchain

    def head(self, page, title, root, assets):
        sheets = "\n".join(f'<link rel="stylesheet" href="{root}/{assets[s]}">' for s in self.styles)
        return (f'<!doctype html>\n<html lang="en">\n<head>\n<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">\n'
                f"<title>{html.escape(title)} | {html.escape(self.package)} {html.escape(self.version)}</title>\n{self.early(root, assets)}{sheets}\n</head>")

    def header(self, root):
        find = docsite.FIND.replace("Search the documentation", "Search this package").replace("Search the docs", "Search the package")
        return (f'<a class="skip" href="#main">Skip to content</a>\n<header class="bar" id="top"><div class="wrap"><a class="brand" href="{root}/index.html">{html.escape(self.package)}</a>'
                f'<nav aria-label="Main"><a class="docs-link keep" href="{root}/index.html" aria-current="page">{html.escape(self.version) or "Docs"}</a></nav>{find}'
                '<label class="theme"><span>Theme</span><select id="theme" aria-label="Colour theme"><option value="system">System</option><option value="light">Light</option>'
                '<option value="dark">Dark</option></select></label></div></header>')

    def footer(self, root, assets):
        made = f" with Fortis {html.escape(self.toolchain)}" if self.toolchain else ""
        return (f'<footer class="foot"><div class="wrap"><p>The documentation of {html.escape(self.package)} {html.escape(self.version)}, made by <code>fortis doc</code>{made}.</p></div></footer>\n'
                '<p class="sr-only" id="said" role="status" aria-live="polite"></p>\n' + "\n".join(f'<script src="{root}/{assets[s]}"></script>' for s in self.scripts))


def wrapped(shell, title, body, assets, kind):
    return (f'{shell.head(None, title, ".", assets)}\n<body class="docs {kind}" data-root="." data-search="{assets["search.js"]}">\n{shell.header(".")}\n'
            f"{body}\n{shell.footer('.', assets)}\n</body>\n</html>\n")


def is_errors(module):
    """Whether a module is the package's errors module: the file `src/errors.ft`, where a package keeps its exported errors."""
    return posixpath.normpath((module.get("path") or "").replace(os.sep, "/")).endswith("src/errors.ft")


def title_of(module):
    return "Errors" if is_errors(module) else module["qualified"]


def ordered_modules(model):
    """The modules as the package's pages list them: the errors module first, then the rest in module path order."""
    return sorted(model.modules, key=lambda m: (not is_errors(m), m["qualified"]))


def side(model, here):
    """The list of pages: the package and its agent-mode file, then the modules."""
    sets = (f'<a href="index.html"{" aria-current=true" if here == "index.html" else ""}>Package</a>'
            '<a href="agent.md">For agents</a>')
    items = "".join(f'<li><a href="{m["page"]}"{" aria-current=page" if m["page"] == here else ""}>{html.escape(title_of(m))}</a></li>'
                    for m in ordered_modules(model))
    return f'<div class="sets">{sets}</div><details class="group" open><summary>Modules{docsite.DOWN}</summary><ul>{items}</ul></details>'


def layout(model, here, title, crumbs, article, toc, turn=""):
    fold = f'<details class="fold"><summary>On this page{docsite.DOWN}</summary>{toc}</details>' if toc else ""
    article = re.sub(r"</h1>", lambda m: m.group() + fold, article, count=1)
    crumb = "".join(f"<li>{c}</li>" for c in crumbs)
    return f"""<div class="wrap layout">
<nav class="side" id="docs-chapters" aria-label="Package">{side(model, here)}</nav>
<main id="main" tabindex="-1">
<div class="above"><nav aria-label="Breadcrumb"><ol class="crumbs">{crumb}</ol></nav><a class="counterpart" href="agent.md">For agents: agent.md</a></div>
<article class="text">
{article}
</article>
{turn}
<p class="built">Made by <code>fortis doc</code> from {html.escape(model.name)} {html.escape(model.version)}.</p>
</main>
<aside class="toc">{f'<nav aria-labelledby="on-this-page"><p id="on-this-page">On this page</p>{toc}</nav>' if toc else ''}</aside>
</div>"""


def contents(groups):
    """"On this page": each group, with its entries under it."""
    if not groups:
        return ""
    out = []
    for gid, label, entries in groups:
        inner = "".join(f'<li><a href="#{html.escape(e["anchor"])}"><code>{html.escape(e["qualified"])}</code></a></li>' for e in entries)
        out.append(f'<li><a href="#{gid}">{html.escape(label)}</a>' + (f"<ol>{inner}</ol>" if inner else "") + "</li>")
    return "<ol>" + "".join(out) + "</ol>"


def entry_html(model, entry, members, linker, level=3):
    """One entry: its heading, head, card, documentation, examples and place, then its members."""
    e = entry
    what = KIND_WORDS.get(e["kind"], e["kind"]) if not e["owner"] else f"{member_word(e)} of {e['owner']}"
    flags = " · generated" if e["generated"] else ""
    head = "\n".join(e["aspects"] + [e["head"]])
    out = [f'<section class="entry" id="{html.escape(e["anchor"])}">',
           f'<h{level}><code>{html.escape(e["name"])}</code><small>{html.escape(what)}{flags}</small></h{level}>',
           code_block("fortis", head, bar=f"<b>{html.escape(e['path'])}:{e['line']}</b>")]
    rows = card_rows(e)
    if rows:
        cells = "".join(f'<tr><th scope="row">{name}</th><td>{docsite.Page("card", linker).inline(value)}</td></tr>' for name, value in rows)
        out.append(f'<div class="table card"><table><caption class="sr-only">Summary card</caption><tbody>{cells}</tbody></table></div>')
    if e["doc"]:
        links, params = span_links(model, e["references"])
        out.append(rendered(e["doc"], e["page"], linker, links, params))
    for x in e["examples"]:
        if x["text"]:
            out.append(code_block("fortis", x["text"], bar=f"<span>Example: {html.escape(x['title'])}</span>", verdict="Checked, and run by fortis test"))
    for m in members:
        out.append(entry_html(model, m, [], linker, level + 1))
    out.append("</section>")
    return "\n".join(out)


def member_word(e):
    if e["kind"] in ("method", "func"):
        return "method" if re.search(r"\(\s*(?:(?:editable|owned|mut|copy)\s+)*self\b", e["head"]) else "associated function"
    return KIND_WORDS.get(e["kind"], e["kind"])


def module_html(model, module, linker, before, after):
    entries = model.by_module.get(module["module"], [])
    tops = [e for e in entries if not e["owner"]]
    owners = {e["qualified"] for e in tops}
    members = {}
    for e in entries:
        if e["owner"]:
            members.setdefault(e["owner"] if e["owner"] in owners else None, []).append(e)
    groups, parts = [], []
    for label, kinds in GROUPS + (("Other", None),):
        here = [e for e in tops if (e["kind"] in kinds if kinds else all(e["kind"] not in k for _, k in GROUPS))]
        if label == "Types":
            here += members.get(None, [])          # a member whose type is not documented is listed with the types
        if not here:
            continue
        if label == "Types" and is_errors(module) and all(e["kind"] == "error" for e in here):
            label = "Errors"
        gid = docsite.slugify(label)
        groups.append((gid, label, here))
        parts.append(f'<h2 id="{gid}">{label}<a class="anchor" href="#{gid}" aria-label="link">#</a></h2>')
        parts += [entry_html(model, e, members.get(e["qualified"], []) if e["owner"] is None else [], linker) for e in here]
    title = title_of(module)
    sub = f'<p class="lead"><code>{html.escape(module["qualified"])}</code>, in <code>{html.escape(module["path"])}</code></p>'
    links, _ = span_links(model, module["references"])
    doc = rendered(module["doc"], module["page"], linker, links) if module["doc"] else ""
    if not entries:
        parts.append("<p>This module documents no declaration.</p>")
    article = f"<h1>{html.escape(title) if is_errors(module) else '<code>' + html.escape(title) + '</code>'}</h1>\n{sub}\n{doc}\n" + "\n".join(parts)
    turn = "".join(f'<a class="{side_}" href="{t["page"]}"><small>{word}</small>{html.escape(title_of(t))}</a>'
                   for side_, word, t in (("prev", "Previous", before), ("next", "Next", after)) if t)
    crumbs = [f'<a href="index.html">{html.escape(model.name)}</a>', f'<span aria-current="page">{html.escape(title)}</span>']
    return layout(model, module["page"], title, crumbs, article, contents(groups),
                  f'<nav class="turn" aria-label="Next and previous module">{turn}</nav>' if turn else "")


def package_html(model, linker):
    pkg = model.package
    form = pkg.get("form") or "application"
    facts = [("Version", model.version or "none"), ("Edition", str(pkg.get("edition") or 1)),
             ("Kind", {"library": "library: its API is the exported declarations of the modules its manifest exports",
                       "file": "one file in no package"}.get(form, "application: the exported declarations of every module"))]
    authority = sorted({a.split(" (")[0] for e in model.entries if e["card"] for a in names(e["card"].get("authority"))})
    facts.append(("Authority", ", ".join(authority) or "none"))
    rows = "".join(f'<tr><th scope="row">{k}</th><td>{html.escape(v)}</td></tr>' for k, v in facts)
    parts = [f"<h1>{html.escape(model.name)}</h1>", f'<div class="table card"><table><tbody>{rows}</tbody></table></div>']
    readme = pkg.get("readme")
    if readme:
        parts.append(rendered(re.sub(r"\A#[^\n]*\n", "", readme), "index.html", linker))
    layered = any(m.get("layer") for m in model.modules)
    head = "<th>Module</th>" + ("<th>Layer</th>" if layered else "") + "<th>What it is</th>"
    body = "".join(f'<tr><td><a href="{m["page"]}"><code>{html.escape(m["qualified"])}</code></a></td>'
                   + (f"<td>{html.escape(m.get('layer') or '')}</td>" if layered else "")
                   + f'<td>{docsite.Page("index.html", linker).inline(m["summary"] or "")}</td></tr>' for m in ordered_modules(model))
    parts.append(f'<h2 id="modules">Modules<a class="anchor" href="#modules" aria-label="link">#</a></h2>'
                 f'<div class="table summaries"><table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></div>')
    errors = [e for e in model.entries if e["kind"] == "error"]
    if errors:
        body = "".join(f'<tr><td><a href="{model.urls[e["declaration"]]}"><code>{html.escape(e["qualified"])}</code></a></td>'
                       f'<td>{"<code>" + html.escape(str(error_code(e))) + "</code>" if error_code(e) else ""}</td>'
                       f'<td>{docsite.Page("index.html", linker).inline(e["summary"] or "")}</td></tr>' for e in errors)
        parts.append(f'<h2 id="errors">Errors<a class="anchor" href="#errors" aria-label="link">#</a></h2>'
                     f'<div class="table summaries"><table><thead><tr><th>Error</th><th>Code</th><th>What it means</th></tr></thead><tbody>{body}</tbody></table></div>')
    toc = "<ol><li><a href=\"#modules\">Modules</a></li>" + ("<li><a href=\"#errors\">Errors</a></li>" if errors else "") + "</ol>"
    return layout(model, "index.html", model.name, [f'<span aria-current="page">{html.escape(model.name)}</span>'], "\n".join(parts), toc)


def words(text):
    """Text as the search reads it: its words, without Markdown's marks."""
    return re.sub(r"\s+", " ", re.sub(r"[`*#>|]|\]\([^)]*\)|\[", " ", text or "")).strip()[:4000]


def error_code(entry):
    return ((entry.get("card") or {}).get("error") or {}).get("code")


def search_index(model):
    """site.js's search entries: the package, each module and each entry."""
    out = [{"u": "index.html", "p": model.name, "h": model.name, "m": "home", "x": words(model.package.get("readme") or model.name)}]
    for m in model.modules:
        out.append({"u": m["page"], "p": title_of(m), "h": title_of(m), "m": "spec", "x": words(f"{m['qualified']} {m['doc']}")})
    for e in model.entries:
        out.append({"u": model.urls[e["declaration"]], "p": e["page"][:-5], "h": e["qualified"], "m": "spec", "x": words(f"{e['head']} {e['doc']}")})
    return out


# ---------------------------------------------------------------------------------------------------------------
# agent mode (docs/agent/library.md's form; design 3.4)
# ---------------------------------------------------------------------------------------------------------------

def cell(text):
    return re.sub(r"\s+", " ", (text or "").replace("|", "\\|")).strip()


def qualified_head(e):
    """An entry's head as a row names it: a member's name with its type's (`AccountName.parse`)."""
    if not e["owner"]:
        return e["head"]
    return re.sub(rf"\b{re.escape(e['name'])}\b", f"{e['owner']}.{e['name']}", e["head"], count=1)


def agent_fails(fails):
    if not fails:
        return "none"
    shown = [i if isinstance(i, str) else i.get("name", "") for i in fails.get("identities") or []]
    return ", ".join(shown + (["open"] if fails.get("open") else [])) or "none"


def agent_cost(cost):
    cost = cost or {}
    parts = [key for key in ("alloc", "block", "suspend", "noalloc") if cost.get(key)]
    return ", ".join(parts + ([f"{cost['stated']} stated"] if cost.get("stated") else [])) or "none"


def agent_md(model):
    """The package in agent mode: one table for each module, a row for each entry."""
    pkg = model.package
    out = [f"# `{model.name}` {model.version}".rstrip(), "",
           f"*Agent mode. Made by `fortis doc` from the package `{model.name}`"
           + (f" {model.version}" if model.version else "") + ", its declarations, their documentation comments and their attached "
           "`examples` (LR 3.7, 14); do not edit. The same facts, every field, are in `model.jsonl`; the human mode is `index.html`.*", ""]
    out += ["Each row is a documented declaration: its head; the authority it takes (LR 11.6); its effects, with the claims it writes "
            "(LR 11.1); the failures that can leave it, `open` when others can (LR 8.1, 10.3); its cost (`alloc`, `block`, `suspend`, "
            "and a complexity its comment states, marked `stated`); and its contract, the whole comment, with its examples named. "
            "Read an example with `fortis view --symbol NAME`.", ""]
    if pkg.get("readme"):
        out += [summary(re.sub(r"\A#[^\n]*\n", "", pkg["readme"])), ""]
    for m in ordered_modules(model):
        out += [f"## `{m['qualified']}`" + (" (errors)" if is_errors(m) else ""), ""]
        if m["summary"]:
            out += [m["summary"], ""]
        entries = model.by_module.get(m["module"], [])
        if not entries:
            out += ["No declaration is documented.", ""]
            continue
        out += ["| Declaration | Authority | Effects | Fails | Cost | Contract |", "|---|---|---|---|---|---|"]
        for e in entries:
            rows = dict(card_rows(e))
            contract = cell(e["doc"])
            if e["examples"]:
                contract = (contract + " " if contract else "") + "Examples: " + ", ".join(f"“{x['title']}”" for x in e["examples"]) + "."
            if e["generated"]:
                contract = ("Generated. " + contract).strip()
            # a row with nothing to say says `none`, so an absent fact never looks like a missing one; failures and cost in
            # their short forms (`BadAccountName, open`; `alloc, block`), as docs/agent/library.md writes effects
            card = e["card"] or {}
            effects = rows.get("Effects") or rows.get("Cleanup") or "none"
            fails = rows.get("Code") or (agent_fails(card.get("fails")) if "Fails" in rows else "none")
            cost = agent_cost(card.get("cost")) if "Cost" in rows else "none"
            out.append(f"| `{cell(' '.join(e['aspects'] + [qualified_head(e)]))}` | {cell(rows.get('Authority', 'none'))} | {cell(effects)} | "
                       f"{cell(fails)} | {cell(cost)} | {contract} |")
        out.append("")
    return "\n".join(out).rstrip("\n") + "\n"


# ---------------------------------------------------------------------------------------------------------------
# writing and checking
# ---------------------------------------------------------------------------------------------------------------

def pages(model, toolchain=""):
    """{file name: text} of every file of the pages but the copied assets."""
    linker = Linker()
    files = {}
    mods = ordered_modules(model)
    for k, m in enumerate(mods):
        before, after = mods[k - 1] if k else None, mods[k + 1] if k + 1 < len(mods) else None
        files[m["page"]] = ("spec", title_of(m), module_html(model, m, linker, before, after))
    files["index.html"] = ("home", model.name, package_html(model, linker))
    assets = {f: f"assets/{f}" for f in (*ASSETS, "package.css")}
    assets["search.js"] = "search.js"
    shell = Shell(model.name, model.version, toolchain)
    out = {name: wrapped(shell, title, body, assets, f"mode-{kind}") for name, (kind, title, body) in files.items()}
    out["agent.md"] = agent_md(model)
    out["model.jsonl"] = "\n".join(model.lines) + ("\n" if model.lines else "")
    out["search.js"] = "window.FORTIS_SEARCH = " + json.dumps(search_index(model), separators=(",", ":"), ensure_ascii=False) + ";\n"
    out["assets/package.css"] = PACKAGE_CSS
    return out


def write(model, out_dir, toolchain=""):
    """Write the pages to OUT_DIR, replacing it whole: they are written beside it and renamed into place, so a run that fails
    leaves the last pages as they were. The number of HTML pages written."""
    out_dir = os.path.abspath(out_dir)
    parent = os.path.dirname(out_dir)
    os.makedirs(parent, exist_ok=True)
    fresh, stale = f"{out_dir}.new-{os.getpid()}", f"{out_dir}.old-{os.getpid()}"
    for d in (fresh, stale):
        if os.path.exists(d):
            shutil.rmtree(d)
    try:
        os.makedirs(os.path.join(fresh, "assets"))
        files = pages(model, toolchain)
        for name, text in files.items():
            with open(os.path.join(fresh, *name.split("/")), "w", encoding="utf-8", newline="") as f:
                f.write(text)
        for name in ASSETS:
            shutil.copyfile(os.path.join(docsite.ASSETS, name), os.path.join(fresh, "assets", name))
        if os.path.exists(out_dir):
            os.rename(out_dir, stale)
        os.rename(fresh, out_dir)
    finally:
        for d in (fresh, stale):
            if os.path.exists(d):
                shutil.rmtree(d, ignore_errors=True)
    return sum(1 for n in files if n.endswith(".html"))


def check(out_dir):
    """[(page, href, problem)] for every link and asset of the pages that does not resolve: the site's own link check, with
    links out of the package (an author's, or the published documentation) allowed."""
    problems, n = docsite.check_links(out_dir)
    return [p for p in problems if p[2] != "external link"], n


def main(argv):
    if not argv or argv[0].startswith("--") or "--out" not in argv or argv.index("--out") + 1 >= len(argv):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    out_dir = argv[argv.index("--out") + 1]
    with open(argv[0], encoding="utf-8") as f:
        model = read_model(f.read().split("\n"))
    count = write(model, out_dir)
    problems, n = check(out_dir)
    for page, href, why in problems:
        print(f"FAIL {page}: {href}: {why}")
    print(f"docpages: {count} pages and agent.md for {model.name}; {n} links checked, {len(problems)} broken ({os.path.join(out_dir, 'index.html')})")
    if "--json" in argv:
        print(json.dumps({"kind": "doc-pages", "pages": count, "links": n, "broken": [{"page": p, "href": h, "problem": w} for p, h, w in problems]},
                         separators=(",", ":")))
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
