"""DEL-49 criterion 4: the documentation website, built offline from the repository, with search over both modes and
every link checked (PROG-AGT-07).

  python3 -I conformance/tools/site.py [--out DIR] [--json]

The site is built from the same Markdown the repository holds, with nothing fetched and no third-party package:

- pages: `README.md`, the human mode (`docs/guide`), the agent mode (`docs/agent` and the `fortis-code` skill), and
  the specification (`docs/Fortis_*.md`), each rendered to HTML at the address `address` gives it: `guide/tour.html`,
  `agent/codes.html`, `reference/language.html`. A link in a source names a file of the repository, and becomes a link to
  that file's address;
- Fortis code is highlighted from the language's own lexer and grammar (highlight.py), held token by token to what the
  production lexer says (`fortisc view --json`, Programme 9.2); YAML, shell, JSON, TOML, SQL and HTML blocks, and code in
  prose that can only be Fortis, are highlighted too. Every block's text is the source's, whatever its markup;
- citations become links: `LR 7.3` to the Language Reference heading, `LANG-07-05`, `PROG-…` and `PLAT-…` to the
  rule's table row, a diagnostic code to its entry in the guide's error pages or, in the agent mode, to its row in the
  code index; each chapter links to the chapter of the other mode that covers the same Language Reference section, and
  the error pages and the code index link to each other;
- search: `search.js` holds every section of every page, searched in the browser (both modes and the
  specification, each result labelled with its mode);
- a repository file that a page links to (a tool, a schema, a directory) is copied, or listed, into the site, so
  the link resolves offline.

After writing, every `href` and `src` of every generated page is resolved, including its `#anchor`; an external
link fails the check. The site goes to `build/site/` (open `build/site/index.html`); `--json` writes the build
log to `build/site.json`. The pages' assets are `docs/site/style.css` (how a page is laid out, and the syntax colours),
`site.js` (the contents that follow the reader, search, copying, the chapters on a phone) and, in this offline site,
`shell.css` and `theme.js`, which stand for what the website gives every page: a page's head, header and footer come from
SHELL, and website/build.py puts its own there. A page reads and works without a script.
"""
from __future__ import annotations

import hashlib
import html
import json
import os
import posixpath
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
from cite_check import SPECS, CITE, doc_pages, present_specs, spec_sections  # noqa: E402
import planning  # noqa: E402
from extract import closing_fence  # noqa: E402
from docset_check import TUTORIALS  # noqa: E402
import highlight  # noqa: E402
import hostcmd  # noqa: E402

FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))   # fortisc.exe on Windows
ASSETS = os.path.join(ROOT, "docs", "site")
SPEC_PAGES = ["docs/Fortis_Specification.md", "docs/Fortis_Language_Reference.md", "docs/Fortis_Platform_Specification.md",
              planning.PROGRAMME]
RULE_ID = re.compile(r"\b(LANG-\d\d-\d\d|PROG-[A-Z]{3}-\d\d|PLAT-\d\d-\d\d)\b")
CODE_ID = re.compile(r"\bE-[A-Z]{2,4}-\d{3}\b")
CODE_INDEX = "docs/agent/codes.md"                                        # the agent mode's: a table row for each code
ERROR_INDEX = "docs/guide/errors.md"                                      # the guide's, whose entries are in ERROR_PAGE
ERROR_PAGE = re.compile(r"docs/guide/errors-[a-z-]+\.md")
ENTRY = re.compile(r"^## (E-[A-Z]{2,4}-\d{3}): ")


# the specification's addresses: the files' names say what the repository calls them
SPEC_ADDRESS = {"docs/Fortis_Specification": "reference/specification", "docs/Fortis_Language_Reference": "reference/language",
                "docs/Fortis_Platform_Specification": "reference/platform", planning.PROGRAMME[:-3]: "reference/programme"}


def address(path):
    """Where the site has a file of the repository, or a page of it (`docs/guide/tour.html` for `docs/guide/tour.md`), from the
    site's root. The documentation's folders are at the root, and a mode's README is its folder's index."""
    stem, kind = posixpath.splitext(path)
    if stem in SPEC_ADDRESS:
        return SPEC_ADDRESS[stem] + kind
    if path.startswith(("docs/guide/", "docs/agent/", "docs/releases/")):
        return posixpath.dirname(path)[5:] + "/index.html" if path.endswith("/README.html") else path[5:]
    return path


def mode_of(page):
    if page.startswith("docs/guide/"):
        return "human"
    if page.startswith("docs/agent/") or page.startswith("skills/"):
        return "agent"
    if page in SPEC_PAGES:
        return "spec"
    return "release" if page.startswith("docs/releases/") else "home"


def pages():
    """The documentation set (the same recursive inventory the citation and example checks use) and the
    specification."""
    return doc_pages() + [p for p in SPEC_PAGES if os.path.exists(os.path.join(ROOT, p))]


def error_entries(page_set):
    """{code: page} for every entry of the guide's error pages: a `## CODE: title` heading outside a fenced block."""
    out = {}
    for page in sorted(p for p in page_set if ERROR_PAGE.fullmatch(p)):
        fence = None
        with open(os.path.join(ROOT, page), encoding="utf-8") as fh:
            lines = fh.read().split("\n")
        for l in lines:
            opening = re.match(r"\s*(`{3,})", l)
            if fence:
                fence = None if closing_fence(l, fence) else fence
            elif opening:
                fence = opening.group(1)
            elif ENTRY.match(l):
                out.setdefault(ENTRY.match(l).group(1), page)
    return out


def strip_comments(text):
    """The text with its HTML comments removed outside fenced blocks: only the comment goes, so prose before `<!--`
    or after `-->` on the same line is rendered (and was checked by cite_check, which reads it the same way). A line
    that held only a comment becomes blank."""
    out, fence, in_comment = [], None, False
    for l in text.split("\n"):
        s = l.strip()
        if fence:
            if closing_fence(s, fence):
                fence = None
            out.append(l)
            continue
        if in_comment:
            if "-->" not in l:
                out.append("")
                continue
            l, in_comment = l.split("-->", 1)[1], False
        had = "<!--" in l
        l = re.sub(r"<!--.*?-->", "", l)
        if "<!--" in l:
            l, in_comment = l.split("<!--", 1)[0], True
        if had and not l.strip():
            l = ""
        m = re.match(r"^\s*(`{3,})", l)
        if m:
            fence = m.group(1)
        out.append(l)
    return "\n".join(out)


def slugify(text):
    t = re.sub(r"<[^>]+>", "", text)
    t = html.unescape(t).strip().lower()
    t = re.sub(r"[^\w\- ]", "", t)
    return t.replace(" ", "-")


# ---------------------------------------------------------------------------------------------------------------
# Markdown (the subset the repository's documents use: headings, paragraphs, lists, tables, fenced code,
# block quotes, rules, comments, code spans, links, emphasis)
# ---------------------------------------------------------------------------------------------------------------

class Page:
    def __init__(self, path, linker):
        self.path = path
        self.linker = linker
        self.ids = {}
        self.headings = []        # (level, text, id)
        self.code_blocks = []     # (index, lang, text)
        self.links = []

    def anchor(self, text):
        base = slugify(text)
        n = self.ids.get(base, 0)
        self.ids[base] = n + 1
        return base if n == 0 else f"{base}-{n}"

    # -- inline ---------------------------------------------------------------------------------------------------
    def inline(self, text, autolink=True):
        slots = []

        def keep(s):
            slots.append(s)
            return f"\x00{len(slots) - 1}\x00"

        def code(m):
            body = m.group(2)
            if body.startswith(" ") and body.endswith(" ") and body.strip():
                body = body[1:-1]
            shown = body.replace(chr(92) + '|', '|')
            whole = ' class="w"' if len(shown) < 28 and "-" in shown and " " not in shown else ""       # `--format` is not broken at its hyphens
            span = f"<code{whole}>{highlight.inline(shown) or html.escape(shown, quote=False)}</code>"
            # a code span that is exactly a rule ID or a diagnostic code links like the bare form
            if autolink and (RULE_ID.fullmatch(body) or CODE_ID.fullmatch(body)):
                inner = []
                self.linker.autolink(self.path, html.escape(body), lambda s: inner.append(s) or "")
                if inner:
                    return keep(re.sub(r">([^<]+)</a>$", lambda mm: ">" + span + "</a>", inner[0]))
            return keep(span)

        text = re.sub(r"(`+)(.+?)(?<!`)\1(?!`)", code, text)
        text = re.sub(r"\\([\\`*_\[\]()#+\-.!|<>{}])", lambda m: keep(html.escape(m.group(1))), text)

        def link(m):
            label, target = m.group(1), m.group(2)
            href = self.linker.href(self.path, target)
            self.links.append(target)
            # the label may hold this call's placeholders (a code span): they are restored with the rest below
            label = html.escape(label, quote=False)
            label = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", label)
            return keep(f'<a href="{html.escape(href)}">{label}</a>')

        text = re.sub(r"\[([^\]]+)\]\(([^)\s]+)\)", link, text)
        text = html.escape(text, quote=False)
        if autolink:
            text = self.linker.autolink(self.path, text, keep)
        text = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", text)
        text = re.sub(r"(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])", r"<em>\1</em>", text)
        text = re.sub(r"(?<![\w])_(?!\s)(.+?)(?<!\s)_(?![\w])", r"<em>\1</em>", text)
        for _ in range(3):
            text = re.sub(r"\x00(\d+)\x00", lambda m: slots[int(m.group(1))], text)
        return text

    # -- blocks ---------------------------------------------------------------------------------------------------
    def render(self, text):
        return self.blocks(strip_comments(text).split("\n"))

    def blocks(self, lines):
        out, i, n = [], 0, len(lines)
        while i < n:
            line = lines[i]
            s = line.strip()
            fm = re.match(r"^(\s*)(`{3,})([\w-]*)\s*$", line)
            if fm:
                tick, lang = fm.group(2), fm.group(3)
                j = i + 1
                while j < n and not closing_fence(lines[j], tick):
                    j += 1
                body = "\n".join(l[len(fm.group(1)):] if l.startswith(fm.group(1)) else l for l in lines[i + 1:j])
                idx = len(self.code_blocks)
                self.code_blocks.append((idx, lang, body))
                out.append(f"\x01CODE{idx}\x01")
                i = j + 1
                continue
            if not s:
                i += 1
                continue
            if s.startswith("<!--"):
                while i < n and "-->" not in lines[i]:
                    i += 1
                i += 1
                continue
            hm = re.match(r"^(#{1,6})\s+(.*?)\s*#*\s*$", s)
            if hm:
                level, title = len(hm.group(1)), hm.group(2)
                rendered = self.inline(title, autolink=False)
                hid = self.anchor(rendered)
                entry = ENTRY.match(s) if ERROR_PAGE.fullmatch(self.path) else None
                if entry and entry.group(1) not in self.ids:
                    # an entry's address is its code, `errors-ownership.html#E-OWN-001`; the heading's own anchor stays
                    rendered = f'<span id="{hid}"></span>{rendered}'
                    hid = entry.group(1)
                    self.ids[hid] = 1
                self.headings.append((level, re.sub(r"<[^>]+>", "", rendered), hid))
                out.append(f'<h{level} id="{hid}">{rendered}<a class="anchor" href="#{hid}" aria-label="link">#</a></h{level}>')
                i += 1
                continue
            if re.fullmatch(r"(-{3,}|\*{3,}|_{3,})", s):
                out.append("<hr>")
                i += 1
                continue
            if s.startswith("|") and i + 1 < n and re.fullmatch(r"\|?[\s:|-]+\|?", lines[i + 1].strip()) and "-" in lines[i + 1]:
                rows = []
                j = i
                while j < n and lines[j].strip().startswith("|"):
                    if j != i + 1:
                        rows.append(self.cells(lines[j].strip()))
                    j += 1
                out.append(self.table(rows))
                i = j
                continue
            if s.startswith(">"):
                j = i
                quoted = []
                while j < n and lines[j].strip().startswith(">"):
                    quoted.append(re.sub(r"^\s*>\s?", "", lines[j]))
                    j += 1
                out.append(f"<blockquote>{self.blocks(quoted)}</blockquote>")
                i = j
                continue
            lm = re.match(r"^(\s*)([-*+]|\d+[.)])\s+", line)
            if lm:
                html_list, i = self.list_block(lines, i)
                out.append(html_list)
                continue
            para, modes = [s], ' class="modes"' if s.startswith(("*Human mode.", "*Agent mode.")) else ""
            j = i + 1
            while j < n:
                t = lines[j]
                ts = t.strip()
                if not ts or re.match(r"^(#{1,6}\s|`{3,}|>|\|)", ts) or re.match(r"^([-*+]|\d+[.)])\s+", ts) or ts.startswith("<!--"):
                    break
                para.append(ts)
                j += 1
            out.append(f"<p{modes}>{self.inline(' '.join(para))}</p>")
            i = j
        return "\n".join(out)

    def list_block(self, lines, i):
        n = len(lines)
        first = re.match(r"^(\s*)([-*+]|\d+[.)])\s+", lines[i])
        indent = len(first.group(1))
        ordered = first.group(2)[0].isdigit()
        items = []
        while i < n:
            m = re.match(r"^(\s*)([-*+]|\d+[.)])\s+(.*)$", lines[i])
            if not m or len(m.group(1)) != indent or m.group(2)[0].isdigit() != ordered:
                break
            content_indent = len(m.group(1)) + len(m.group(2)) + 1
            body = [m.group(3)]
            j = i + 1
            while j < n:
                t = lines[j]
                if not t.strip():
                    # a blank line ends the item unless the next line is indented into it
                    if j + 1 < n and lines[j + 1].strip() and len(lines[j + 1]) - len(lines[j + 1].lstrip()) >= content_indent:
                        body.append("")
                        j += 1
                        continue
                    break
                lead = len(t) - len(t.lstrip())
                nm = re.match(r"^(\s*)([-*+]|\d+[.)])\s+", t)
                if nm and lead <= indent:
                    break
                if lead >= content_indent:
                    body.append(t[content_indent:])
                elif nm:
                    body.append(t[min(lead, content_indent):])
                else:
                    body.append(t.strip())       # a lazy continuation line
                j += 1
            items.append(body)
            i = j
            while i < n and not lines[i].strip() and i + 1 < n and re.match(rf"^\s{{{indent}}}([-*+]|\d+[.)])\s+", lines[i + 1]) and len(lines[i + 1]) - len(lines[i + 1].lstrip()) == indent:
                i += 1
        tag = "ol" if ordered else "ul"
        parts = []
        for body in items:
            inner = self.blocks(body)
            if inner.startswith("<p>") and inner.count("<p>") == 1:
                inner = inner[3:].replace("</p>", "", 1)
            parts.append(f"<li>{inner}</li>")
        return f"<{tag}>" + "".join(parts) + f"</{tag}>", i

    @staticmethod
    def cells(row):
        row = row.strip()
        if row.startswith("|"):
            row = row[1:]
        if row.endswith("|") and not row.endswith("\\|"):
            row = row[:-1]
        cells, cur, i, in_code = [], "", 0, 0
        while i < len(row):
            c = row[i]
            if c == "\\" and i + 1 < len(row) and row[i + 1] == "|":
                cur += "\\|"
                i += 2
                continue
            if c == "|":
                cells.append(cur.strip())
                cur = ""
            else:
                cur += c
            i += 1
        cells.append(cur.strip())
        return cells

    def table(self, rows):
        """A table. On a phone, one of three or more columns whose rows do not fit across it is read a row at a time, each cell
        under its column's name (`data-th`)."""
        head, body = rows[0], rows[1:]
        names = [html.escape(re.sub(r"[`*]|\]\([^)]*\)|\[", "", c)) for c in head]
        widest = [max((len(re.sub(r"\]\([^)]*\)", "", r[k])) for r in rows if k < len(r)), default=0) for k in range(len(head))]
        stacks = len(head) > 2 and sum(widest) > 34
        out = [f'<div class="table{" stacks" if stacks else ""}"><table><thead><tr>' + "".join(f"<th>{self.inline(c)}</th>" for c in head) + "</tr></thead><tbody>"]
        for r in body:
            first = re.sub(r"[`*]", "", r[0]) if r else ""
            m = re.fullmatch(r"(LANG-\d\d-\d\d|PROG-[A-Z]{3}-\d\d|PLAT-\d\d-\d\d|E-[A-Z]{2,4}-\d{3}|X-\d+)", first.strip())
            rid = f' id="{m.group(1)}"' if m and m.group(1) not in self.ids else ""
            if m:
                self.ids[m.group(1)] = 1
            cells = [f' data-th="{names[k]}"' if stacks and k < len(names) and names[k] else "" for k in range(len(r))]
            out.append(f"<tr{rid}>" + "".join(f"<td{th}>{self.inline(c)}</td>" for th, c in zip(cells, r)) + "</tr>")
        out.append("</tbody></table></div>")
        return "".join(out)


class Linker:
    """Rewrites links between sources to links between pages, and turns citations into links."""

    def __init__(self, page_set, code_page):
        self.page_set = set(page_set)
        self.code_page = code_page
        # the codes the index has a row for (its first cell), and those with an entry in the guide: only those are linked
        self.entries = error_entries(page_set)
        self.code_ids = set()
        if code_page:
            for l in open(os.path.join(ROOT, code_page), encoding="utf-8"):
                m = re.match(r"^\|\s*`?(E-[A-Z]{2,4}-\d{3})`?\s*\|", l)
                if m:
                    self.code_ids.add(m.group(1))
        self.sections = {doc: spec_sections(path) for doc, path in present_specs("site").items()}
        self.copies = set()

    def rel(self, page, target_page, anchor=""):
        url = posixpath.relpath(address(target_page), posixpath.dirname(address(page)) or ".")
        return url + (f"#{anchor}" if anchor else "")

    def href(self, page, target):
        if re.match(r"^[a-z]+:", target):
            return target
        path, _, anchor = target.partition("#")
        if not path:
            return f"#{anchor}"
        # a page and its link are `/` paths: posixpath keeps them so on every host, where they are keys (D-2200)
        full = posixpath.normpath(posixpath.join(posixpath.dirname(page), path))
        if full.endswith(".md") and full in self.page_set:
            return self.rel(page, full[:-3] + ".html", anchor)
        if f"{full}/README.md" in self.page_set:
            return self.rel(page, f"{full}/README.html", anchor)        # a mode's folder is its index
        if os.path.isdir(os.path.join(ROOT, full)):
            self.copies.add(full + "/")
            return self.rel(page, f"{full}/index.html", anchor)
        self.copies.add(full)
        return self.rel(page, full, anchor)

    def link_codes(self, page, text, keep):
        """Each diagnostic code of the text as a link: to its row in the code index from an agent page, to its entry in the
        guide from any other, and to the one there is where only one is."""
        def code(m):
            c = m.group(0)
            row, entry = self.code_page if c in self.code_ids else None, self.entries.get(c)
            target = (row or entry) if mode_of(page) == "agent" else (entry or row)
            if not target:
                return c
            return keep(f'<a class="code" href="{"#" + c if target == page else self.rel(page, target[:-3] + ".html", c)}">{c}</a>')
        return CODE_ID.sub(code, text)

    def autolink(self, page, text, keep):
        def cite(m):
            doc = m.group(1)
            path = SPECS[doc]
            parts = re.split(r"(,\s*|\s+and\s+)", m.group(2))
            out = []
            for k, part in enumerate(parts):
                if k % 2:
                    out.append(part)
                    continue
                sec = self.sections[doc].get(part) if doc in self.sections else None
                label = f"{doc} {part}" if k == 0 else part
                if sec and page != path:
                    out.append(keep(f'<a class="cite" href="{self.rel(page, path[:-3] + ".html", sec[2])}">{label}</a>'))
                else:
                    out.append(label)
            return "".join(out)

        text = CITE.sub(cite, text)

        def rule(m):
            rid = m.group(1)
            doc = {"LANG": "docs/Fortis_Language_Reference.md", "PROG": planning.PROGRAMME, "PLAT": "docs/Fortis_Platform_Specification.md"}[rid.split("-")[0]]
            if not os.path.exists(os.path.join(ROOT, doc)):
                return rid          # a PROG- rule, in a checkout without the Delivery Programme: the ID stays as words
            if doc == page:
                return keep(f'<a class="rule" href="#{rid}">{rid}</a>')
            return keep(f'<a class="rule" href="{self.rel(page, doc[:-3] + ".html", rid)}">{rid}</a>')

        return self.link_codes(page, RULE_ID.sub(rule, text), keep)


# ---------------------------------------------------------------------------------------------------------------
# highlighting from the language's own lexer and grammar (highlight.py)
# ---------------------------------------------------------------------------------------------------------------

def refines(text, classes, spans):
    """Whether the reference lexer and grammar's classes refine the production lexer's spans of the same lines: each span's
    characters have a class its own allows (highlight.REFINES). SPANS is {line: [(column, length, class)]}; a block the
    production lexer refuses has none, and nothing to hold it to."""
    starts = highlight.line_starts(text)
    return all(c in highlight.REFINES[cls] for line, found in spans.items() for col, length, cls in found
               for c, ch in zip(classes[starts[line - 1] + col - 1:starts[line - 1] + col - 1 + length], text[starts[line - 1] + col - 1:]) if not ch.isspace())


def lexical_example(text):
    """The classes of an example whose error is that it does not lex (`// reject: E-SYN-…`, an unclosed block for one), which
    highlight.py gives none for whole. The lines before the first that does not lex by itself and after the last have
    their own classes; those lines, and what is between them, stay plain but for the verdict. None for any other text: a
    block that should lex and does not is the site's fault, and fails its check."""
    if not text.startswith("// reject: E-SYN-"):
        return None
    cut = [(l, "") if l.find("// reject:") < 1 else (l[:l.index("// reject:")], l[l.index("// reject:"):]) for l in text.split("\n")]
    own = [highlight.fortis(code) for code, _ in cut]
    bad = [i for i, c in enumerate(own) if c is None]
    classes = []
    for i, (code, verdict) in enumerate(cut):
        plain = bool(bad) and bad[0] <= i <= bad[-1]
        classes += ([None] * len(code) if plain else own[i]) + (highlight.fortis(verdict) if verdict else []) + [None]
    return classes[:-1]                     # each line's end but the last


def highlight_all(blocks, work):
    """{block key: highlighted HTML} for every fortis block that highlight.py classes, that one `fortisc view --json` over
    all of them gives back whole, and whose classes refine the spans it gives."""
    os.makedirs(work, exist_ok=True)
    paths = {}
    for key, text in blocks.items():
        p = os.path.join(work, f"{key}.ft")
        open(p, "w", encoding="utf-8", newline="").write(text + "\n")
        paths[os.path.abspath(p)] = key
    out = {}
    if not paths or not os.path.exists(FORTISC):
        return out
    r = hostcmd.run_batches([FORTISC, "view", "--json"], sorted(paths), capture_output=True, text=True, encoding="utf-8", cwd=ROOT,
                            timeout=600)   # in batches Windows' command line takes (D-2218)
    if r.returncode != 0:
        return out                     # nothing is highlighted; the check then fails on the count
    spans, texts = {}, {}
    for l in r.stdout.splitlines():
        try:
            rec = json.loads(l)
        except ValueError:
            continue
        if rec.get("kind") != "line":
            continue
        key = paths.get(os.path.abspath(os.path.join(ROOT, rec["path"])))
        if key is None:
            continue
        spans.setdefault(key, {})[rec["line"]] = rec["spans"]
        texts.setdefault(key, []).append((rec["line"], rec["text"]))
    for key, ls in texts.items():
        # only a block the viewer gave back whole, line for line, is replaced by its highlighting
        if [t for _, t in sorted(ls)] != blocks[key].split("\n"):
            continue
        classes = highlight.fortis(blocks[key]) or lexical_example(blocks[key])
        if classes is not None and refines(blocks[key], classes, spans[key]):
            out[key] = highlight.to_html(blocks[key], classes)
    return out


# ---------------------------------------------------------------------------------------------------------------
# the site
# ---------------------------------------------------------------------------------------------------------------

def order(index_page, members):
    """Pages in the order the mode's index links them; the rest alphabetically."""
    text = open(os.path.join(ROOT, index_page), encoding="utf-8").read()
    seen = [index_page]
    for t in re.findall(r"\]\(([^)#\s]+\.md)", text):
        p = posixpath.normpath(posixpath.join(posixpath.dirname(index_page), t))
        if p in members and p not in seen:
            seen.append(p)
    return seen + sorted(p for p in members if p not in seen)


def covers(page):
    text = open(os.path.join(ROOT, page), encoding="utf-8").read()
    m = re.search(r"<!--\s*(?:stub:\s*[\w-]+\s*;\s*)?covers:\s*(.*?)-->", text)
    if not m:
        return []
    return [s for d, s in ((m2.group(1), m2.group(2)) for m2 in CITE.finditer(m.group(1))) for s in re.split(r",\s*|\s+and\s+", s) if d == "LR"]


def counterpart_of(page, others, cover):
    """The page of the other mode that covers the same first section, or None. The guide's error pages and the agent mode's
    code index are each other's, whatever sections they cover."""
    if page == CODE_INDEX and ERROR_INDEX in others:
        return ERROR_INDEX
    if (page == ERROR_INDEX or ERROR_PAGE.fullmatch(page)) and CODE_INDEX in others:
        return CODE_INDEX
    return next((o for o in others if cover.get(page) and cover.get(o) and cover[o][0] == cover[page][0]), None)


def title_of(page):
    for l in open(os.path.join(ROOT, page), encoding="utf-8"):
        if l.startswith("# "):
            return re.sub(r"[`*]", "", l[2:].strip())
        if l.startswith("name: "):
            return l[6:].strip()
    return os.path.basename(page)


# The guide's chapters by what a reader wants of them; the agent mode's pages have the same names. A page is in the first group that
# has a pattern for its name. A group is in the order of its patterns, and then in the order its mode's index links its pages.
GROUPS = (("Start here", ("README", "tour", "first-service", "editors", "01-overview", r"from-\w+", "SKILL")),
          ("The language", (*(rf"{n:02}-[\w-]+" for n in range(3, 17)), "embedded-languages")),
          ("Build something", ("worked-example", "web-service", "data", "web-apps", "web-forms", "production", "scale", "documenting", "agents", "worked-examples")),
          ("Error codes", (r"errors[\w-]*|codes|records",)), ("Look it up", ("library", "glossary", r"appendix-[\w-]+", r".*")))
# a page's name in the lists of pages, where its title says more than the list needs
NAMES = {"docs/guide/README.md": "About the guide", "docs/agent/README.md": "Fortis for agents", "skills/fortis-code/SKILL.md": "The fortis-code skill",
         "docs/Fortis_Specification.md": "Overview", "docs/Fortis_Language_Reference.md": "Language Reference",
         "docs/Fortis_Platform_Specification.md": "Platform Specification", planning.PROGRAMME: "Delivery Programme", "README.md": "The repository’s README",
         "docs/guide/worked-example.md": "Model a domain", "docs/guide/errors.md": "Every code", "docs/agent/worked-example.md": "The coffee shop"}
SETS = (("human", "Guide"), ("agent", "For agents"), ("spec", "Reference"), ("release", "Releases"))
# what the front page says of a page, in a few words
SAYS = {
    "tour": "The tools, a first program, and a whole one explained.",
    "first-service": "Start a web service, call it, change it as it runs, test it and build it.",
    "editors": "Colours, the checker as you type, quick fixes and formatting.",
    "03-lexical": "Names, literals, strings and comments.",
    "04-modules": "Files, packages, imports, and the layers of a program.",
    "05-statements": "Bindings, branches, loops and operators.",
    "06-types": "Numbers with ranges, text, collections and generics.",
    "06-proofs": "How the checker knows that a sum fits and an index is in range.",
    "07-ownership": "One owner for each value: lending, moving and copying.",
    "08-functions": "Parameters, results, and what a closure captures.",
    "09-classes": "Data with behaviour, and what types have in common.",
    "10-outcomes": "Declared errors, and each way to handle one.",
    "11-effects": "What a function may do, and the authority it needs.",
    "12-async": "Work that runs together, and cleanup that always runs.",
    "13-observation": "What a program records about its own work.",
    "14-tests": "Examples, properties, snapshots and mutants.",
    "15-runtime": "What every program has before it imports a kit.",
    "16-kits": "How web, data and other kits add to the language.",
    "embedded-languages": "HTML inside a program, checked with it.",
    "worked-example": "A coffee shop, from checked types to a receipt and its tests.",
    "web-service": "Endpoints, configuration, authentication, logs and metrics.",
    "data": "SQLite models, queries and transactions.",
    "web-apps": "Checked HTML, forms, login, sessions and migrations.",
    "production": "Traces, metrics, readiness, limits and containers.",
    "scale": "Review a change by its guarantees, and trace a feature to its spec.",
    "documenting": "A package's reference pages, with its comments checked against its code.",
    "agents": "A briefing for AI agents in AGENTS.md, generated from the checked code and kept current.",
    "worked-examples": "Larger programs, explained line by line.",
    "errors": "What each code means, a program that gives it, and the same program put right.",
    "library": "Every operation of the standard modules and the kits, with its signature.",
    "glossary": "Kit, package, head, binding and the other terms.",
    "appendix-a-keywords": "Every word the language keeps.",
    "known-limitations": "What this release does not do yet.",
}


def set_of(page):
    """The set of pages that PAGE is listed with: the repository's README is with the specification."""
    return "spec" if mode_of(page) == "home" else mode_of(page)


def name_of(page):
    """A page's name in a list of pages."""
    name = NAMES.get(page) or re.sub(r"^Appendix \w: |^Errors: |^Notes for readers | \((?:LR|agent mode)\b.*\)$|^Fortis (?=v\d)", "", title_of(page))
    return name if re.match(r"defer\b|v\d", name) else name[:1].upper() + name[1:]


def grouped(name, members):
    """[(group, pages)] of a set of pages."""
    if name == "spec":
        return [("Specification", [p for p in members if p != "README.md"]), ("The project", [p for p in members if p == "README.md"])]
    if name == "release":
        return [("Release notes", members)]
    left, out = list(members), []
    for group, patterns in GROUPS:
        here = []
        for pattern in patterns:
            here += [p for p in left if re.fullmatch(pattern, posixpath.basename(p)[:-3]) and p not in here]
        left = [p for p in left if p not in here]
        out.append((group, here))
    return [(g, m) for g, m in out if m]


class Shell:
    """What is around a page: its head, its header and its footer. This is the offline site's; the website has its own
    (website/build.py), with the same classes."""
    styles = ("shell.css", "style.css")
    scripts = ("site.js",)

    def known(self, href):
        """Whether a link of the shell's own leads outside the pages that check_links can see."""
        return False

    def early(self, root, assets):
        return f'<script src="{root}/{assets["theme.js"]}"></script>\n'

    def head(self, page, title, root, assets):
        sheets = "\n".join(f'<link rel="stylesheet" href="{root}/{assets[s]}">' for s in self.styles)
        return (f'<!doctype html>\n<html lang="en">\n<head>\n<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">\n'
                f"<title>{html.escape(title)} | Fortis docs</title>\n{self.early(root, assets)}{sheets}\n</head>")

    def header(self, root):
        return (f'<a class="skip" href="#main">Skip to content</a>\n<header class="bar" id="top"><div class="wrap"><a class="brand" href="{root}/index.html">Fortis</a>'
                f'<nav aria-label="Main"><a class="docs-link keep" href="{root}/index.html" aria-current="page">Docs</a></nav>{FIND}'
                '<label class="theme"><span>Theme</span><select id="theme" aria-label="Colour theme"><option value="system">System</option><option value="light">Light</option>'
                '<option value="dark">Dark</option></select></label></div></header>')

    def footer(self, root, assets):
        return ('<footer class="foot"><div class="wrap"><p>The documentation of this checkout of Fortis.</p></div></footer>\n<p class="sr-only" id="said" role="status" aria-live="polite"></p>\n'
                + "\n".join(f'<script src="{root}/{assets[s]}"></script>' for s in self.scripts))


SHELL = Shell()
GLASS = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10.5" cy="10.5" r="6.5"/><path d="m15.5 15.5 5 5"/></svg>'
FIND = f'<button class="find" type="button" aria-label="Search the documentation" aria-keyshortcuts="/">{GLASS}<span>Search the docs</span><kbd>/</kbd></button>'
CHEVRON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="{}"/></svg>'
LEFT, RIGHT, DOWN = (CHEVRON.format(d) for d in ("m15 5-7 7 7 7", "m9 5 7 7-7 7", "m5 9 7 7 7-7"))
LABELS = {"fortis": "Fortis", "yaml": "YAML", "json": "JSON", "toml": "TOML", "sql": "SQL", "html": "HTML", "sh": "Terminal", "console": "Terminal", "output": "Output",
          "records": "Record", "dockerfile": "Dockerfile", "markdown": "Markdown", "lua": "Lua", "text": "Text", "": "Text"}


def code_block(linker, page, lang, code, inner, before):
    """A block of code under a bar that says what it is: its file where the source names one (`// file:`), and what the checkers
    say of it. BEFORE is the kind of the block it directly follows, if any: an output is joined to what printed it."""
    lines = code.split("\n")
    label, kind, verdict = LABELS.get(lang, lang), "", ""
    named = next((m.group(1) for m in (re.match(r"(?://|#|<!--) file: (\S+)", l) for l in lines[:2]) if m), None)
    if lang == "fortis":
        codes = list(dict.fromkeys(CODE_ID.findall(lines[0])))
        # a tutorial's block has no marker: tutorial_check.py runs it as a step, and the page says what it is (X-1376)
        kind = ("accept" if lines[0].startswith("// accept") else "reject" if lines[0].startswith("// reject")
                else "illustrative" if lines[0].startswith("// illustrative") or page not in TUTORIALS else "")
        if kind == "reject":
            slots = []
            for c in codes:
                linker.link_codes(page, c, lambda a: slots.append(a) or "")
            verdict = "Refused" + (f": {', '.join(slots) or ', '.join(codes)}" if codes else "")
            # the line the checkers refuse is lit
            inner = "\n".join(f'<span class="hit">{m}</span>' if k and "// reject:" in lines[k] else m for k, m in enumerate(inner.split("\n")))
        else:
            verdict = {"accept": "Accepted", "illustrative": "A sketch, not a whole program", "": ""}[kind]
            ends = re.search(r"\(exit status (\d+)\)", lines[0])
            verdict += f", and ends with status {ends.group(1)}" if ends and kind == "accept" else ""
    elif lang in ("output", "records") and before:
        kind = "result"
        label = {"reject": "What the checker says"}.get(before, label) if lang == "output" else "The record"
    if lang in ("output", "console", "text") and re.search(r"(?m)^.*\S {3,}\S.* {3,}\S", code):
        kind = f"{kind} columns".strip()                # what is printed in columns keeps them
    said = f'<span class="verdict">{verdict}</span>' if verdict else ""
    name = f"<b>{html.escape(named)}</b>" if named else f"<span>{html.escape(label)}</span>"
    return (f'<div class="code{" " + kind if kind else ""}" data-lang="{html.escape(lang or "text")}"><p class="code-bar">{name}{said}<button class="take" type="button">Copy</button></p>'
            f"<pre><code>{inner}</code></pre></div>")


def contents(headings):
    """The list "On this page": the headings of the second level, each with those of the third under it."""
    out, open_ = [], False
    for level, text, hid in headings:
        if level not in (2, 3):
            continue
        m = re.match(r"(E-[A-Z]{2,4}-\d{3}): (.*)", text)
        item = f'<a href="#{hid}">{f"<code>{m.group(1)}</code> {m.group(2)}" if m else text}</a>'
        if level == 3 and out:
            out.append(("" if open_ else "<ol>") + f"<li>{item}</li>")
            open_ = True
        else:
            out.append(("</ol>" if open_ else "") + ("</li>" if out else "") + f"<li>{item}")
            open_ = False
    return "<ol>" + "".join(out) + ("</ol>" if open_ else "") + "</li></ol>" if len(out) > 1 else ""


def render_site(out_dir):
    all_pages = pages()
    code_page = CODE_INDEX if CODE_INDEX in all_pages else None
    linker = Linker(all_pages, code_page)
    human = order("docs/guide/README.md", [p for p in all_pages if mode_of(p) == "human"]) if os.path.exists(os.path.join(ROOT, "docs/guide/README.md")) else []
    agent = order("docs/agent/README.md", [p for p in all_pages if mode_of(p) == "agent"]) if os.path.exists(os.path.join(ROOT, "docs/agent/README.md")) else []
    releases = sorted((p for p in all_pages if mode_of(p) == "release"), key=lambda p: [int(n) for n in re.findall(r"\d+", p)], reverse=True)
    nav = {"human": human, "agent": agent, "spec": [p for p in all_pages if mode_of(p) == "spec"] + [p for p in all_pages if mode_of(p) == "home"], "release": releases}
    nav = {name: grouped(name, members) for name, members in nav.items()}
    # counterpart chapters: the other mode's page that covers the same first section
    cover = {p: covers(p) for p in human + agent}
    rendered, index, fortis_blocks = {}, [], {}
    for page in all_pages:
        text = open(os.path.join(ROOT, page), encoding="utf-8").read()
        if page.endswith("SKILL.md"):
            text = re.sub(r"^---\n.*?\n---\n", "", text, flags=re.S)
        pg = Page(page, linker)
        body = pg.render(text)
        rendered[page] = (pg, body)
        for idx, lang, code in pg.code_blocks:
            if lang == "fortis":
                fortis_blocks[f"{slugify(page)}-{idx}"] = code
    hl = highlight_all(fortis_blocks, os.path.join(ROOT, "build", "site-work"))
    commit = subprocess.run(["git", "rev-parse", "--short=12", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip()
    if os.path.isdir(out_dir):
        shutil.rmtree(out_dir)
    os.makedirs(out_dir)
    for page, (pg, body) in rendered.items():
        kinds, after = {}, {int(b) for b in re.findall(r"\x01CODE\d+\x01\n(?=\x01CODE(\d+)\x01)", body)}      # blocks that directly follow another

        def code_html(m):
            idx = int(m.group(1))
            _, lang, code = pg.code_blocks[idx]
            # what an accepted program printed is its own words, whatever they look like: only a tool's output holds records
            own = lang == "output" and idx in after and kinds.get(idx - 1) == "accept"
            inner = hl.get(f"{slugify(page)}-{idx}") if lang == "fortis" else None if own else highlight.block(lang, code)
            if inner is not None and highlight.plain(inner) != code:
                raise AssertionError(f"{page}, block {idx} ({lang}): its highlighting changes its text")
            kinds[idx] = re.match(r"(?:// )?(\w*)", code).group(1) if lang == "fortis" else lang or "text"
            return code_block(linker, page, lang, code, html.escape(code, quote=False) if inner is None else inner, kinds.get(idx - 1) if idx in after else None)
        body = re.sub(r"\x01CODE(\d+)\x01", code_html, body)
        rendered[page] = (pg, body)
        # the search index: one entry per section
        here, title = address(page[:-3] + ".html"), title_of(page)
        listed = title if ERROR_PAGE.fullmatch(page) else name_of(page)         # "Errors: types" beside "Types"

        def words(markup):
            """The text of a piece of a page: a block's bar is not part of it, and highlighting splits no word."""
            markup = re.sub(r'<a class="anchor".*?</a>|<p class="code-bar">.*?</p>|<p class="modes">.*?</p>', " ", markup)
            return re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", " ", re.sub(r"</?(?:span|code|a|em|strong)\b[^>]*>", "", markup)))).strip()
        for sec in re.split(r'(?=<h[1-3] id=")', body):
            hm = re.match(r'<h[1-3] id="([^"]+)">(.*?)<a class="anchor"', sec)
            plain = words(sec)
            if not plain:
                continue
            heading = html.unescape(re.sub(r"<[^>]+>", "", hm.group(2))) if hm else title
            # the whole section is searchable: a long one is indexed in pieces under the same heading
            for k in range(0, max(len(plain), 1), 3900):    # pieces overlap, so no word is split unfound
                index.append({"u": here + (f"#{hm.group(1)}" if hm and not sec.startswith("<h1") else ""), "p": listed, "h": heading, "m": mode_of(page), "x": plain[k:k + 4000]})
        # and one for each rule, so that its ID leads to its row
        for rid, row in re.findall(r'<tr id="((?:LANG|PLAT|PROG)-[^"]+)">(.*?)</tr>', body, re.S) if mode_of(page) == "spec" else ():
            index.append({"u": f"{here}#{rid}", "p": listed, "h": rid, "m": "spec", "x": words(row)})
    # an asset's name has its content's hash, so a page never meets an old one; the search index is loaded when it is first wanted
    texts = {f: open(os.path.join(ASSETS, f), encoding="utf-8").read() for f in sorted({*SHELL.styles, *SHELL.scripts, "theme.js"}) if os.path.exists(os.path.join(ASSETS, f))}
    if "shell.css" in texts:        # the dark theme's syntax colours again, for a part of a page that is dark in both (the website's build does this too)
        texts["shell.css"] += ".night {" + re.search(r':root\[data-theme="dark"\] \{(.*?)\}', texts["style.css"], re.S).group(1) + "}\n"
    texts["search.js"] = "window.FORTIS_SEARCH = " + json.dumps(index, separators=(",", ":"), ensure_ascii=False) + ";\n"
    assets = {f: f"{f.partition('.')[0]}-{hashlib.sha256(t.encode('utf-8')).hexdigest()[:8]}.{f.rpartition('.')[2]}" for f, t in texts.items()}
    for f, text in texts.items():
        open(os.path.join(out_dir, assets[f]), "w", encoding="utf-8", newline="").write(text)
    for page, (pg, body) in rendered.items():
        match = counterpart_of(page, agent if mode_of(page) == "human" else human, cover) if mode_of(page) in ("human", "agent") else None
        dest = os.path.join(out_dir, address(page[:-3] + ".html"))
        os.makedirs(os.path.dirname(dest), exist_ok=True)
        open(dest, "w", encoding="utf-8", newline="").write(template(page, body, contents(pg.headings), nav, linker, match, commit, assets))
    open(os.path.join(out_dir, "index.html"), "w", encoding="utf-8", newline="").write(front_page(nav, linker, commit, assets))
    for path in sorted(linker.copies):
        src = os.path.join(ROOT, path.rstrip("/"))
        dest = os.path.join(out_dir, address(path))
        if path.endswith("/"):
            os.makedirs(dest, exist_ok=True)
            open(os.path.join(dest, "index.html"), "w", encoding="utf-8", newline="").write(folder(path, src, assets))
        elif os.path.isfile(src):
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            shutil.copy(src, dest)
    return all_pages, len(index), len(fortis_blocks), len(hl)


def wrapped(page, title, here, body, assets, kind=""):
    """A whole page at HERE (its address from the site's root), in the shell."""
    root = posixpath.relpath(".", posixpath.dirname(here) or ".")
    return (f'{SHELL.head(page, title, root, assets)}\n<body class="docs{" " + kind if kind else ""}" data-root="{root}" data-search="{assets["search.js"]}">\n{SHELL.header(root)}\n'
            f"{body}\n{SHELL.footer(root, assets)}\n</body>\n</html>\n")


def page_link(linker, page, target):
    return linker.rel(page, target[:-3] + ".html")


def nav_html(page, nav, linker):
    """The list of pages: the sets, and the groups of the one PAGE is in. The error codes stay closed until one is open."""
    mine = set_of(page)
    sets = "".join(f'<a href="{page_link(linker, page, nav[name][0][1][0])}"{" aria-current=true" if name == mine else ""}>{label}</a>' for name, label in SETS if nav[name] and nav[name][0][1])
    out = [f'<div class="sets">{sets}</div>']
    for group, members in nav[mine]:
        if members:
            items = "".join(f'<li><a href="{page_link(linker, page, p)}"{" aria-current=page" if p == page else ""}>{html.escape(name_of(p))}</a></li>' for p in members)
            out.append(f'<details class="group"{"" if group == "Error codes" and page not in members else " open"}><summary>{group}{DOWN}</summary><ul>{items}</ul></details>')
    return "".join(out)


def template(page, body, toc, nav, linker, counterpart, commit, assets):
    """A page of the documentation: where it is, its text, what is on it, and the pages beside it."""
    mine, name = set_of(page), html.escape(name_of(page))
    group = next(g for g, members in nav[mine] if page in members)
    line = [p for _, members in nav[mine] for p in members]
    at = line.index(page)
    before, after = line[at - 1] if at else None, line[at + 1] if at + 1 < len(line) else None
    root = posixpath.relpath(".", posixpath.dirname(address(page[:-3] + ".html")) or ".")
    crumbs = [f'<a href="{root}/index.html">Docs</a>', f'<a href="{page_link(linker, page, line[0])}">{dict(SETS)[mine]}</a>', f'<span aria-current="page">{name}</span>']
    other = {"human": "For agents", "agent": "In the guide"}.get(mode_of(page), "")
    other = f'<a class="counterpart" href="{page_link(linker, page, counterpart)}">{other}: {html.escape(name_of(counterpart))}</a>' if counterpart and '<p class="modes">' not in body else ""

    def step(target, icon, word):
        return f'<a class="step" href="{page_link(linker, page, target)}" aria-label="{word}: {html.escape(name_of(target))}">{icon}</a>' if target else '<span class="step"></span>'
    place = (f'<div class="place"><div class="wrap">{step(before, LEFT, "Previous")}<a class="where" href="#docs-chapters"><span><small>{group}</small><b>{name}</b></span>{DOWN}</a>'
             f'{step(after, RIGHT, "Next")}</div></div>')
    turn = "".join(f'<a class="{side}" href="{page_link(linker, page, t)}"><small>{word}</small>{html.escape(name_of(t))}</a>' for side, word, t in (("prev", "Previous", before), ("next", "Next", after)) if t)
    fold = f'<details class="fold"><summary>On this page{DOWN}</summary>{toc}</details>' if toc else ""
    body = re.sub(r"</h1>", lambda m: m.group() + fold, body, count=1) if "</h1>" in body else fold + body
    checked = "; every example on this page is checked by <code>conformance/tools/docset_check.py</code>" if mine in ("human", "agent") else ""
    return wrapped(page, title_of(page), address(page[:-3] + ".html"), f"""{place}
<div class="wrap layout">
<nav class="side" id="docs-chapters" aria-label="Documentation">{nav_html(page, nav, linker)}</nav>
<main id="main" tabindex="-1">
<div class="above"><nav aria-label="Breadcrumb"><ol class="crumbs">{"".join(f"<li>{c}</li>" for c in crumbs)}</ol></nav>{other}</div>
<article class="text">
{body}
</article>
<nav class="turn" aria-label="Next and previous page">{turn}</nav>
<p class="built">Built from the repository at {html.escape(commit or 'a working tree')} by <code>conformance/tools/site.py</code>{checked}.</p>
</main>
<aside class="toc">{f'<nav aria-labelledby="on-this-page"><p id="on-this-page">On this page</p>{toc}</nav>' if toc else ''}</aside>
</div>""", assets, f"mode-{mode_of(page)}")


def folder(path, src, assets):
    """The page of a folder of the repository that a page links to."""
    items = "".join(f"<li><code>{html.escape(i)}{'/' if os.path.isdir(os.path.join(src, i)) else ''}</code></li>" for i in sorted(os.listdir(src)) if not i.startswith("."))
    return wrapped(None, path, address(path) + "index.html", f'<div class="wrap layout alone"><main id="main" tabindex="-1"><article class="text"><h1><code>{html.escape(path)}</code></h1>'
                   f"<p>A directory of the repository.</p><ul>{items}</ul></article></main></div>", assets)


START = """curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
export PATH="$HOME/.fortis/bin:$PATH"
fortis doctor
fortis new hello
cd hello
fortis run ."""


def front_page(nav, linker, commit, assets):
    """The documentation's front page: where a newcomer starts, every chapter by what it is for, and where to look things up."""
    every = {p for groups in nav.values() for _, members in groups for p in members}

    def link(page, words=None):
        return f'<a href="{address(page[:-3] + ".html")}">{html.escape(words or name_of(page))}</a>'

    def rows(pages):
        return "".join(f"<li>{link(p, title_of(p) if p.endswith('/errors.md') else None)}<p>{SAYS[posixpath.basename(p)[:-3]]}</p></li>" for p in pages if p in every and posixpath.basename(p)[:-3] in SAYS)

    def of(name, group):
        return next((m for g, m in nav[name] if g == group), [])
    guide = "docs/guide/{}.md".format
    from_ = " ".join(link(guide(f"from-{p}"), label) for p, label in (("rust", "Rust"), ("typescript", "TypeScript"), ("python", "Python")) if guide(f"from-{p}") in every)
    families = {}
    for code, page in sorted(linker.entries.items()):
        families.setdefault((code.rsplit("-", 1)[0], page), code)
    chips = "".join(f'<li><a href="{address(page[:-3] + ".html")}"><code>{family}</code></a></li>' for family, page in families)
    reference = "".join(f"<li>{link(p, 'Specification Overview' if p.endswith('Fortis_Specification.md') else None)}<p>{says}</p></li>" for p, says in (
        ("docs/Fortis_Language_Reference.md", "The source of truth: every rule of the language, numbered."), ("docs/Fortis_Platform_Specification.md", "The kits: web, data, security, telemetry."),
        ("docs/Fortis_Specification.md", "How the documents fit together.")) if p in every)
    agents = "".join(f"<li>{link(p)}<p>{says}</p></li>" for p, says in (
        ("docs/agent/README.md", "The whole language by rule, for an agent that writes Fortis."), ("docs/agent/codes.md", "Every diagnostic code, with its rule and its correction."),
        ("docs/agent/records.md", "The records that the tools print, field by field."), ("skills/fortis-code/SKILL.md", "Teaches an agent to read and change Fortis with its own tools.")) if p in every)
    latest = next(iter(of("release", "Release notes")), None)
    news = f'<p class="news">{link(latest, "New in " + name_of(latest))}</p>' if latest else ""
    return wrapped(None, "Documentation", "index.html", f"""<main id="main" tabindex="-1">
<section class="welcome night"><div class="wrap">
<div><h1>Fortis documentation</h1>
<p>Learn the language, build something with it, or look up what the checker just told you. Every program in the guide is checked and run before a release.</p>
<button class="find wide" type="button" aria-keyshortcuts="/">{GLASS}<span>Search the docs</span><kbd>/</kbd></button>
<p class="first">{f'<a class="button" href="{address(guide("tour")[:-3] + ".html")}">Take the tour</a>' if guide("tour") in every else ""}<span>Coming from {from_}</span></p>{news}</div>
<div class="code" data-lang="sh"><p class="code-bar"><span>Install Fortis and run a program</span><button class="take" type="button">Copy</button></p><pre><code>{highlight.block("sh", START)}</code></pre></div>
</div></section>
<div class="wrap front">
<section><h2>The language</h2><p class="lead">Take {link(guide("tour"), "the tour") if guide("tour") in every else "the tour"} first, then read the chapters in order.</p><ol class="doors four">{rows(of("human", "The language"))}</ol></section>
<section><h2>Build something</h2><ul class="doors">{rows([p for p in of("human", "Build something") if p != guide("worked-examples")])}</ul></section>
<section><h2>Look it up</h2><ul class="doors">{rows([guide("errors"), guide("library"), guide("worked-examples"), guide("glossary"), guide("appendix-a-keywords"), guide("known-limitations")])}</ul>
<p class="lead">Or go straight to a family of error codes.</p><ul class="chips">{chips}</ul></section>
<section><h2>The specification</h2><ul class="doors">{reference}</ul></section>
<section><h2>For agents</h2><ul class="doors four">{agents}</ul></section>
<div class="built"><p>{link("README.md") if "README.md" in every else ""}</p><p>Built from the repository at {html.escape(commit or 'a working tree')}.</p></div>
</div>
</main>""", assets, "mode-home")


def check_links(out_dir):
    """[(page, href, problem)] for every link and asset of every generated page."""
    problems, ids_cache = [], {}

    def ids_of(path):
        if path not in ids_cache:
            try:
                text = open(path, encoding="utf-8").read()
            except (OSError, UnicodeDecodeError):
                text = ""
            ids_cache[path] = set(re.findall(r'\bid="([^"]+)"', text))
        return ids_cache[path]

    n = 0
    for root, _, files in os.walk(out_dir):
        for f in files:
            if not f.endswith(".html"):
                continue
            path = os.path.join(root, f)
            text = open(path, encoding="utf-8").read()
            for href in re.findall(r'\b(?:href|src)="([^"]*)"', text):
                n += 1
                href = html.unescape(href)
                if href.rstrip("/") == "https://fortis.picktech.co.uk" or SHELL.known(href):
                    continue  # the published site (website/) renders these same documents, so linking to it is not external
                if re.match(r"^[a-z]+:", href):
                    problems.append((os.path.relpath(path, out_dir).replace(os.sep, "/"), href, "external link"))
                    continue
                target, _, anchor = href.partition("#")
                full = os.path.normpath(os.path.join(root, target)) if target else path
                if not os.path.exists(full):
                    problems.append((os.path.relpath(path, out_dir).replace(os.sep, "/"), href, "missing target"))
                elif anchor and full.endswith(".html") and anchor not in ids_of(full):
                    problems.append((os.path.relpath(path, out_dir).replace(os.sep, "/"), href, "missing anchor"))
    return problems, n


def main(argv):
    out_dir = os.path.join(ROOT, "build", "site")
    if "--out" in argv:
        out_dir = os.path.abspath(argv[argv.index("--out") + 1])
    built, sections, blocks, highlighted = render_site(out_dir)
    problems, n = check_links(out_dir)
    # every page of the documentation set is rendered and searchable
    missing = [p for p in doc_pages() if not os.path.exists(os.path.join(out_dir, address(p[:-3] + ".html")))]
    search = "".join(open(os.path.join(out_dir, f), encoding="utf-8").read() for f in os.listdir(out_dir) if f.startswith("search-"))
    unindexed = [p for p in doc_pages() if f'"u":"{address(p[:-3] + ".html")}' not in search]
    problems += [(p, "", "a page of the documentation set was not rendered") for p in missing]
    problems += [(p, "", "a page of the documentation set is not in the search index") for p in unindexed]
    # the specification's own references to outside sources are not this site's links: report them separately
    spec_external = [p for p in problems if p[2] == "external link" and p[0].startswith("reference/")]
    problems = [p for p in problems if p not in spec_external]
    for page, href, why in problems:
        print(f"FAIL {page}: {href}: {why}")
    print(f"site: {len(built)} pages, {sections} searchable sections, {blocks} Fortis blocks ({highlighted} highlighted by fortisc view); "
          f"{n} links checked, {len(problems)} broken, {len(spec_external)} external links in the specification (not followed)")
    if "--json" in argv:
        json.dump({"rule": "PROG-AGT-07", "chunk": "DEL-49", "out": os.path.relpath(out_dir, ROOT).replace(os.sep, "/"), "pages": built, "sections": sections,
                   "links": n, "broken": [{"page": p, "href": h, "problem": w} for p, h, w in problems],
                   "spec_external": [{"page": p, "href": h} for p, h, _ in spec_external]},
                  open(os.path.join(ROOT, "build", "site.json"), "w", encoding="utf-8", newline=""), indent=1)
    ok = not problems and blocks == highlighted
    if blocks != highlighted:
        print(f"FAIL {blocks - highlighted} Fortis blocks were not highlighted by fortisc view")
    print("site: " + ("OK" if ok else "FAILED") + f" ({os.path.relpath(out_dir, ROOT).replace(os.sep, '/')}/index.html)")
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
