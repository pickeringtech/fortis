#!/usr/bin/env python3
"""The Fortis website: builds `website/dist/`, the static site served at https://fortis.picktech.co.uk.

    python3 -I website/build.py [--check]

The landing page (`website/src/index.html`, a document fragment) is wrapped in a full document and its example
programs are embedded at build time, never from a copy: each is extracted from a documentation block that the docset
check judges, or from a showcase program that the showcase check does (read_source), and its SHA-256 must equal the
one recorded in `website/src/notes.json`. When a source program changes, the build fails and says the notes need
reviewing, and ships nothing stale. The programs are highlighted by the documentation's highlighter, in the colours of
`docs/site/style.css`, and stand in the HTML whole, for readers and crawlers without scripts. One entry of notes.json
is one example, everywhere it appears (website/README.md).

The site publishes user-facing documentation only: the repository README, every page of the human guide
(`docs/guide`) and the agent mode (`docs/agent`, with the `fortis-code` skill the agent documentation points
to), the three specifications (`docs/Fortis_Specification.md`, `docs/Fortis_Language_Reference.md`,
`docs/Fortis_Platform_Specification.md`) and the release notes (`docs/releases/v0.0.1.md` to `docs/releases/v1.1.0.md`, EXTRA_RENDER), each rendered
to HTML with its raw Markdown beside it. The maintainers' planning documents (the Delivery Programme, the decision
register, the delivery plan and the review records) and `AGENTS.md` are never published. A link from a published
page to an excluded document does not dangle: it is rewritten in the generated HTML and Markdown to the closest
published page (LINK_REWRITES) or, where no published page corresponds, to plain text keeping the link's words;
the sources in `docs/` are never edited, and every rewrite is printed in the build log and recorded in
`build/website-rewrites.json`.

Everything else in dist is generated too: the offline documentation site (`conformance/tools/site.py`'s own
renderer, both modes and search), the agent-facing files of llmstxt.org (`/llms.txt`, `/llms-full.txt`; the
release ladder is summarised inline in llms.txt from the delivery plan's table, never linked, and left out, with a
line saying so, in a checkout without that planning file), `/index.md`,
`/examples.json` and one Markdown file per example, `/robots.txt`, `/install.sh`, `/sitemap.xml`, `/manifest.webmanifest` and
the Open Graph image.

`--check` builds into a temporary directory and verifies it: every `href` and `src` of every generated HTML page
resolves inside it, every link of llms.txt and within the landing page resolves, every example program matches its
source and its recorded hash, the JSON-LD and the manifest parse, and dist holds no excluded path (a planning or internal document fails
the check wherever it appears).
"""
from __future__ import annotations

import hashlib
import html
import importlib.util
import json
import os
import posixpath
import re
import shutil
import sys
import tempfile
import types
from collections import Counter

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, ".."))
SRC = os.path.join(HERE, "src")
ASSETS = os.path.join(HERE, "assets")
DIST = os.path.join(HERE, "dist")
SITE = "https://fortis.picktech.co.uk"
NAVY = (20, 41, 65)                      # #142941, the brand colour of the landing page's ink
DESCRIPTION = ("Fortis is a programming language for software written mostly by AI agents and reviewed by "
               "people. Ownership, changes, failures and effects are explicit in the source.")

_spec = importlib.util.spec_from_file_location("fortis_docsite", os.path.join(ROOT, "conformance", "tools", "site.py"))
docsite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(docsite)
sys.path.insert(0, os.path.join(ROOT, "conformance", "tools"))
from docset_check import fences, has_tests, judge_marker  # noqa: E402
sys.path.insert(0, HERE)
import site_pages  # noqa: E402

# the site publishes user-facing documentation only: the documentation set (the README, the human guide, the
# agent mode and the `fortis-code` skill, from the citation check's inventory), these specifications and the
# release notes; the Delivery Programme, the decision register, the delivery plan and the review records are the
# maintainers' planning documents, and are never published
PUBLISHED_SPECS = ["docs/Fortis_Specification.md", "docs/Fortis_Language_Reference.md",
                   "docs/Fortis_Platform_Specification.md"]
# documentation pages published beside the documentation set, rendered with the documentation site's renderer
# v1.0.0 is the first public release since v0.2.0, and its notes summarise and link v0.3.0 to v0.9.0, so all are published
EXTRA_RENDER = ["docs/releases/v0.0.1.md", "docs/releases/v0.0.2.md", "docs/releases/v0.1.0.md", "docs/releases/v0.2.0.md",
                "docs/releases/v0.3.0.md", "docs/releases/v0.3.1.md", "docs/releases/v0.4.0.md", "docs/releases/v0.5.0.md",
                "docs/releases/v0.6.0.md", "docs/releases/v0.7.0.md", "docs/releases/v0.8.0.md", "docs/releases/v0.9.0.md",
                "docs/releases/v1.0.0.md", "docs/releases/v1.0.1.md", "docs/releases/v1.1.0.md"]
REPOSITORY = "https://github.com/pickeringtech/fortis"
MAKER = "https://picktech.co.uk/about"
EXTERNAL_OK = ("https://fonts.googleapis.com/", REPOSITORY, MAKER)     # what the landing page may name outside the site: the fonts, the source and who makes it

# repository paths the site never publishes: the planning and internal documents, and the .html forms the
# documentation site's renderer would give them
EXCLUDED_FILES = {"AGENTS.md", "CLAUDE.md", "docs",
                  "docs/Fortis_Delivery_Programme.md", "docs/Fortis_Delivery_Programme.html",
                  "docs/Fortis_Specification_Review.md", "docs/Fortis_Specification_Review.html"}
EXCLUDED_PREFIXES = ("docs/delivery/", "docs/reviews/")
# excluded link target -> the published page that replaces it (the closest published page); every other excluded
# target becomes plain text, keeping the link's words
LINK_REWRITES = {
    # the delivery status board is published as the current release notes (the landing page's Status agrees)
    "docs/delivery/status.md": "docs/releases/v1.1.0.md",
}
# the href a link to an excluded document gets when no published page replaces it: WebsitePage.render replaces
# the whole anchor with its label, so the words stay and no link dangles
# the stability promise in the words of LR 4.8 (X-1247), which the README and the guide also give; index.md states it
STABILITY = ("A package that states edition 1 and checks with Fortis 1.0 keeps checking, and keeps computing the same "
             "results on the interpreter, the VM and native code, with every later 1.x toolchain. There are four "
             "exceptions. A soundness fix may refuse a program the Language Reference always rejected, with a diagnostic "
             "and a correction. A method that a later 1.x toolchain adds to a core type refuses an extension method of "
             "that name (LR 9.9), with a correction that renames it, and each release lists the core members it adds. "
             "What the Language Reference leaves unspecified may change: the timing of interleavings "
             "(LR 12.7), performance and the wording of messages. Anything marked as a preview may change. Incompatible "
             "changes come only in a new edition, which `fortis migrate` reaches mechanically, and every 1.x and 2.x "
             "toolchain builds edition 1 packages together with packages of later editions. Diagnostic codes, the record "
             "schemas and `fortis.project/v1` keep their meaning: fields may be added, never removed or changed. The "
             "core modules (LR 15) only grow within 1.x. Kits (`fortis.http`, `fortis.data`, `fortis.security` and the "
             "rest) follow semantic versioning within published compatibility sets (Platform Specification 1.3).")
PLAIN_HREF = "\x02plain\x02"
NL = "\n"
REWRITES = []       # the build log of link rewrites: (where, page, link, action)


def fail(message):
    print(f"FAIL {message}")
    sys.exit(1)


# ---------------------------------------------------------------------------------------------------------------
# the example programs, from the documentation
# ---------------------------------------------------------------------------------------------------------------

TEMPLATES = "reference/templates/"       # what `fortis new` writes (X-1367), checked, run and tested by the same
SHOWCASE = "examples/showcase/"          # its programs are checked, run and tested by conformance/tools/showcase_check.py


def without_comments(lines):
    """A program as the site shows it: its marker lines and whole-line comments removed (the notes say what they said), and
    no more than one blank line where they were."""
    out = []
    for line in lines:
        if line.strip().startswith("//") or (not line.strip() and (not out or not out[-1].strip())):
            continue
        out.append(line)
    while out and not out[-1].strip():
        out.pop()
    return "\n".join(out)


def read_source(source, history=False):
    """What one source gives: {lang, program, verdict, exit, output}. A source is one the project already checks and runs:

    - `docs/guide/PAGE.md#n`, the n-th `fortis` block of a documentation page (the first without `#n`), which the docset check
      judges. An accepted program is shown without its markers and whole-line comments. A rejected one is shown whole, so the
      line numbers in what the checker says are the ones beside the code. `output` is the `output` block after it.
    - `examples/showcase/….ft`, a showcase program or a module of a showcase package, which the showcase check judges.
      `output` is the `.stdout` file beside it, where there is one.
    - `examples/showcase/…/project.yaml`, a showcase package's manifest.
    - `reference/templates/….ft`, a module that `fortis new` writes, which the showcase check judges too.
    - with HISTORY, for the timeline: a program that a release's notes show, `docs/releases/VERSION.md#n`, whatever its mark.

    `after` has the first block of each other language that stands between a documentation block and the next program."""
    page, _, number = source.partition("#")
    path = os.path.join(ROOT, page)
    if not os.path.exists(path):
        fail(f"the example source {page} does not exist")
    with open(path, encoding="utf-8") as fh:
        text = fh.read()
    found = {"lang": "fortis", "verdict": "accept", "exit": 0, "output": None, "after": {}}
    if page.startswith(SHOWCASE) and page.endswith("/project.yaml"):
        return {**found, "lang": "yaml", "program": text.rstrip("\n")}
    if page.startswith((SHOWCASE, TEMPLATES)) and page.endswith(".ft"):
        pinned = path[:-3] + ".stdout"
        if os.path.exists(pinned):
            with open(pinned, encoding="utf-8") as fh:
                found["output"] = fh.read().rstrip("\n")
        return {**found, "program": without_comments(text.split("\n"))}
    if not page.endswith(".md"):
        fail(f"{source}: an example comes from a documentation block or from {SHOWCASE}")
    every = fences(text)
    blocks = [b for b in every if b["lang"] == "fortis"]
    if len(blocks) < int(number or 1):
        fail(f"{page} has {len(blocks)} fortis blocks, not {number or 1}")
    b = blocks[int(number or 1) - 1]
    verdict, _, status, error = judge_marker(b["lines"][0] if b["lines"] else "")
    if (error or verdict == "illustrative") and not (history and page.startswith("docs/releases/")):
        fail(f"{source}: {error or 'an illustrative block is not a program'}")
    shown, after = b.get("next"), {}
    for other in (o for o in every if b["open"] < o["open"] < (blocks[int(number or 1)]["open"] if int(number or 1) < len(blocks) else len(text))):
        after.setdefault(other["lang"], "\n".join(other["lines"]))
    return {**found, "after": after, "verdict": verdict, "exit": status, "output": "\n".join(shown["lines"]) if shown and shown["lang"] == "output" else None,
            "program": "\n".join(b["lines"]) if verdict == "reject" else without_comments(b["lines"])}


def extract_program(source):
    """The program of one source, exactly as the site shows it."""
    return read_source(source)["program"]


def same_hash(entry, part, checking):
    """The program of one part of an example, checked against the hash its notes were written for."""
    found = read_source(part["source"])
    sha = hashlib.sha256(found["program"].encode("utf-8")).hexdigest()
    if sha != part["sha256"]:
        print(f"FAIL example {entry['id']}: the program extracted from {part['source']} has SHA-256 {sha}, "
              f"not the {part['sha256']} recorded in website/src/notes.json. The example's notes (and this "
              f"hash) need reviewing before the site can build; nothing stale is shipped.")
        if not checking and os.path.isdir(DIST):
            shutil.rmtree(DIST)
        sys.exit(1)
    text = [""] + found["program"].split("\n")
    for n in part.get("breathe", []):
        if not 2 <= n < len(text) or not text[n].strip() or not text[n - 1].strip():
            fail(f"example {entry['id']}: {part['file']} has room above line {n}, which is not between two lines of code")
    return {"file": part["file"], "source": part["source"], "sha256": sha, "breathe": set(part.get("breathe", [])), **found}


def load_examples(checking):
    """The examples of notes.json, in its order, each entry with what its sources give:

    - `parts`, its files in order ({file, source, sha256, lang, program, …}; `file` and `source` name the first, `files` the rest);
    - `output`, what it prints or what the checker says (the source's own, or the showcase file `output_from` names), or null;
    - `run`, what the reader does with it: `run`, `test` (a program with tests that prints nothing) or `check` (a rejected one)."""
    notes = json.load(open(os.path.join(SRC, "notes.json"), encoding="utf-8"))
    out, seen = [], set()
    for entry in notes:
        wrong = f"example {entry.get('id')}: "
        if not re.fullmatch(r"[a-z][a-z0-9-]*", entry["id"]) or entry["id"] in seen:
            fail(wrong + "an id is lower-case words joined by `-`, used once: it is the example's address")
        seen.add(entry["id"])
        parts = [same_hash(entry, part, checking) for part in [entry] + entry.get("files", [])]
        first = parts[0]
        if not 3 <= len(entry["notes"]) <= 7:
            fail(wrong + f"{len(entry['notes'])} notes; a program has three to seven")
        for note in entry["notes"]:
            part = next((p for p in parts if p["file"] == note.get("file", first["file"])), None)
            if part is None or not note["lines"] or not set(note["lines"]) <= set(range(1, len(part["program"].split("\n")) + 1)):
                fail(wrong + f"the note \"{note['title']}\" names lines that its file does not have")
        if entry["chapter"].partition("#")[0] not in rendered_pages():
            fail(wrong + f"{entry['chapter']} is not a page of the documentation")
        output = first["output"]
        if "output_from" in entry:
            if not entry["output_from"].startswith(SHOWCASE):
                fail(wrong + f"output_from names a file the showcase check holds, under {SHOWCASE}")
            output = open(os.path.join(ROOT, entry["output_from"]), encoding="utf-8").read().rstrip("\n")
        held_exchange(entry)
        run = "check" if first["verdict"] == "reject" else "run" if output is not None or "exchange" in entry else "test"
        if (run == "check" and output is None) or (run == "test" and not any(has_tests(p["program"]) for p in parts)):
            fail(wrong + "there is nothing to show beside the program: no output, no tests and no exchange")
        out.append({**entry, "parts": parts, "program": first["program"], "output": output, "run": run,
                    "exit": None if "exchange" in entry else first["exit"]})
    return out


def held_exchange(entry):
    """Holds each request and response that an example shows to the test that makes it: the test's source has the request on
    one line, and on it or the three after it the status and the body it expects."""
    if "exchange" not in entry:
        return
    lines = extract_program(entry["exchange"]["held_by"]).split("\n")
    for step in entry["exchange"]["steps"]:
        wanted = [f'"{step["method"]}", "{step["path"]}"'] + ([json.dumps(step["body"])] if "body" in step else [])
        expected = [f'.status == {step["status"]}'] + ([json.dumps(step["answer"])] if "answer" in step else [])
        if not any(all(w in line for w in wanted) and all(x in "\n".join(lines[i:i + 4]) for x in expected) for i, line in enumerate(lines)):
            fail(f"example {entry['id']}: {entry['exchange']['held_by']} does not test {step['method']} {step['path']} as it is shown")


def rendered_pages():
    """The documentation pages the website publishes: each is rendered to HTML and copied as raw Markdown."""
    return docsite.doc_pages() + [p for p in PUBLISHED_SPECS + EXTRA_RENDER
                                  if os.path.exists(os.path.join(ROOT, p))]


PUBLISHED = frozenset(rendered_pages()) | {p[:-3] + ".html" for p in rendered_pages()}


def excluded_path(rel):
    """Whether a repository path is excluded from the site: a planning or internal document. Anything under
    docs/ that is not a published documentation page is internal; repository files a published page links to
    (library sources, schemas, the LICENSE, tools, directories) are copied as the documentation site always
    has."""
    rel = rel.rstrip("/")
    if rel in EXCLUDED_FILES or rel.startswith(EXCLUDED_PREFIXES):
        return True
    return rel.startswith("docs/") and rel not in PUBLISHED


def record_rewrite(where, page, link, action):
    """One entry of the build log of link rewrites."""
    REWRITES.append((where, page, link, action))


def page_url(page, markdown=False):
    """Where a repository documentation page is published: `/docs/guide/tour.html`, and `/docs/guide/` for the guide's README."""
    if markdown or page not in rendered_pages():
        return "/docs/" + docsite.address(page)
    return re.sub(r"(?<=/)index\.html$", "", "/docs/" + docsite.address(page[:-3] + ".html"))


def moved_pages():
    """{old: new} for each page whose address was the repository's path until v1.0.1: `docs/guide/tour.html` is now
    `guide/tour.html`. Both are from /docs/."""
    old = [p[:-3] + ".html" for p in rendered_pages()]
    return {p: docsite.address(p) for p in old if docsite.address(p) != p}


def moved_html(old, new):
    """The page at an old address: it sends the reader on, to the same heading. Without a script it can send them only to the page."""
    target = re.sub(r"(?<=/)index[.]html$", "", posixpath.relpath(new, posixpath.dirname(old)))
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>This page has moved</title>
<link rel="canonical" href="{SITE}/docs/{re.sub(r"(?<=/)index[.]html$", "", new)}">
<script>location.replace("{target}" + location.search + location.hash)</script>
<noscript><meta http-equiv="refresh" content="0; url={target}"></noscript>
</head>
<body><p>This page has moved to <a href="{target}">its new address</a>.</p></body>
</html>
"""


class WebsiteLinker(docsite.Linker):
    """The documentation site's Linker, restricted to the published pages: a link to an excluded document is
    rewritten to the closest published page (LINK_REWRITES) or, where no published page corresponds, to plain
    text keeping the link's words. Every rewrite is recorded for the build log; the sources are never edited."""

    def href(self, page, target):
        if re.match(r"^[a-z]+:", target):
            return target
        path, _, anchor = target.partition("#")
        if not path:
            return f"#{anchor}"
        # a page and its link are `/` paths, kept so on every host: excluded_path and LINK_REWRITES read them (D-2200)
        full = posixpath.normpath(posixpath.join(posixpath.dirname(page), path))
        if not excluded_path(full):
            return super().href(page, target)
        repl = LINK_REWRITES.get(full)
        if repl:
            record_rewrite("html", page, f"({target})", repl)
            return self.rel(page, repl[:-3] + ".html")        # the excluded document's own anchor goes with it
        record_rewrite("html", page, f"({target})", "plain text")
        return PLAIN_HREF

    def autolink(self, page, text, keep):
        def cite(m):
            doc = m.group(1)
            path = docsite.SPECS[doc]
            parts = re.split(r"(,\s*|\s+and\s+)", m.group(2))
            out = []
            for k, part in enumerate(parts):
                if k % 2:
                    out.append(part)
                    continue
                sec = self.sections[doc].get(part) if doc in self.sections else None    # a document not in the checkout
                label = f"{doc} {part}" if k == 0 else part
                if sec and page != path:
                    if excluded_path(path):
                        # a citation of the Delivery Programme: the words stay, the link goes
                        record_rewrite("html", page, f'citation "{label}"', "plain text")
                        out.append(label)
                    else:
                        out.append(keep(f'<a class="cite" href="{self.rel(page, path[:-3] + ".html", sec[2])}">{label}</a>'))
                else:
                    out.append(label)
            return "".join(out)

        text = docsite.CITE.sub(cite, text)

        def rule(m):
            rid = m.group(1)
            doc = {"LANG": "docs/Fortis_Language_Reference.md", "PROG": "docs/Fortis_Delivery_Programme.md",
                   "PLAT": "docs/Fortis_Platform_Specification.md"}[rid.split("-")[0]]
            if excluded_path(doc):
                # a PROG-… rule ID names a row of the Delivery Programme: the ID stays as words
                record_rewrite("html", page, f"rule ID {rid}", "plain text")
                return rid
            if doc == page:
                return keep(f'<a class="rule" href="#{rid}">{rid}</a>')
            return keep(f'<a class="rule" href="{self.rel(page, doc[:-3] + ".html", rid)}">{rid}</a>')

        return self.link_codes(page, docsite.RULE_ID.sub(rule, text), keep)


class WebsitePage(docsite.Page):
    """The documentation site's Page with the plain-text rewrites applied: an anchor whose href is the sentinel
    becomes its label, so a link to an excluded document with no published replacement keeps its words and no
    link dangles."""

    def render(self, text):
        body = super().render(text)
        return re.sub(rf'<a href="{PLAIN_HREF}">((?:[^<]|<(?!/a>))*)</a>', lambda m: m.group(1), body)


class WebsiteShell(docsite.Shell):
    """The website's head, header and footer around a page of the documentation, with the documentation's search in the header."""
    styles = ("style.css",)

    def known(self, href):
        return href.startswith(("/", SITE + "/") + EXTERNAL_OK)             # the website's own check resolves these

    def head(self, page, title, root, assets):
        if page:
            path, about, markdown = page_url(page), first_sentence(page), page_url(page, markdown=True)
        else:
            front = title == "Documentation"
            path, markdown = "/docs/" + ("" if front else docsite.address(title)), None
            about = "The documentation of Fortis: a tour, the guide to the language, error codes explained, the core library and the specification." if front \
                else f"The folder {title} of the Fortis repository."
        sheets = "".join(f'<link rel="stylesheet" href="{root}/{assets[s]}">\n' for s in self.styles)
        # a page that a pointer rests on is fetched before it is asked for
        ahead = '<script type="speculationrules">{"prefetch":[{"where":{"href_matches":"/docs/*"},"eagerness":"moderate"}]}</script>\n'
        return site_head(f"{title} | Fortis docs", about, path, styles=("site.css",), markdown=markdown).replace("</head>", sheets + ahead + "</head>")

    def header(self, root):
        return site_header("docs", extra=docsite.FIND)

    def footer(self, root, assets):
        return site_footer() + "\n" + "\n".join(f'<script src="{root}/{assets[s]}"></script>' for s in self.scripts)


def render_docs(out):
    """The offline documentation site under `out/docs/`, from the documentation site's own renderer over the
    published pages only: the planning and internal documents are not rendered, not copied and not linked."""
    docs_out = os.path.join(out, "docs")
    saved = (docsite.SPEC_PAGES, docsite.pages, docsite.Linker, docsite.Page, docsite.SHELL)
    docsite.SPEC_PAGES = list(PUBLISHED_SPECS)
    docsite.pages = rendered_pages
    docsite.Linker = WebsiteLinker
    docsite.Page = WebsitePage
    docsite.SHELL = WebsiteShell()
    try:
        built, sections, blocks, highlighted = docsite.render_site(docs_out)
        problems, n = docsite.check_links(docs_out)
    finally:
        docsite.SPEC_PAGES, docsite.pages, docsite.Linker, docsite.Page, docsite.SHELL = saved
    missing = [p for p in rendered_pages() if not os.path.exists(os.path.join(docs_out, docsite.address(p[:-3] + ".html")))]
    for p in missing:
        print(f"FAIL {p}: a published page was not rendered")
    # the specification's own references to outside sources are not this site's links (as site.py treats them)
    spec_external = [p for p in problems if p[2] == "external link" and p[0].startswith("reference/")]
    problems = [p for p in problems if p not in spec_external]
    for page, href, why in problems:
        print(f"FAIL {page}: {href}: {why}")
    if missing or problems:
        fail(f"the documentation site did not build ({len(missing)} pages missing, {len(problems)} broken links)")
    if blocks != highlighted:
        fail(f"{blocks - highlighted} Fortis blocks were not highlighted by fortisc view "
             f"(the documentation site needs compiler/target/release/fortisc)")
    print(f"website: documentation site: {len(built)} pages, {sections} searchable sections, {blocks} Fortis "
          f"blocks ({highlighted} highlighted), {n} links checked, {len(spec_external)} external links in the "
          f"specification (not followed)")


def rewrite_markdown_links(page, text, where=docsite.address):
    """The Markdown of a published page as published beside its HTML: every link to an excluded document is
    rewritten exactly as in the HTML (to the closest published page's Markdown, or to plain text keeping the
    words), and every other leads to its file's place, which WHERE gives; the source in the repository is never edited."""
    base, here = posixpath.dirname(page), posixpath.dirname(where(page))

    def link(m):
        label, target = m.group(1), m.group(2)
        if re.match(r"^[a-z]+:", target):
            return m.group(0)
        path, _, anchor = target.partition("#")
        if not path:
            return m.group(0)
        full = posixpath.normpath(posixpath.join(base, path))
        if not excluded_path(full):
            new = posixpath.relpath(where(full), here or ".")
            return m.group(0) if new == posixpath.normpath(path) else f"[{label}]({new}{'#' + anchor if anchor else ''})"
        repl = LINK_REWRITES.get(full)
        if repl:
            new = posixpath.relpath(where(repl), here or ".")
            record_rewrite("md", page, f"[{label}]({target})", new)
            return f"[{label}]({new})"
        record_rewrite("md", page, f"[{label}]({target})", "plain text")
        return label

    out, fence = [], None
    for line in text.split("\n"):
        s = line.strip()
        if fence:
            if s == fence:
                fence = None
            out.append(line)
            continue
        fm = re.match(r"^(`{3,}|~{3,})", s)
        if fm:
            fence = fm.group(1)
            out.append(line)
            continue
        # only outside fenced and inline code, where `f[Int](x)` is code; a link's words may hold code
        out.append(re.sub(r"`+[^`]*`+|\[((?:[^\]`]|`[^`]*`)+)\]\(([^)\s]+)\)", lambda m: link(m) if m.group(2) else m.group(0), line))
    return "\n".join(out)


def rewrite_log():
    """Print the build log of link rewrites, and keep it in build/website-rewrites.json."""
    if not REWRITES:
        return
    counts = Counter(REWRITES)
    print(f"website: {sum(counts.values())} link rewrites: published pages linked documents the site excludes; "
          f"the sources are not edited, every rewrite is here:")
    for (where, page, link, action), n in sorted(counts.items()):
        print(f"  rewrite [{where}] {page}: {link} -> {action}" + (f" (x{n})" if n > 1 else ""))
    os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
    json.dump([{"where": w, "page": p, "link": l, "action": a, "count": n}
               for (w, p, l, a), n in sorted(counts.items())],
              open(os.path.join(ROOT, "build", "website-rewrites.json"), "w", encoding="utf-8", newline=""), indent=1)


# ---------------------------------------------------------------------------------------------------------------
# the landing page
# ---------------------------------------------------------------------------------------------------------------

def palette():
    """The documentation's syntax colours as the landing page's CSS, taken from docs/site/style.css so that there is one
    palette: its variables for each theme, the rules that use them, and the dark ones again for a part of the page that is
    dark in both themes (`.night`)."""
    css = open(os.path.join(ROOT, "docs", "site", "style.css"), encoding="utf-8").read()
    themes = re.findall(r"^\s*(:root[^{,]*) \{(.*?)\}", css, re.S | re.M)
    if [selector for selector, _ in themes] != [":root", ':root:not([data-theme="light"])', ':root[data-theme="dark"]']:
        fail("docs/site/style.css does not have the three theme blocks the landing page takes its syntax colours from")
    light, system, dark = ("".join(re.findall(r"--(?:t-[\w-]+|accept|reject): [^;]+;", body)) for _, body in themes)
    rules = re.findall(r"^(?:\.t-\w+|:not\(pre\) > code :is\([^)]*\)) \{[^}]*\}$", css, re.M)
    return "\n".join([f":root {{{light}}}", f'@media (prefers-color-scheme: dark) {{:root:not([data-theme="light"]) {{{system}}}}}',
                      f':root[data-theme="dark"], .night {{{dark}}}', *rules])


def highlighted(part):
    """The lines of a program as the documentation highlights them (highlight.py, as site.py uses it)."""
    markup = docsite.highlight.block(part["lang"], part["program"])
    if markup is None or docsite.highlight.plain(markup) != part["program"]:
        fail(f"{part['source']}: the documentation's highlighter does not give this program back whole")
    return markup.split("\n")


def prose(text):
    """A sentence of the notes as HTML: its `code` spans as the documentation shows them."""
    parts = re.split(r"`([^`]+)`", text)
    return "".join(html.escape(p, quote=False) if k % 2 == 0 else f"<code>{docsite.highlight.inline(p) or html.escape(p, quote=False)}</code>"
                   for k, p in enumerate(parts))


def line_id(example, part, n):
    return f"{example['id']}-L{n}" if part is example["parts"][0] else f"{example['id']}-{part['file'].partition('.')[0]}-L{n}"


def reading_html(example):
    """The hero's line of code, with what each marked word tells a reader under it, as a compiler labels a line: the words are
    found in the line, so the labels stand under them whatever the line says."""
    part, reading = example["parts"][0], example["reading"]
    line = part["program"].split("\n")[reading["line"] - 1]
    labels = []
    for label in reading["labels"]:
        at = re.search(rf"(?<!\w){re.escape(label['on'])}", line)
        if not at:
            fail(f"example {example['id']}: line {reading['line']} has no `{label['on']}`")
        word = docsite.highlight.to_html(line, docsite.highlight.fortis(line))       # the word's own colours, cut from the line
        labels.append((at.start(), at.end(), label["says"], clip(word, at.start(), at.end())))
    if [l[0] for l in labels] != sorted(l[0] for l in labels):
        fail(f"example {example['id']}: the labels of a reading go from left to right")
    stems = "".join(f'<i style="--at:{at};--w:{end - at};--row:{len(labels) - k}"></i>' for k, (at, end, _, _) in enumerate(labels))
    rows = "".join(f'<li style="--at:{at};--row:{len(labels) - k}"><code>{word}</code> <span>{prose(says)}</span></li>'
                   for k, (at, _, says, word) in enumerate(labels))
    return (f'<div class="reading" style="--rows:{len(labels)}"><pre class="reading-line"><code>{typed(highlighted(part)[reading["line"] - 1])}</code></pre>'
            f'<div class="stems" aria-hidden="true">{stems}</div><ul class="labels">{rows}</ul></div>')


def typed(markup):
    """A highlighted line whose spans have the column they start at (`--c`), by which they appear one after another."""
    out, column = [], 0
    for tag, text, bare in re.findall(r'<span class="([^"]+)">([^<]*)</span>|([^<]+)', markup):
        out.append(f'<span class="{tag}" style="--c:{column}">{text}</span>' if tag else bare)
        column += len(html.unescape(text or bare))
    return "".join(out)


def clip(markup, start, end):
    """The characters from START to END of a highlighted line, with their spans."""
    out, at = [], 0
    for tag, text in re.findall(r'(?:<span class="([^"]+)">)?([^<]+)(?:</span>)?', markup):
        plain = html.unescape(text)
        piece = plain[max(0, start - at):max(0, end - at)]
        if piece:
            out.append(f'<span class="{tag}">{html.escape(piece, quote=False)}</span>' if tag else html.escape(piece, quote=False))
        at += len(plain)
    return "".join(out)


def part_html(example, part):
    """One file of an example. Its text is the program's, character for character: the line numbers are the stylesheet's, and a
    line that notes are about has their numbers (`data-n`)."""
    own = [(k, n["lines"]) for k, n in enumerate(example["notes"], 1) if n.get("file", example["file"]) == part["file"]]
    rows = []
    for no, markup in enumerate(highlighted(part), 1):
        about = " ".join(str(k) for k, lines in own if no in lines)
        anchor = f' id="{line_id(example, part, no)}"' if any(no == min(lines) for _, lines in own) else ""
        place = f' style="--i:{no}"' if no <= 45 else ""                     # its turn when the program appears
        rows.append(f'<span class="ln"{anchor}{f' data-n="{about}"' if about else ""}{place}{" data-air" if no in part["breathe"] else ""}>{markup}</span>')
    label = {"fortis": "Fortis", "yaml": "YAML"}[part["lang"]]
    first = f' id="{example["id"]}-code"' if part is example["parts"][0] else ""
    return (f'<div class="file"><p class="file-bar"><b>{part["file"]}</b><span>{label}, {len(rows)} lines</span>'
            f'<button class="copy" type="button" data-copy="{part["file"]}" hidden>Copy</button></p>'
            f'<pre tabindex="0" role="region" aria-label="{part["file"]}"><code{first}>{NL.join(rows)}</code></pre></div>')


def result_html(example):
    """What the example gives: its output, what the checker says about it, the requests its tests make, or that it is tests."""
    file = example["file"]
    where = "the interpreter, the VM and native code"
    if "exchange" in example:
        steps = "".join(f'<span class="ask">{s["method"]} {s["path"]}{"  " + html.escape(s["body"], quote=False) if "body" in s else ""}</span>\n'
                        f'<span class="answer">{s["status"]}{"  " + html.escape(s["answer"], quote=False) if "answer" in s else ""}</span>\n'
                        for s in example["exchange"]["steps"])
        return result_box("Requests and answers", "", steps.rstrip("\n"), f"From the service's own tests, which run on {where}.")
    if example["run"] == "check":
        text = docsite.highlight.to_html(example["output"], docsite.highlight.record(example["output"]))
        entries = docsite.error_entries(rendered_pages())
        text = docsite.CODE_ID.sub(lambda m: f'<a href="{page_url(entries[m.group(0)])}#{m.group(0)}">{m.group(0)}</a>' if m.group(0) in entries
                                   else m.group(0), text)
        first = text.partition("\n")[0]
        if example["parts"][0]["after"].get("json"):
            return (f'<div class="result"><p class="result-bar"><b>What the checker says, for two readers</b></p>{site_pages.two_readers(own_names(), "both", "mistake")}'
                    + "".join(f'<p class="result-note">The guide explains {link}. Both checkers must report it on this line.</p>' for link in re.findall(r"<a [^>]+>E-[^<]+</a>", first)) + "</div>")
        return result_box("What the checker says", f"fortis check --format text {file}", text, "Both checkers must report this code on this line.")
    if example["run"] == "test":
        # what `fortis test` prints is a record for each test: the page names the tests, and shows no output that is not one
        names = [n for part in example["parts"] for n in re.findall(r'^\s*(?:test|property) "([^"]+)"', part["program"], re.M)]
        count = f"{len(names)} tests" if len(names) > 1 else "1 test"
        return (f'<div class="result"><p class="result-bar"><b>{count}</b><code>{example.get("command", f"fortis test {file}")}</code></p><ul class="tests">'
                + "".join(f"<li>{html.escape(n, quote=False)}</li>" for n in names) + f'</ul><p class="result-note">{"They pass" if len(names) > 1 else "It passes"} on {where}.</p></div>')
    command = example.get("command", f"fortis run {file}")
    ends = f" It ends with status {example['exit']}." if example["exit"] else ""
    status = f"The same output from {where}.{ends}" if command.startswith("fortis run") else "Both toolchains must print exactly this."
    return result_box("Output", command, html.escape(example["output"], quote=False), status)


def result_box(title, command, body, status):
    command = f"<code>{command}</code>" if command else ""
    return (f'<div class="result"><p class="result-bar"><b>{title}</b>{command}</p>'
            f'<pre tabindex="0" role="region" aria-label="{title}"><code>{body}</code></pre><p class="result-note">{status}</p></div>')


def lines_label(example, note):
    where = f"{note['file']}, " if "file" in note and note["file"] != example["file"] else ""
    return f"{where}{'line' if len(note['lines']) == 1 else 'lines'} {fmt_lines(note['lines'])}"


def example_html(example, before=None, after=None, heading="h3"):
    """One example: its title and why, its files, what it gives, its notes, its chapter, and its neighbours in the index."""
    notes = []
    for k, note in enumerate(example["notes"], 1):
        part = next(p for p in example["parts"] if p["file"] == note.get("file", example["file"]))
        notes.append(f'<li data-n="{k}"><a href="#{line_id(example, part, min(note["lines"]))}"><b>{html.escape(note["title"], quote=False)}</b> '
                     f'<small>{lines_label(example, note)}</small></a><p>{prose(note["text"])}</p></li>')
    page, _, anchor = example["chapter"].partition("#")
    chapter = page_url(page) + (f"#{anchor}" if anchor else "")
    source = page_url(example["source"].partition("#")[0]) if example["source"].partition("#")[0] in rendered_pages() else None
    links = f'<a href="{chapter}">Read the chapter: {html.escape(docsite.title_of(page), quote=False)}</a>'
    links += f'<a href="/examples/{example["id"]}.md">This example as Markdown</a>'
    if source and source.partition("#")[0] != page_url(page):
        links += f'<a href="{source}">Where it comes from</a>'
    turn = "".join(f'<a class="{side}" href="/examples/{e["id"]}/"><small>{word}</small>{html.escape(e["title"], quote=False)}</a>'
                   for side, word, e in (("prev", "Previous", before), ("next", "Next", after)) if e)
    return (f'<article class="ex" id="example-{example["id"]}" aria-labelledby="title-{example["id"]}">'
            f'<div class="ex-head"><{heading} class="ex-title" id="title-{example["id"]}">{html.escape(example["title"], quote=False)}</{heading}><p>{prose(example["why"])}</p>'
            f'<a class="to-notes" href="#notes-{example["id"]}">Go to the {len(notes)} notes</a></div>'
            f'<div class="ex-body"><div class="ex-code">{"".join(part_html(example, p) for p in example["parts"])}{result_html(example)}</div>'
            f'<div class="ex-notes" id="notes-{example["id"]}"><ol aria-label="Notes on {example["file"]}">{"".join(notes)}</ol></div></div>'
            f'<p class="ex-links">{links}</p>{f"""<nav class="ex-turn" aria-label="Next and previous example">{turn}</nav>""" if turn else ""}</article>')


def by_group(examples):
    """The examples by group, and in the order of notes.json within one: an entry added at the end of the file stands with its group."""
    order = list(dict.fromkeys(e["group"] for e in examples))
    return sorted(examples, key=lambda e: order.index(e["group"]))


def examples_nav(examples, current=None):
    """The index of the examples, by group: a link to the page of each."""
    here = lambda e: ' aria-current="page"' if e["id"] == current else ""
    groups = {}
    for e in examples:
        groups.setdefault(e["group"], []).append(e)
    return "".join(f'<div class="group"><p>{html.escape(g, quote=False)}</p><ul>'
                   + "".join(f'<li><a href="/examples/{e["id"]}/"{here(e)}>{html.escape(e["title"], quote=False)}</a></li>' for e in members)
                   + "</ul></div>" for g, members in groups.items())


def filled(body, examples):
    """The home page with its marks filled in: the first screen's line, a few of the examples, their number, one record for its two readers,
    and each `{{line ID N "TEXT"}}`, line N of an example, which must hold TEXT (so a moved line is noticed)."""
    by_id = {e["id"]: e for e in examples}

    def line(m):
        name, n, text = m.group(1), int(m.group(2)), html.unescape(m.group(3))
        part = by_id[name]["parts"][0] if name in by_id else fail(f"the landing page shows a line of {name}, which is no example")
        shown = part["program"].split("\n")[n - 1] if n <= len(part["program"].split("\n")) else ""
        if text not in shown:
            fail(f"the landing page shows line {n} of {name} for `{text}`, and the line is `{shown.strip()}`")
        return f"<code>{highlighted(part)[n - 1].strip()}</code>"

    chosen = re.search(r"\{\{featured ([\w -]+)\}\}", body)
    first = [by_id[name] if name in by_id else fail(f"the landing page features {name}, which is no example") for name in chosen.group(1).split()]
    links = "".join(f'<li><a href="#example-{e["id"]}">{html.escape(e["title"], quote=False)}</a></li>' for e in first)
    marks = {"{{reading}}": reading_html(next(e for e in examples if "reading" in e)), "{{chosen nav}}": f"<ul>{links}</ul>",
             chosen.group(0): "\n".join(example_html(e) for e in first), "{{number}}": str(len(examples)), "{{two text}}": site_pages.two_readers(own_names(), "text"),
             "{{change v0.0.2}}": site_pages.one_change(own_names(), "v0.0.2")}
    for mark, text in marks.items():
        if mark not in body:
            fail(f"website/src/index.html has no {mark}")
        body = body.replace(mark, text)
    body = re.sub(r'\{\{line ([\w-]+) (\d+) "([^"]+)"\}\}', line, body)
    body = site_pages.commands(own_names(), body)
    left = re.search(r"\{\{[a-z][^}]*\}\}", re.sub(r'<article class="ex".*?</article>', "", body, flags=re.S))
    if left:
        fail(f"website/src/index.html has a mark the build does not know: {left.group(0)}")
    return body


# ---------------------------------------------------------------------------------------------------------------
# what every page has: the head, the header with its menu, and the footer. The documentation's pages use these too.
# ---------------------------------------------------------------------------------------------------------------

FONTS = ("https://fonts.googleapis.com/css2?family=Zilla+Slab:wght@500;600;700&family=Instrument+Sans:wght@400;500;600"
         "&family=IBM+Plex+Mono:wght@400;500;600&display=swap")
PAY = "docs/guide/13-observation.md#10"       # the program whose log and failure the site shows in both their forms
# the site's main pages, in the header's order: key, name, address (a documentation page by its source), what the menu says of it
NAV = [("docs", "Docs", "/docs/", "The guide, the tour and the reference"),
       ("examples", "Examples", "/examples/", "Programs with a reviewer’s notes"),
       ("why", "Why Fortis", "/why/", "What you can see without running it"),
       ("versions", "Versions", "/versions/", "What each one changed, line by line"),
       ("start", "Get started", "/start/", "Build the tools, run a program, ship it")]
# the theme the reader chose, before the page is drawn, under the docs' key (docs/site/theme.js)
SHARED = ("site.css", "pages.css", "site.js", "pages.js", "field.js")                 # published under /assets/, each by its hash (asset_url)
EARLY = ("<script>document.documentElement.classList.add('js');try{const kept=localStorage.getItem('fortis-theme');"
         "if(kept==='light'||kept==='dark')document.documentElement.dataset.theme=kept}catch{}</script>")


def site_source(name):
    """A shared file of website/src as it is published: site.css has the documentation's palette in it."""
    text = open(os.path.join(SRC, name), encoding="utf-8").read()
    return text.replace("/*{{palette}}*/", palette())


def asset_url(name):
    """The address of a shared style sheet or script. Its name has its content's hash, so a page never meets an old one."""
    stem, _, kind = name.rpartition(".")
    return f"/assets/{stem}-{hashlib.sha256(site_source(name).encode('utf-8')).hexdigest()[:8]}.{kind}"


def site_href(address):
    """A main page's address: a documentation page is named by its source."""
    return page_url(address) if address.endswith(".md") else address


def site_head(title, description, path, styles=("site.css", "pages.css"), image="/assets/og.png", markdown=None, data=None):
    """The head of a page at PATH: its title and description, for a browser, a search engine and a shared link."""
    words, shown = html.escape(title, quote=True), html.escape(description, quote=True)
    return "\n".join([
        "<!doctype html>", '<html lang="en">', "<head>", '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">',
        f"<title>{words}</title>", f'<meta name="description" content="{shown}">', f'<link rel="canonical" href="{SITE}{path}">',
        '<meta property="og:type" content="website">', '<meta property="og:site_name" content="Fortis">',
        f'<meta property="og:title" content="{words}">', f'<meta property="og:description" content="{shown}">',
        f'<meta property="og:url" content="{SITE}{path}">', f'<meta property="og:image" content="{SITE}{image}">',
        '<meta property="og:image:width" content="1200">', '<meta property="og:image:height" content="630">',
        '<meta name="twitter:card" content="summary_large_image">', f'<meta name="twitter:title" content="{words}">',
        f'<meta name="twitter:description" content="{shown}">', f'<meta name="twitter:image" content="{SITE}{image}">',
        '<link rel="icon" href="/assets/favicon.ico" sizes="16x16 32x32">', '<link rel="apple-touch-icon" href="/assets/apple-touch-icon.png">',
        '<link rel="manifest" href="/manifest.webmanifest">', *([f'<link rel="alternate" type="text/markdown" href="{markdown}">'] if markdown else []),
        EARLY, f'<link rel="stylesheet" href="{html.escape(FONTS)}">', *[f'<link rel="stylesheet" href="{asset_url(s)}">' for s in styles],
        *([f'<script type="application/ld+json">\n{json.dumps(data, indent=1)}\n</script>'] if data else []), "</head>"])


def site_header(current="", extra=""):
    """The header and the narrow screen's menu. CURRENT is the key of the main page this page belongs to; EXTRA goes before the
    theme (the documentation's search)."""
    logo = '<img src="/assets/logo-256.png" alt="" width="36" height="36">'

    def link(key, name, address, says, menu=False):
        here = ' aria-current="page"' if key == current else ""
        kind = "" if menu else ' class="docs-link keep"' if key == "docs" else ' class="keep"' if key == "examples" else ""
        return f'<a{kind} href="{site_href(address)}"{here}>{name}{f"<small>{says}</small>" if menu else ""}</a>'

    toggle = '<button class="menu-toggle{}" type="button" {}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{}"/></svg></button>'
    themes = "".join(f'<label><input class="sr-only" type="radio" name="menu-theme" value="{v}"{" checked" if v == "system" else ""}><span>{v.capitalize()}</span></label>'
                     for v in ("system", "light", "dark"))
    return "\n".join([
        '<a class="skip" href="#main">Skip to content</a>',
        f'<header class="bar" id="top"><div class="wrap"><a class="brand" href="/" aria-label="Fortis home">{logo}Fortis</a>',
        f'<nav aria-label="Main">{"".join(link(*entry) for entry in NAV)}</nav>{extra}',
        '<label class="theme"><span>Theme</span><select id="theme" aria-label="Colour theme"><option value="system">System</option><option value="light">Light</option>'
        '<option value="dark">Dark</option></select></label>',
        toggle.format("", 'aria-expanded="false" aria-controls="menu" aria-label="Open the menu"', "M4 7h16M4 12h16M4 17h16") + "</div></header>",
        '<div class="menu" id="menu" role="dialog" aria-modal="true" aria-label="Menu" inert><div class="wrap">',
        f'<div class="menu-top"><a class="brand" href="/" aria-label="Fortis home">{logo}Fortis</a>'
        + toggle.format(" menu-close", 'aria-label="Close the menu"', "m6 6 12 12M18 6 6 18") + "</div>",
        f'<nav class="menu-links" aria-label="Menu">{"".join(link(*entry, menu=True) for entry in NAV)}'
        f'<a href="{page_url("docs/agent/README.md")}">For agents<small>The same documentation, written for coding agents</small></a></nav>',
        f'<fieldset class="menu-themes"><legend>Theme</legend><div>{themes}</div></fieldset></div></div>'])


def site_footer(scripts=("site.js",)):
    """The footer, the line that tells a screen reader what changed, and the scripts."""
    links = [(name, site_href(address)) for _, name, address, _ in NAV]
    links += [("Release notes", page_url("docs/releases/v1.1.0.md")), ("For agents", page_url("docs/agent/README.md")), ("llms.txt", "/llms.txt"), ("Source on GitHub", REPOSITORY),
              ("Who makes Fortis", "/#makers")]
    return "\n".join([
        '<footer class="foot"><div class="wrap"><a class="brand" href="/" aria-label="Fortis home"><img src="/assets/logo-256.png" alt="" width="36" height="36">Fortis</a>',
        f'<nav aria-label="Footer">{"".join(f"""<a href="{href}">{name}</a>""" for name, href in links)}</nav>',
        '<p>Developed by Pickering Technologies Ltd. Released under the MIT License.</p></div></footer>',
        '<p class="sr-only" id="said" role="status" aria-live="polite"></p>', *[f'<script src="{asset_url(s)}"></script>' for s in scripts]])


def site_page(main, *, title, description, path, current="", scripts=("site.js", "pages.js"), **head):
    """A whole page of the website around its MAIN."""
    return "\n".join([site_head(title, description, path, **head), "<body>", site_header(current), main, site_footer(scripts), "</body>", "</html>", ""])


def linked(body, name):
    """A page's source with its links to documentation sources (`docs/guide/tour.md#heading`) made addresses."""
    def link(m):
        page, anchor = m.group(1), m.group(2) or ""
        if page in rendered_pages():
            return f'href="{page_url(page)}{anchor}"'
        repl = LINK_REWRITES.get(page) if excluded_path(page) else None
        if not repl:
            fail(f"website/src/{name} links {page}, which the site does not publish")
        record_rewrite("landing", f"website/src/{name}", f'href="{page}{anchor}"', page_url(repl))
        return f'href="{page_url(repl)}"'
    return re.sub(r'href="((?!/)[^"#]+\.md)(#[^"]*)?"', link, body)


def landing_html(examples):
    body = filled(linked(open(os.path.join(SRC, "index.html"), encoding="utf-8").read(), "index.html"), examples)
    ld = {"@context": "https://schema.org", "@type": "ComputerLanguage", "name": "Fortis", "url": SITE + "/",
          "description": DESCRIPTION, "version": "1.1.0", "license": "https://spdx.org/licenses/MIT.html",
          "publisher": {"@type": "Organization", "name": "Pickering Technologies Ltd"},
          "codeRepository": REPOSITORY}
    return site_page(body, title="Fortis: AI-written code people can review", description=DESCRIPTION, path="/", markdown="/index.md", data=ld,
                     scripts=("site.js", "pages.js", "field.js"))


def own_names():
    """This module's names, for site_pages.py, whose functions make the other pages from them."""
    return types.SimpleNamespace(**globals())


def other_pages(examples):
    """{address: HTML} for the website's pages beside the home page."""
    return {path: site_page(main, title=title, description=description, path=path, current=key, markdown=markdown, image=social_image(path))
            for path, (main, title, description, key, markdown) in site_pages.pages(own_names(), examples).items()}


def social_image(path):
    """The address of the picture a shared link to a page shows."""
    return f"/assets/og/{path.strip('/').replace('/', '-')}.png"


# ---------------------------------------------------------------------------------------------------------------
# the generated text files
# ---------------------------------------------------------------------------------------------------------------

# pages whose first prose sentence is an example's, not the page's: a curated one-line description instead
DESCRIPTIONS = {
    "docs/agent/03-lexical.md": "The lexical rules of LR 3 by rule ID: names, keywords, literals, strings and "
                                "comments, with codes and corrections.",
    "docs/agent/05-statements.md": "The statement and expression rules of LR 5 by rule ID, with codes and "
                                   "corrections.",
    "docs/agent/09-classes.md": "The class, interface, mixin and enum rules of LR 9 by rule ID, with codes and "
                                "corrections.",
    "docs/agent/10-outcomes.md": "The outcome and failure rules of LR 10 by rule ID: declared errors, obligations "
                                 "and recovery, with codes and corrections.",
    "docs/agent/11-effects.md": "The effect and contract rules of LR 11 by rule ID: claims, capabilities and "
                                "noalloc, with codes and corrections.",
    "docs/agent/12-async.md": "The cleanup, async and concurrency rules of LR 12 by rule ID, with codes and "
                              "corrections.",
    "docs/agent/library.md": "The signatures of the core library package, generated from the declarations of "
                             "library/fortis.",
    "docs/releases/v0.0.1.md": "The v0.0.1 release notes: what the release ships, how it was checked and "
                               "reviewed, and what happens next.",
    "docs/releases/v0.1.0.md": "The v0.1.0 release: domain modelling, conversions, collections and text.",
    "docs/releases/v0.2.0.md": "The v0.2.0 release: checked effects and capabilities, property, snapshot and mutation tests.",
    "docs/releases/v0.3.0.md": "The v0.3.0 release: a JSON web service with configuration, secrets, authentication, "
                               "logs and metrics, served on all three backends.",
    "docs/releases/v0.3.1.md": "The v0.3.1 release: SQLite models, typed queries, linear transactions and database "
                               "readiness.",
    "docs/releases/v1.1.0.md": "The v1.1.0 release: install without compiling and start from fortis new; a service's "
                               "jobs, monitoring, OpenAPI document and uploads; fortis doc; list literals, regex blocks "
                               "and parameter coercions.",
    "docs/releases/v1.0.1.md": "The v1.0.1 release: a program limited to the hosts you name, container images, more programs "
                               "that check and build natively, and every error code explained.",
    "docs/releases/v1.0.0.md": "The v1.0.0 release: edition 1 and the stability promise, fortis migrate, blocking "
                               "work on OS threads natively, and v0.3 to v0.9 summarised.",
    "docs/releases/v0.0.2.md": "The v0.0.2 release notes: the reading release's seventeen changes, the decisions "
                               "for review, the defects fixed and how to migrate with fortis fmt.",
}


def first_sentence(page):
    """A one-line description of a page: the first sentence of its first substantive paragraph."""
    if page in DESCRIPTIONS:
        return DESCRIPTIONS[page]
    text = open(os.path.join(ROOT, page), encoding="utf-8").read()
    text = re.sub(r"^---\n.*?\n---\n", "", text, flags=re.S)
    paras, para, fence = [], [], None
    for l in text.split("\n"):
        s = l.strip()
        fm = re.match(r"^(`{3,}|~{3,})", s)
        if fence:
            if s == fence:
                fence = None
            continue
        if fm:
            if para:
                paras.append(para)
                para = []
            fence = fm.group(1)
            continue
        if not s or s.startswith(("#", ">", "|", "<!--")):
            if para:
                paras.append(para)
                para = []
            continue
        para.append(s)
    if para:
        paras.append(para)

    def plain_of(para):
        plain = html.unescape(re.sub(r"[`*]", "", re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", " ".join(para))))
        return re.sub(r"^(?:[-*+]|\d+[.)])\s+", "", plain)

    paras = [p for p in paras if not plain_of(p).startswith(("Agent mode.", "Human mode."))]
    plain = ""
    for bullet in (False, True):
        for para in paras:
            if bool(re.match(r"^(?:[-*+]|\d+[.)])\s+", para[0])) != bullet:
                continue
            candidate = plain_of(para)
            if len(candidate) >= 60:
                plain = candidate
                break
        if plain:
            break
    if not plain and paras:
        plain = plain_of(paras[0])
    m = re.search(r"(?<=\.)\s+", plain)
    return (plain[:m.end() - 1].strip() if m else plain)[:200]


def entry(title, url, desc):
    return f"- [{title}]({url})" + (f": {desc}" if desc else "")


def release_ladder():
    """The release ladder as the delivery plan's table states it: versions and what each lets you do. The plan
    is internal; llms.txt summarises its table inline and never links it. In a checkout without the plan (a
    maintainers' planning file), None: llms.txt leaves the ladder out."""
    import planning
    path = planning.optional(planning.RELEASES, "website", "the release ladder in llms.txt")
    if not path:
        return None
    text = open(path, encoding="utf-8").read()
    m = re.search(r"^## The ladder\n(.*?)(?=^## )", text, re.M | re.S)
    if not m:
        fail(f"{planning.RELEASES} has no `## The ladder` section to summarise in llms.txt")
    rows = re.findall(r"^\|\s*(v[\d.]+)\s*\|\s*([^|]+?)\s*\|", m.group(1), re.M)
    if not rows:
        fail(f"the release ladder table in {planning.RELEASES} is empty")
    return rows


def llms_txt(examples):
    pages = rendered_pages()
    agent = docsite.order("docs/agent/README.md", [p for p in pages if docsite.mode_of(p) == "agent"])
    human = docsite.order("docs/guide/README.md", [p for p in pages if docsite.mode_of(p) == "human"])
    readme = open(os.path.join(ROOT, "README.md"), encoding="utf-8").read()
    para = readme.split("\n\n", 2)[1] if readme.startswith("# ") else readme.split("\n\n", 1)[0]
    para = re.sub(r"\s*\n\s*", " ", para)
    para = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", para)
    out = ["# Fortis", "", "> " + para.strip(), ""]
    out += ["Latest: Build the whole service (v1.1.0). Developed by Pickering Technologies Ltd. MIT licence.",
            "Markdown of every page is published beside its HTML; the full agent-mode documentation is "
            "concatenated in /llms-full.txt.", ""]
    out.append("## Agent documentation")
    out += [entry(docsite.title_of(p), page_url(p, markdown=True), first_sentence(p)) for p in agent]
    out += ["", "## Language Reference"]
    out += [entry(docsite.title_of(p), page_url(p, markdown=True), first_sentence(p)) for p in PUBLISHED_SPECS]
    out += ["", "## Human guide"]
    out += [entry(docsite.title_of(p), page_url(p, markdown=True), first_sentence(p))
            for p in ["README.md"] + human]
    out += ["", "## Release"]
    out += [entry("Latest: Build the whole service (v1.1.0)", page_url("docs/releases/v1.1.0.md", markdown=True),
                  first_sentence("docs/releases/v1.1.0.md"))]
    out += [entry(f"{v} release notes", page_url(f"docs/releases/{v}.md", markdown=True),
                  first_sentence(f"docs/releases/{v}.md"))
            for v in ("v1.0.0", "v0.9.0", "v0.8.0", "v0.7.0", "v0.6.0", "v0.5.0", "v0.4.0", "v0.3.1", "v0.3.0")]
    out += [entry("v0.2.0 release notes", page_url("docs/releases/v0.2.0.md", markdown=True),
                  first_sentence("docs/releases/v0.2.0.md")),
            entry("v0.0.2 release notes", page_url("docs/releases/v0.0.2.md", markdown=True),
                  first_sentence("docs/releases/v0.0.2.md")),
            entry("v0.0.1 release notes", page_url("docs/releases/v0.0.1.md", markdown=True),
                  first_sentence("docs/releases/v0.0.1.md")),
            entry("Known limitations (human guide)", page_url("docs/guide/known-limitations.md", markdown=True),
                  first_sentence("docs/guide/known-limitations.md")),
            entry("Known limitations (agent mode)", page_url("docs/agent/known-limitations.md", markdown=True),
                  first_sentence("docs/agent/known-limitations.md"))]
    ladder = release_ladder()
    if ladder:
        out += ["", "The release ladder (each release keeps everything earlier releases shipped, and adds):"]
        out += [f"- {v}: {what}" for v, what in ladder]
    out += ["", "## Examples"]
    out.append("- [Examples (JSON)](/examples.json): every example program of the landing page, with its review notes, line "
               "mappings and expected output.")
    out += [entry(e["title"], f"/examples/{e['id']}.md", plain(e["why"])) for e in examples]
    out += ["", "## Optional"]
    optional = ["skills/fortis-code/SKILL.md", "/index.md", "/llms-full.txt"]
    desc = {"skills/fortis-code/SKILL.md": "the official agent skill, installable with `bin/fortis skill install`.",
            "/index.md": "the landing page as Markdown.",
            "/llms-full.txt": "the full agent-mode documentation in one file."}
    out += [entry(docsite.title_of(p) if not p.startswith("/") else p.split("/")[-1],
                  page_url(p, markdown=True) if not p.startswith("/") else p, desc[p]) for p in optional]
    return "\n".join(out) + "\n"


def llms_full_txt():
    pages = rendered_pages()
    agent = docsite.order("docs/agent/README.md", [p for p in pages if docsite.mode_of(p) == "agent"])
    out = ["The Fortis agent-mode documentation, concatenated in reading order. Each page is preceded by its",
           "source path in the repository; the same Markdown is published beside each page's HTML under /docs/.",
           ""]
    for p in agent:
        text = open(os.path.join(ROOT, p), encoding="utf-8").read()
        if p.endswith("SKILL.md"):
            text = re.sub(r"^---\n.*?\n---\n", "", text, flags=re.S)
        # the same Markdown as published beside the page's HTML, its excluded links rewritten the same way
        out += ["", "---", f"source: {p}", "---", "", rewrite_markdown_links(p, text.rstrip("\n"))]
    return "\n".join(out) + "\n"


def fmt_lines(lines):
    out, start, prev = [], None, None
    for n in sorted(lines):
        if prev is not None and n == prev + 1:
            prev = n
            continue
        if start is not None:
            out.append(str(start) if start == prev else f"{start}–{prev}")
        start = prev = n
    if start is not None:
        out.append(str(start) if start == prev else f"{start}–{prev}")
    return ", ".join(out)


def plain(text):
    return text.replace("`", "")


def program_md(example):
    """The files of an example as Markdown, and what it gives."""
    out = []
    for part in example["parts"]:
        fence = "`" * max(3, 1 + max((len(m) for m in re.findall(r"`+", part["program"])), default=0))
        out += [f"`{part['file']}`, from `{part['source']}`:", "", f"{fence}{part['lang']}", part["program"], fence, ""]
    if "exchange" in example:
        out += [f"Requests that its tests make (`{example['exchange']['held_by']}`), and the answers they require:", "", "```"]
        for step in example["exchange"]["steps"]:
            out += [" ".join([step["method"], step["path"], step.get("body", "")]).rstrip(), " ".join([str(step["status"]), step.get("answer", "")]).rstrip()]
        out += ["```", ""]
    elif example["output"] is not None:
        out += [{"check": f"`fortis check --format text {example['file']}` says:"}.get(example["run"], "Expected output:"), "", "```", example["output"], "```", ""]
        if example["exit"]:
            out += [f"The program ends with status {example['exit']}.", ""]
    elif example["run"] == "test":
        out += [f"`{example.get('command', 'fortis test ' + example['file'])}` runs its tests, and they pass.", ""]
    return out


def notes_md(example):
    return ["Review notes:", ""] + [f"{i}. **{n['title']}**: {n['text']} ({lines_label(example, n)})" for i, n in enumerate(example["notes"], 1)] + [""]


def example_md(example):
    page, _, anchor = example["chapter"].partition("#")
    return "\n".join([f"# {example['title']}", "", example["why"], ""] + program_md(example) + notes_md(example)
                     + [f"The chapter that teaches it: [{docsite.title_of(page)}]({page_url(page, markdown=True)}{'#' + anchor if anchor else ''}).", ""])


def index_md(examples):
    out = ["# Fortis: AI-written code people can review", "",
           "Fortis is a statically checked, compiled language for software written mostly by AI agents. "
           "**People can read, review and trust it because every decision is written in the source.** Ownership, "
           "changes, failures and effects are explicit.", "",
           "AI can think for you, but it can't know for you, and it can't take responsibility for you. So Fortis makes what an "
           "agent wrote easy to know: who owns a value, what can fail, where it can connect. The responsibility stays with a "
           "person who can read it.", "",
           "Latest: Build the whole service (v1.1.0).", "",
           "## Stability", "",
           STABILITY, "",
           "## Examples", ""]
    for example in examples:
        out += [f"### {example['title']}", "", example["why"], ""] + program_md(example) + notes_md(example)
    out += ["## Try it", "",
            "On Linux (x86-64 or ARM64) or a Mac with Apple silicon, with Python 3.12 or later:", "",
            "```sh", "curl -fsSL https://fortis.picktech.co.uk/install.sh | sh",
            'export PATH="$HOME/.fortis/bin:$PATH"', "fortis new hello", "cd hello", "fortis test .", "fortis run .", "```", "",
            "The same program runs on the definitional interpreter (`fortis run`), the development VM "
            "(`fortis run --vm`) and native code (`fortis build`, which also needs Rust), and all three must "
            "agree.", "",
            "## Roadmap", "",
            "- **v0.0.1**: write, check, run, build, format and test programs. Modules, functions, classes, "
            "enums, ownership and failures.",
            "- **v0.0.2**: code that says only what matters. Fewer markers, capabilities as parameters and "
            "built-in logging.",
            "- **v0.1.0**: model a domain. Refinements, newtypes, conversions, interfaces, generics, contracts, text and collections.",
            "- **v0.2.0**: trust effects and test properly. Checked effects and capabilities, and property tests.",
            "- **v0.3.0**: build a web service. An HTTP server with health, readiness and metrics built in, "
            "typed configuration and secrets, authentication and authorisation.",
            "- **v0.3.1**: keep a web service's data. SQLite and typed queries.",
            "- **v0.4.0**: build web apps. Checked HTML, typed forms, cookie sessions with CSRF protection, and migrations.",
            "- **v0.5.0**: run it in production. OpenTelemetry traces, timeouts, rate limits and readiness.",
            "- **v0.6.0**: organise code. Packages with dependencies and lockfiles, and checked architecture.",
            "- **v0.7.0 to v0.9.0**: async in your own code, a complete standard library, and the review, editor and "
            "agent tools for large code bases.",
            "- **v1.0.0**: rely on it. Edition 1 and the stability promise, `fortis migrate`, and blocking "
            "work on OS threads in native code.",
            "- **v1.0.1**: say where it can connect. A program limited to the hosts you name, container images, more "
            "programs that check and build natively, and every error code explained.",
            "- **v1.1.0 (latest)**: build the whole service. Install without compiling, `fortis new` and a tutorial, "
            "`--watch` and your editor; jobs and schedules, monitoring with `fortis metrics`, an OpenAPI document and "
            "file uploads; `fortis doc`; list literals, `regex` blocks, newtype arithmetic and parameter coercions.",
            "", "## Who makes Fortis", "",
            "Pickering Technologies Ltd, known as PickTech: a small, remote-first British software consultancy, run by Richard "
            "Pickering, that builds websites and apps and gives senior engineering help. [About PickTech](https://picktech.co.uk/about).",
            "", "## Licence", "",
            "Developed by Pickering Technologies Ltd. Released under the MIT License.", ""]
    return "\n".join(out)


# ---------------------------------------------------------------------------------------------------------------
# the build
# ---------------------------------------------------------------------------------------------------------------

def make_social(out, examples):
    """A picture for each page: its title beside the emblem, on the navy of the home page."""
    from PIL import Image, ImageDraw, ImageFont
    os.makedirs(os.path.join(out, "assets", "og"))
    logo = Image.open(os.path.join(ASSETS, "logo-512.png")).convert("RGBA").resize((300, 300), Image.LANCZOS)
    try:
        big, small = ImageFont.load_default(76), ImageFont.load_default(34)
    except (TypeError, OSError):                                             # a Pillow without a font that scales: the emblem alone
        big = None
    for path, (_, title, _, _, _) in site_pages.pages(own_names(), examples).items():
        canvas = Image.new("RGB", (1200, 630), NAVY)
        canvas.paste(logo, (820, 165) if big else (450, 165), logo)
        if big:
            draw, words, lines = ImageDraw.Draw(canvas), title.split(": a Fortis example")[0].replace("’", "'").split(), [""]
            for word in words:
                if draw.textlength(f"{lines[-1]} {word}".strip(), font=big) > 700:
                    lines.append("")
                lines[-1] = f"{lines[-1]} {word}".strip()
            top = 300 - 46 * len(lines)
            for k, line in enumerate(lines):
                draw.text((80, top + 92 * k), line, font=big, fill=(255, 255, 255))
            draw.rectangle((80, top + 92 * len(lines) + 24, 200, top + 92 * len(lines) + 30), fill=(239, 197, 141))
            draw.text((80, top + 92 * len(lines) + 52), "Fortis", font=small, fill=(185, 214, 245))
        canvas.quantize(64).save(out + social_image(path), optimize=True)


def make_og(dest):
    from PIL import Image
    logo = Image.open(os.path.join(ASSETS, "logo.png")).convert("RGBA")
    size = 470
    logo = logo.resize((size, size), Image.LANCZOS)
    canvas = Image.new("RGBA", (1200, 630), NAVY + (255,))
    canvas.paste(logo, ((1200 - size) // 2, (630 - size) // 2), logo)
    canvas.convert("RGB").save(dest)


def agreed_highlighting(examples):
    """Holds the landing page's highlighting to the documentation's own rendering of the same programs, which the production
    lexer's spans must agree with (site.py's highlight_all)."""
    blocks = {f"landing-{e['id']}-{k}": p for e in examples for k, p in enumerate(e["parts"]) if p["lang"] == "fortis"}
    rendered = docsite.highlight_all({key: p["program"] for key, p in blocks.items()}, os.path.join(ROOT, "build", "site-work"))
    for key, part in blocks.items():
        if rendered.get(key) != "\n".join(highlighted(part)):
            fail(f"{part['source']}: the landing page's highlighting is not the documentation's (it needs compiler/target/release/fortisc)")


def write(out, examples):
    REWRITES.clear()
    if os.path.isdir(out):
        shutil.rmtree(out)
    os.makedirs(out)

    render_docs(out)
    agreed_highlighting(examples)

    open(os.path.join(out, "index.html"), "w", encoding="utf-8", newline="").write(landing_html(examples))
    for path, page in other_pages(examples).items():
        os.makedirs(out + path, exist_ok=True)
        open(os.path.join(out + path, "index.html"), "w", encoding="utf-8", newline="").write(page)

    shutil.copytree(ASSETS, os.path.join(out, "assets"))
    for name in SHARED:
        open(out + asset_url(name), "w", encoding="utf-8", newline="").write(site_source(name))
    make_og(os.path.join(out, "assets", "og.png"))

    # the raw Markdown of every published page beside its HTML, with the same link rewrites as the HTML
    for page in rendered_pages():
        text = open(os.path.join(ROOT, page), encoding="utf-8").read()
        # at its address, and at the one it had until v1.0.1: Markdown cannot send its reader on
        for where in (docsite.address, lambda path: path):
            dest = os.path.join(out, "docs", where(page))
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            open(dest, "w", encoding="utf-8", newline="").write(rewrite_markdown_links(page, text, where))
    for old, new in moved_pages().items():
        open(os.path.join(out, "docs", old), "w", encoding="utf-8", newline="").write(moved_html(old, new))

    make_social(out, examples)
    for example in examples:
        open(os.path.join(out, "examples", f"{example['id']}.md"), "w", encoding="utf-8", newline="").write(example_md(example))
    # `program`, `file`, `source` and `sha256` are the first file's, as they were when every example had one; `files` has them all
    pub = [{**{k: e[k] for k in ("id", "group", "title", "why", "file", "source", "program", "output", "run", "exit", "notes", "sha256", "chapter")},
            **({"exchange": e["exchange"]} if "exchange" in e else {}),
            "files": [{k: part[k] for k in ("file", "source", "lang", "program", "sha256")} for part in e["parts"]]} for e in examples]
    open(os.path.join(out, "examples.json"), "w", encoding="utf-8", newline="").write(json.dumps(pub, indent=1) + "\n")

    open(os.path.join(out, "llms.txt"), "w", encoding="utf-8", newline="").write(llms_txt(examples))
    open(os.path.join(out, "llms-full.txt"), "w", encoding="utf-8", newline="").write(llms_full_txt())
    open(os.path.join(out, "index.md"), "w", encoding="utf-8", newline="").write(index_md(examples))

    manifest = {"name": "Fortis", "short_name": "Fortis", "description": DESCRIPTION, "start_url": "/", "scope": "/",
                "display": "standalone", "background_color": "#142941", "theme_color": "#142941",
                "icons": [{"src": "/assets/icon-192.png", "sizes": "192x192", "type": "image/png"},
                          {"src": "/assets/icon-512.png", "sizes": "512x512", "type": "image/png"}]}
    open(os.path.join(out, "manifest.webmanifest"), "w", encoding="utf-8", newline="").write(json.dumps(manifest, indent=1) + "\n")

    shutil.copyfile(os.path.join(SRC, "install.sh"), os.path.join(out, "install.sh"))  # at the root, byte for byte (X-1368)
    open(os.path.join(out, "robots.txt"), "w", encoding="utf-8", newline="").write(
        "# Reading agents: a map of this site in Markdown is at /llms.txt, the full documentation at /llms-full.txt.\n"
        "User-agent: *\nAllow: /\n\n"
        f"Sitemap: {SITE}/sitemap.xml\n")

    urls, moved = [SITE + "/"], {"docs/" + old for old in moved_pages()}
    for root, _, files in os.walk(out):
        for f in sorted(files):
            if f.endswith(".html"):
                rel = os.path.relpath(os.path.join(root, f), out).replace(os.sep, "/")
                if rel != "index.html" and rel not in moved:
                    urls.append(f"{SITE}/{re.sub(r'(?<=/)index[.]html$', '', rel)}")
    open(os.path.join(out, "sitemap.xml"), "w", encoding="utf-8", newline="").write(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
        + "".join(f"<url><loc>{html.escape(u)}</loc></url>\n" for u in urls)
        + "</urlset>\n")

    rewrite_log()


# ---------------------------------------------------------------------------------------------------------------
# the check
# ---------------------------------------------------------------------------------------------------------------

def anchors_of(path, cache={}):
    if path not in cache:
        try:
            text = open(path, encoding="utf-8").read()
        except (OSError, UnicodeDecodeError):
            text = ""
        cache[path] = set(re.findall(r'\bid="([^"]+)"', text))
    return cache[path]


def shown_programs(article):
    """The programs an example's HTML shows, file by file: the text of each block of code."""
    return [docsite.highlight.plain(code) for code in re.findall(r'<div class="file">.*?<code[^>]*>(.*?)</code></pre>', article, re.S)]


def check(out):
    problems = []

    def resolve(base, href):
        if re.match(r"^[a-z]+:", href):
            return None
        target, _, anchor = href.partition("#")
        if not target:
            return None
        full = os.path.normpath(os.path.join(out, target.lstrip("/"))) if target.startswith("/") else \
            os.path.normpath(os.path.join(base, target))
        if not os.path.exists(full):
            problems.append(f"{os.path.relpath(base, out).replace(os.sep, '/') if base != out else 'index.html'}: {href}: missing target")
            return None
        if anchor and full.endswith(".html") and anchor not in anchors_of(full):
            problems.append(f"{href}: missing anchor in {os.path.relpath(full, out).replace(os.sep, '/')}")
        return full

    landing = open(os.path.join(out, "index.html"), encoding="utf-8").read()
    for href in re.findall(r'\b(?:href|src)="([^"]*)"', landing):
        if href.startswith(EXTERNAL_OK):
            continue
        if href == SITE or href.startswith(SITE + "/"):
            resolve(out, href[len(SITE):] or "/")
            continue
        if re.match(r"^[a-z]+:", href):
            problems.append(f"the landing page links outside the site: {href}")
            continue
        resolve(out, href)

    for root, _, files in os.walk(out):
        for f in files:
            if not f.endswith(".html") or os.path.join(root, f) == os.path.join(out, "index.html"):
                continue
            text = open(os.path.join(root, f), encoding="utf-8").read()
            for href in re.findall(r'\b(?:href|src)="([^"]*)"', text):
                if re.match(r"^[a-z]+:", href):
                    continue
                resolve(root, href)

    for href in re.findall(r"\]\(([^)\s]+)\)", open(os.path.join(out, "llms.txt"), encoding="utf-8").read()):
        resolve(out, href)

    notes = json.load(open(os.path.join(SRC, "notes.json"), encoding="utf-8"))
    own = {"/": landing}
    for path in ["/examples/", "/why/", "/versions/", "/start/"] + [f"/examples/{e['id']}/" for e in notes]:
        own[path] = open(os.path.join(out + path, "index.html"), encoding="utf-8").read()
    for path, page in own.items():
        ids = re.findall(r'\bid="([^"]+)"', page)
        problems += [f"{path} has two elements with the id {i}" for i, n in Counter(ids).items() if n > 1]
        problems += [f"{path} links #{a}, which it does not have" for a in sorted(set(re.findall(r'href="#([^"]+)"', page)) - set(ids))]
        problems += [f"{path} links outside the site: {h}" for h in re.findall(r'\b(?:href|src)="([a-z]+:[^"]*)"', page) if not h.startswith(EXTERNAL_OK + (SITE,))]
        for kind, pattern in (("title", r"<title>(.+?)</title>"), ("description", r'<meta name="description" content="(.+?)">'), ("canonical link", f'<link rel="canonical" href="{SITE}{path}">'),
                              ("picture", rf'<meta property="og:image" content="{SITE}(/assets/[^"]+)">')):
            found = re.search(pattern, page)
            if not found:
                problems.append(f"{path} has no {kind}")
            elif kind == "picture":
                resolve(out, found.group(1))
    for word in ("title", "description"):
        told = Counter(re.search(r"<title>(.+?)</title>" if word == "title" else r'<meta name="description" content="(.+?)">', page).group(1) for page in own.values())
        problems += [f"{n} pages have the {word} {text!r}" for text, n in told.items() if n > 1]

    published = {e["id"]: e for e in json.load(open(os.path.join(out, "examples.json"), encoding="utf-8"))}
    articles = {e["id"]: re.search(r'<article class="ex" id="example-[^"]+"(.*?)</article>', own[f"/examples/{e['id']}/"], re.S).group(1) for e in notes}
    if {e["id"] for e in notes} != set(published):
        problems.append("examples.json and notes.json do not have the same examples")
        return problems
    for entry in notes:
        programs = [extract_program(part["source"]) for part in [entry] + entry.get("files", [])]
        hashes = [hashlib.sha256(p.encode("utf-8")).hexdigest() for p in programs]
        if hashes != [part["sha256"] for part in [entry] + entry.get("files", [])]:
            problems.append(f"example {entry['id']}: the source program changed; the notes need reviewing")
        # what a reader without scripts sees, and what the copy button copies
        if shown_programs(articles[entry["id"]]) != programs or [f["program"] for f in published[entry["id"]]["files"]] != programs:
            problems.append(f"example {entry['id']}: the published program is not the source program")
        if not os.path.exists(os.path.join(out, "examples", f"{entry['id']}.md")):
            problems.append(f"example {entry['id']}: no Markdown file")

    for name, path in (("the JSON-LD", re.search(r'<script type="application/ld\+json">(.*?)</script>', landing, re.S).group(1)),
                       ("the manifest", open(os.path.join(out, "manifest.webmanifest"), encoding="utf-8").read())):
        try:
            json.loads(path)
        except ValueError as e:
            problems.append(f"{name} does not parse: {e}")

    # the address in the README and on the pages: what `curl ... | sh` runs is the script that the repository tests (X-1368)
    published_script, script = os.path.join(out, "install.sh"), os.path.join(SRC, "install.sh")
    if not os.path.exists(published_script) or open(published_script, "rb").read() != open(script, "rb").read():
        problems.append("/install.sh is not website/src/install.sh")

    htmls = {os.path.relpath(os.path.join(r, f), out).replace(os.sep, "/")
             for r, _, fs in os.walk(out) for f in fs if f.endswith(".html")} - {"docs/" + old for old in moved_pages()}
    listed = set(re.findall(r"<loc>https://fortis\.picktech\.co\.uk(/[^<]*)?</loc>",
                            open(os.path.join(out, "sitemap.xml"), encoding="utf-8").read()))
    listed = {l.lstrip("/") + ("index.html" if l.endswith("/") or not l else "") for l in listed}
    if listed != htmls:
        problems.append(f"the sitemap lists {len(listed)} pages, the site has {len(htmls)}")

    # nothing excluded is published: a planning or internal document fails the check wherever it appears in
    # dist, and every documentation path under the documentation root must be a published page, at its address or at
    # the one it had until v1.0.1 (a copied repository file, a linked tool or source, is at its repository path)
    pages = {"docs/" + where(p) for p in PUBLISHED for where in (docsite.address, lambda path: path)}
    internal = {"docs/" + docsite.address(p) for p in EXCLUDED_FILES}
    for root, _, files in os.walk(out):
        for f in sorted(files):
            rel = os.path.relpath(os.path.join(root, f), out).replace(os.sep, "/")
            repo_rel = rel[len("docs/"):] if rel.startswith("docs/") else rel
            if rel in pages:
                continue
            if excluded_path(repo_rel) or rel in internal:
                problems.append(f"dist holds an excluded path: {rel} (the site publishes user-facing "
                                f"documentation only)")
            elif rel.startswith(("docs/docs/", "docs/guide/", "docs/agent/", "docs/releases/")):
                problems.append(f"dist holds {rel}, which is not a published documentation page")
    return problems


def main(argv):
    checking = "--check" in argv
    examples = load_examples(checking)
    stage = tempfile.mkdtemp(prefix="fortis-website-")
    try:
        write(stage, examples)
        problems = check(stage)
        for p in problems:
            print(f"FAIL {p}")
        if problems:
            if not checking and os.path.isdir(DIST):
                shutil.rmtree(DIST)
            print(f"website: FAILED ({len(problems)} problems); nothing shipped")
            return 1
        if checking:
            print(f"website: check OK ({stage} kept for inspection)" if os.environ.get("WEBSITE_KEEP")
                  else f"website: check OK")
            return 0
        if os.path.isdir(DIST):
            shutil.rmtree(DIST)
        shutil.move(stage, DIST)
        pages = sum(len([f for f in fs if f.endswith('.html')]) for _, _, fs in os.walk(DIST))
        files = sum(len(fs) for _, _, fs in os.walk(DIST))
        size = sum(os.path.getsize(os.path.join(r, f)) for r, _, fs in os.walk(DIST) for f in fs)
        print(f"website: OK ({pages} HTML pages, {files} files, {size / 1e6:.1f} MB in website/dist/)")
        return 0
    finally:
        if os.path.isdir(stage):
            shutil.rmtree(stage, ignore_errors=True)


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
