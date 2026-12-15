"""The website's pages beside the home page: the examples and a page for each, why, the versions, and how to start.

build.py gives each function here its own names (SITE: the programs, the highlighter, the header and footer). A page's words are in
website/src/NAME.html; what it shows of a program is put there by the marks in double braces (Marks), never typed."""
from __future__ import annotations

import difflib
import html
import json
import os
import re
import subprocess
import sys
import tempfile

GAP = None                                    # a row of an excerpt that stands for the lines left out


# ---------------------------------------------------------------------------------------------------------------
# one record, two readers
# ---------------------------------------------------------------------------------------------------------------

def leaves(record):
    """[(path, start, end, value)] for the names and values of one line of JSON, by the place of each value's own text."""
    out, stack, key = [], [], None
    for m in re.finditer(r'"((?:[^"\\]|\\.)*)"(\s*:)?|[{}\[\]]|-?\d+(?:\.\d+)?|true|false|null', record):
        if m.group(0) in "{[":
            stack.append(key)
            key = None
        elif m.group(0) in "}]":
            stack.pop()
            key = None
        elif m.group(2):
            key = m.group(1)
            inside = [k for k in stack if k]
            if inside and inside[-1] in ("fields", "payload"):
                out.append((".".join(inside + [key]) + ":", m.start(1), m.end(1), key))      # a field's own name
        else:
            text = json.loads(m.group(0)) if m.group(0).startswith('"') else m.group(0)
            at = m.start(1) if m.group(1) is not None else m.start()
            out.append((".".join([k for k in stack if k] + [key or ""]), at, at + len(m.group(1) if m.group(1) is not None else m.group(0)), text))
    return out


def pairs(text, record):
    """The values that stand in both forms of a record: [(start and end in the text, start and end in the JSON)], each place used once.
    The longest are found first, so that a message is one value and not the words in it."""
    taken, out = [False] * len(text), []
    for path, start, end, value in sorted(leaves(record), key=lambda leaf: (-len(leaf[3]), leaf[1])):
        if not value:
            continue
        ahead = r"(?=:)" if path.endswith(":") else r"(?![\w.-]*\w)" if re.fullmatch(r"[\w.-]+", value) else ""
        for m in re.finditer(r"(?<![\w.-])" + re.escape(value) + ahead, text):
            if not any(taken[m.start():m.end()]):
                taken[m.start():m.end()] = [True] * (m.end() - m.start())
                out.append((m.start(), m.end(), start, end))
                break
    return sorted(out)


def marked(site, text, classes, places, name):
    """A text as highlighted HTML, with each place of PLACES in a span that has its number."""
    out, at = [], 0
    for number, (start, end) in sorted(enumerate(places), key=lambda p: p[1]):
        out.append(site.docsite.highlight.to_html(text[at:start], classes[at:start]))
        out.append(f'<span class="v" data-v="{name}{number}">{site.docsite.highlight.to_html(text[start:end], classes[start:end])}</span>')
        at = end
    return "".join(out) + site.docsite.highlight.to_html(text[at:], classes[at:])


OPTION = '<span class="t-option">--format</span>'


def two_command(site, command, file):
    """The command above a record, in a command's colours, with the word that changes between its two forms."""
    shown = site.docsite.highlight.inline(f"{command} --format text {file}") or ""
    if shown.count(f" {OPTION} text ") != 1:
        site.fail(f"the highlighter does not read `{command} --format text {file}` as a command")
    return shown.replace(f" {OPTION} text ", f'<span class="two-format"> {OPTION} <span class="two-word"><i>text</i><i>json</i></span></span> ')


# The lines of each program that write a record, and what each word of them is in it: (line, what stands before the word, the word, the
# record's fields that it gives). An argument gives a field its name, and the variable after it the value.
WRITES = {
    "mistake": {"lines": [(6, 8)], "ties": [(7, "total(", "move items", ["message", "fields.conflict"]),
                                            (8, "discard ", "items", ["message", "line", "column", "fields.conflict", "fields.place", "fields.spans"])]},
    "log": {"lines": [(10, 10)], "ties": [(10, "log.", "info", ["level"]), (10, '("', "charged", ["message"]), (10, ", ", "order", ["fields.order:"]), (10, "order: ", "order", ["fields.order"]),
                                          (10, ", ", "pence", ["fields.pence:"]), (10, "pence: ", "pence", ["fields.pence"])],
            "note": "One ordinary line gives both forms. There is nothing to set up."},
    "failure": {"lines": [(1, 4), (7, 9)], "ties": [(2, '"', "payment.declined", ["code"]), (3, "{ ", "order", ["payload.order:"]), (3, ", ", "reason", ["payload.reason:"]),
                                                    (8, "", "fail", ["origin.line"]), (8, "(", "order", ["payload.order:"]), (8, "order: ", "order", ["payload.order"]),
                                                    (8, ", ", "reason", ["payload.reason:"]), (8, 'reason: "', "over the limit", ["payload.reason"])]}}
TEST_MARK = re.compile(r"\s*// (?:reject|accept): .*$")        # what the guide's own test reads at the end of a line, which is not the program's


def writer(site, name, program, file, numbers):
    """The lines of a program that write a record, with the words that are in the record tied to its values by NUMBERS ({field: number})."""
    text, classes = program.split("\n"), site.docsite.highlight.fortis(program)
    if classes is None:
        site.fail(f"the highlighter does not read {file}")
    starts = [0]
    for line in text:
        starts.append(starts[-1] + len(line) + 1)
    blocks = []
    for first, last in WRITES[name]["lines"]:
        margin = min(len(line) - len(line.lstrip()) for line in text[first - 1:last])
        rows = []
        for n in range(first, last + 1):
            line, places = TEST_MARK.sub("", text[n - 1]), []
            for _, before, word, fields in (tie for tie in WRITES[name]["ties"] if tie[0] == n):
                at = line.find(before + word)
                if at < 0 or not all(field in numbers for field in fields):
                    site.fail(f"line {n} of {file} has no `{before}{word}`, or its record has not all of {', '.join(fields)}")
                places.append((at + len(before), at + len(before) + len(word), " ".join(f"{name}{numbers[field]}" for field in fields)))
            out, at, colours = [], margin, classes[starts[n - 1]:]
            for start, end, ties in sorted(places):
                out.append(site.docsite.highlight.to_html(line[at:start], colours[at:start]))
                out.append(f'<span class="v" data-v="{ties}">{site.docsite.highlight.to_html(line[start:end], colours[start:end])}</span>')
                at = end
            rows.append("".join(out) + site.docsite.highlight.to_html(line[at:], colours[at:len(line)]))
        blocks.append(numbered(site, rows, first))
    return "\n".join(blocks)


def two_readers(site, start="text", only=None):
    """The same records for a person and for a program, from the guide (tests/python/documentation/test_two_readers.py holds them to
    what the commands print), each beside the lines that write it. START is the form shown first; ONLY one case, whose program the page
    already shows."""
    mistake, pay = site.read_source("docs/guide/errors.md#1"), site.read_source(site.PAY)
    if not mistake["after"].get("json") or not pay["after"].get("json") or not pay["after"].get("text"):
        site.fail("the guide does not show a mistake, a log and a failure in both forms")
    texts, records = pay["after"]["text"].split("\n"), pay["after"]["json"].split("\n")
    cases = [("mistake", "A mistake, from the compiler", "fortis check", "basket.ft", mistake, mistake["output"], mistake["after"]["json"]),
             ("log", "A log", "fortis run", "pay.ft", pay, texts[0], records[0]), ("failure", "A failure at run time", "fortis run", "pay.ft", pay, texts[1], records[1])]
    rows = []
    for name, title, command, file, source, text, record in cases:
        if only and name != only:
            continue
        found = pairs(text, record)
        colours = site.docsite.highlight.json_(record)
        person = marked(site, text, site.docsite.highlight.record(text), [(a, b) for a, b, _, _ in found], name)
        program = marked(site, record, colours, [(c, d) for _, _, c, d in found], name)
        shown = f'<p class="two-title"><b>{title}</b><code>{two_command(site, command, file)}</code></p>'
        if not only:
            fields = {path: at for at, place in enumerate(found) for path, begin, _, _ in leaves(record) if begin == place[2]}
            note = f'<p class="two-note">{WRITES[name]["note"]}</p>' if "note" in WRITES[name] else ""
            shown = (f'<div class="two-code"><p class="two-title"><b>{title}</b><span class="two-file">{file}</span></p><pre tabindex="0" role="region" aria-label="{title}: the code, in {file}">'
                     f'{writer(site, name, source["program"], file, fields)}</pre>{note}</div><p class="two-title two-run"><code>{two_command(site, command, file)}</code></p>')
        rows.append(f'<div class="two-case">{shown}'
                    f'<div class="two-stage"><div class="side person"><p class="side-say">For people: <code>{OPTION} text</code></p><pre class="form" tabindex="0" role="region" aria-label="{title}, for people"><code>{person}</code></pre></div>'
                    f'<div class="side program"><p class="side-say">For programs: <code>{OPTION} json</code></p><pre class="form" tabindex="0" role="region" aria-label="{title}, for programs"><code>{program}</code></pre></div></div></div>')
    choices = "".join(f'<button type="button" data-form="{form}" aria-pressed="{"true" if form == start else "false"}">{words}</button>'
                      for form, words in (("text", "For people"), ("json", "For programs"), ("both", "Both")))
    choice = f'<div class="two-choice" role="group" aria-label="Show the record">{choices}</div>'
    bar = choice if only else f'<div class="two-bar"><p>The code</p><div><p>What it writes</p>{choice}</div></div>'
    return f'<div class="two{"" if only else " coded"}" data-form="{start}">{bar}{"".join(rows)}</div>'


# ---------------------------------------------------------------------------------------------------------------
# programs and what the checker says
# ---------------------------------------------------------------------------------------------------------------

def numbered(site, markup, first=1, air=()):
    """Highlighted lines as rows with their numbers, from line FIRST, and room above those of AIR."""
    return f'<code style="counter-reset:line {first - 1}">' + "\n".join(f'<span class="ln"{" data-air" if n in air and n > first else ""}>{line}</span>' for n, line in enumerate(markup, first)) + "</code>"


def excerpt(site, example, start, end):
    """Lines START to END of an example's first file, with a link to the whole of it."""
    part = example["parts"][0]
    lines = site.highlighted(part)
    if not 1 <= start <= end <= len(lines):
        site.fail(f"a page shows lines {start} to {end} of {example['id']}, which has {len(lines)}")
    return (f'<figure class="shot"><figcaption><b>{part["file"]}</b><a href="/examples/{example["id"]}/">The whole program</a></figcaption>'
            f'<pre tabindex="0" role="region" aria-label="{part["file"]}, lines {start} to {end}">{numbered(site, lines[start - 1:end], start, part["breathe"])}</pre></figure>')


SAID = {}


def checker_says(site, source, file):
    """What `fortis check --format text` prints for a rejected program of the guide, from running it now."""
    program = site.extract_program(source)
    if (program, file) not in SAID:
        with tempfile.TemporaryDirectory(prefix="fortis-website-") as work:
            with open(os.path.join(work, file), "w", encoding="utf-8", newline="") as fh:
                fh.write(program + "\n")
            ran = subprocess.run([sys.executable, "-I", os.path.join(site.ROOT, "bin", "fortis"), "check", "--format", "text", file], cwd=work, capture_output=True,
                                 text=True, encoding="utf-8", timeout=300)
        if ran.returncode != 1 or not ran.stdout.startswith(file + ":"):
            site.fail(f"{source}: the checker does not refuse it: {ran.stdout}{ran.stderr}")
        SAID[program, file] = ran.stdout.rstrip("\n")
    return SAID[program, file]


def refused(site, source, file):
    """A rejected program, and the first thing the checker says about it."""
    found = site.read_source(source)
    if found["verdict"] != "reject":
        site.fail(f"{source} is not a rejected program")
    said = checker_says(site, source, file).split("\n")[0]
    entries = site.docsite.error_entries(site.rendered_pages())
    said = site.docsite.CODE_ID.sub(lambda m: f'<a href="{site.page_url(entries[m.group(0)])}#{m.group(0)}">{m.group(0)}</a>' if m.group(0) in entries else m.group(0),
                                    site.docsite.highlight.to_html(said, site.docsite.highlight.record(said)))
    lines = site.highlighted({"lang": "fortis", **found, "source": source})
    return (f'<figure class="shot broken"><figcaption><b>{file}</b><span>Refused</span></figcaption><pre tabindex="0" role="region" aria-label="{file}, refused">{numbered(site, lines)}</pre>'
            f'<p class="verdict"><code>{said}</code></p></figure>')


def dockerfile(site):
    """The Dockerfile the guide shows for an application, which docker/check.py's example has in full."""
    text = open(os.path.join(site.ROOT, "docs", "guide", "production.md"), encoding="utf-8").read()
    found = next((b for b in site.fences(text) if b["lang"] == "dockerfile" and b["lines"][0].startswith("FROM ")), None)
    if not found:
        site.fail("docs/guide/production.md shows no Dockerfile")
    body = "\n".join(found["lines"])
    return f'<div class="file plain"><p class="file-bar"><b>Dockerfile</b><button class="copy" type="button" data-copy="Dockerfile" hidden>Copy</button></p><pre tabindex="0" role="region" aria-label="Dockerfile"><code>{site.docsite.highlight.block("dockerfile", body) or html.escape(body, quote=False)}</code></pre></div>'


class Marks:
    """Fills a page's marks: `{{excerpt ID A-B}}`, `{{refused SOURCE FILE}}`, `{{two FORM [CASE]}}` and what build.py's own pages use."""

    def __init__(self, site, examples):
        self.site, self.examples = site, {e["id"]: e for e in examples}

    def fill(self, body, name):
        site = self.site

        def mark(m):
            word, *args = m.group(1).split(" ")
            if word == "excerpt":
                a, _, b = args[1].partition("-")
                return excerpt(site, self.examples[args[0]], int(a), int(b))
            if word == "refused":
                return refused(site, *args)
            if word == "two":
                return two_readers(site, *args)
            if word == "whole":
                return f'<div class="ex-code">{site.part_html({**self.examples[args[0]], "notes": []}, self.examples[args[0]]["parts"][0])}</div>'
            if word == "dockerfile":
                return dockerfile(site)
            if word == "number":
                return str(len(self.examples))
            site.fail(f"website/src/{name} has a mark the build does not know: {m.group(0)}")
        body = re.sub(r"\{\{([a-z]+(?: [^}\"]+)?)\}\}", mark, body)
        return commands(site, site.linked(body, name))


def commands(site, body):
    """Every command of a page as the documentation highlights one: `<code class="sh">` blocks, and code in prose."""
    highlight = site.docsite.highlight
    body = re.sub(r'(<code class="(sh|dockerfile)"[^>]*>)([^<]*)(</code>)', lambda m: m.group(1) + (highlight.block(m.group(2), html.unescape(m.group(3))) or m.group(3)) + m.group(4), body)
    return re.sub(r"<code>([^<]+)</code>", lambda m: f"<code>{highlight.inline(html.unescape(m.group(1))) or m.group(1)}</code>", body)


# ---------------------------------------------------------------------------------------------------------------
# the versions
# ---------------------------------------------------------------------------------------------------------------

def side(site, version, spec):
    """The rows one side of a change shows: [(line of the file, text, markup)], with GAP between its ranges of lines."""
    found = site.read_source(spec["source"], history=True)
    sha = site.hashlib.sha256(found["program"].encode("utf-8")).hexdigest()
    if sha != spec["sha256"]:
        site.fail(f"{version}: {spec['source']} has SHA-256 {sha}, not the one in website/src/versions.json; look at what the timeline says of it")
    text, markup = found["program"].split("\n"), site.highlighted({**found, "source": spec["source"]})
    rows = []
    for k, (a, b) in enumerate(spec.get("lines") or [[1, len(text)]]):
        if not 1 <= a <= b <= len(text):
            site.fail(f"{version}: {spec['source']} has {len(text)} lines, not {b}")
        # each range stands at the margin, so a method is the same lines whether its class is shown around it or not
        indent = min((len(text[n - 1]) - len(text[n - 1].lstrip()) for n in range(a, b + 1) if text[n - 1].strip()), default=0)
        rows += ([GAP] if k else []) + [(n, text[n - 1][indent:], markup[n - 1][indent:] if text[n - 1].strip() else "") for n in range(a, b + 1)]
    return rows


def breathing(site, version, spec, rows):
    """The lines of one side that have room above them: places that a person chose (`breathe`), where a new thought starts. Each stands between two lines
    that are shown, neither of them empty. The source is not touched, and its line numbers stay its own."""
    above = {r[0]: rows[k - 1] if k else GAP for k, r in enumerate(rows) if r is not GAP}
    text = {r[0]: r[1] for r in rows if r is not GAP}
    for n in spec.get("breathe", []):
        if n not in text or above[n] is GAP or not text[n].strip() or not above[n][1].strip():
            site.fail(f"{version}: {spec['file']} has room above line {n}, which is not between two lines of code that are shown")
    return set(spec.get("breathe", []))


def words_changed(site, old, new, markup):
    """A new line with the words that are not in the old one marked."""
    cut = lambda s: re.findall(r"\w+|\s+|[^\w\s]", s)
    a, b = cut(old), cut(new)
    spans, at = [], 0
    starts = [0]
    for piece in b:
        starts.append(starts[-1] + len(piece))
    for op, _, _, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        if op in ("insert", "replace") and "".join(b[j1:j2]).strip():
            spans.append((starts[j1], starts[j2]))
    out = []
    for start, end in spans:
        out += [site.clip(markup, at, start), f'<mark>{site.clip(markup, start, end)}</mark>']
        at = end
    return "".join(out) + site.clip(markup, at, len(new))


def change_rows(site, entry):
    """The rows of a version's change, as one list: (kind, line number, markup, its number before), kind one of same, old, new and gap (an old or a new one where only one side leaves lines out).
    A version with nothing before it has its new lines named (`lit`)."""
    after = side(site, entry["version"], entry["after"])
    if "before" not in entry:
        lit = {n for a, b in entry["lit"] for n in range(a, b + 1)}
        return [("gap", "", "", "") if r is GAP else ("new" if r[0] in lit else "same", r[0], r[2], r[0]) for r in after]
    before = side(site, entry["version"], entry["before"])
    key = lambda r: "\0" if r is GAP else r[1]
    rows = []
    for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, [key(r) for r in before], [key(r) for r in after], autojunk=False).get_opcodes():
        if op == "equal":
            rows += [("gap", "", "", "") if r is GAP else ("same", r[0], r[2], was[0]) for was, r in zip(before[i1:i2], after[j1:j2])]
            continue
        rows += [("old gap", "", "", "") if r is GAP else ("old", r[0], r[2], r[0]) for r in before[i1:i2]]
        for r in after[j1:j2]:
            if r is GAP:
                rows.append(("new gap", "", "", ""))
                continue
            near = max((o for o in before[i1:i2] if o is not GAP), key=lambda o: difflib.SequenceMatcher(None, o[1], r[1]).ratio(), default=None)
            close = near is not None and difflib.SequenceMatcher(None, near[1], r[1]).ratio() > 0.62
            rows.append(("new", r[0], words_changed(site, near[1], r[1], r[2]) if close else r[2], ""))
    return rows


def change_html(site, entry):
    """A version's change as a figure: new lines lit, lines that went struck out. The script makes it move (pages.js), and the room above a line goes with it."""
    rows = change_rows(site, entry)
    air, air_was = (breathing(site, entry["version"], entry[k], side(site, entry["version"], entry[k])) if k in entry else set() for k in ("after", "before"))
    room = lambda kind, n, was: (" air" if "old" not in kind and n in air else "") + (" air-was" if "new" not in kind and was in air_was else "")
    new, old = (sum(kind == k for kind, *_ in rows) for k in ("new", "old"))
    lines = "\n".join(f'<span class="row {kind}{room(kind, n, was)}"><i data-n="{n}" data-was="{was}"></i><span>{markup or ("…" if "gap" in kind else "")}</span></span>' for kind, n, markup, was in rows)
    count = " ".join([f'<span class="plus">{new} new</span>'] + ([f'<span class="minus">{old} gone</span>'] if old else []))
    return (f'<figure class="change{" both" if "before" in entry else ""}" data-version="{entry["version"]}" data-old="{old}" data-new="{new}"><figcaption><b>{entry["after"]["file"]}</b><span class="count">{count}</span></figcaption>'
            f'<pre tabindex="0" role="region" aria-label="{entry["after"]["file"]} in {entry["version"]}: new lines are marked, lines that went are struck out"><code>{lines}</code></pre></figure>')


def one_change(site, version):
    """One version's change from the one before it, for the home page, with the names of both."""
    entries = versions(site)[2]
    k = next(k for k, e in enumerate(entries) if e["version"] == version)
    was = entries[k - 1]["version"]
    return (f'<div class="morph" data-was="{was}" data-now="{version}"><p class="morph-say">From {was} to {version}: new lines are marked, and lines that went are struck out.</p>'
            f'{change_html(site, entries[k])}</div>')


def version_html(site, entry, latest):
    when = f'<p class="when">{entry["when"]}</p>'
    points = "".join(f"<li>{site.prose(p)}</li>" for p in entry["points"])
    before = f'<div class="beat"><p>{site.prose(entry["was"])}</p></div>' if "before" in entry else ""
    return (f'<section class="version" id="{entry["version"]}" aria-labelledby="t-{entry["version"]}"><div class="words"><h2 id="t-{entry["version"]}"><span>{entry["version"]}</span> {entry["theme"]}</h2>{when}'
            f'<p class="says">{site.prose(entry["says"])}</p>{before}<div class="beat now"><ul>{points}</ul>'
            f'<p class="more"><a href="{site.page_url(entry["notes"])}">{"Release notes" if latest or "Released" in entry["when"] else "Notes"} for {entry["version"]}</a></p></div></div>'
            f'{change_html(site, entry)}</section>')


def versions(site):
    entries = json.load(open(os.path.join(site.SRC, "versions.json"), encoding="utf-8"))
    rail = "".join(f'<li><a href="#{e["version"]}">{e["version"]}</a></li>' for e in entries)
    return rail, "\n".join(version_html(site, e, e is entries[-1]) for e in entries), entries


# ---------------------------------------------------------------------------------------------------------------
# the examples
# ---------------------------------------------------------------------------------------------------------------

def preview(site, example):
    """Nine lines of an example for the gallery, from the first line that its first note is about."""
    part = example["parts"][0]
    lines = site.highlighted(part)
    first = max(1, min(min(example["notes"][0]["lines"]), len(lines) - 8))
    return numbered(site, lines[first - 1:first + 8], first)


def gallery(site, examples):
    groups = {}
    for e in examples:
        groups.setdefault(e["group"], []).append(e)
    out = []
    for group, members in groups.items():
        items = "".join(f'<li><a class="card" href="/examples/{e["id"]}/" data-id="{e["id"]}"><b>{html.escape(e["title"], quote=False)}</b><span class="peek" aria-hidden="true"><pre>{preview(site, e)}</pre></span>'
                        f'<span class="card-why">{site.plain(e["why"])}</span></a></li>' for e in members)
        out.append(f'<section class="shelf"><h2>{html.escape(group, quote=False)}</h2><ul>{items}</ul></section>')
    return "\n".join(out)


def example_page(site, examples, k):
    e = examples[k]
    before, after = examples[k - 1] if k else None, examples[k + 1] if k + 1 < len(examples) else None
    arrow = '<a href="{}" aria-label="{} example"{}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="{}"/></svg></a>'
    turn = lambda other, word, path: arrow.format(f'/examples/{other["id"]}/' if other else "/examples/", word, "" if other else ' aria-disabled="true" tabindex="-1"', path)
    return (f'<main id="main" class="reading-room" tabindex="-1"><div class="wrap browse"><nav class="index" id="index" aria-label="Examples"><div class="pick">{turn(before, "Previous", "m15 5-7 7 7 7")}'
            f'<button type="button" aria-expanded="false" aria-controls="groups"><span><small>Example {k + 1} of {len(examples)}</small><b>{html.escape(e["title"], quote=False)}</b></span>'
            f'<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 9 7 7 7-7"/></svg></button>{turn(after, "Next", "m9 5 7 7-7 7")}</div>'
            f'<div class="groups" id="groups"><p class="all"><a href="/examples/">All {len(examples)} programs</a></p>{site.examples_nav(examples, e["id"])}</div></nav>'
            f'<div class="stage">{site.example_html(e, before, after, heading="h1")}</div></div></main>')


# ---------------------------------------------------------------------------------------------------------------

def pages(site, examples):
    """{address: (main, title, description, the header's key, the Markdown edition or None)} for every page but the home page."""
    marks = Marks(site, examples)
    order = site.by_group(examples)

    def source(name):
        return open(os.path.join(site.SRC, name), encoding="utf-8").read()

    rail, timeline, entries = versions(site)
    out = {
        "/examples/": (marks.fill(source("examples.html"), "examples.html").replace("<!--gallery-->", gallery(site, order)),
                       f"{len(examples)} Fortis programs, with a reviewer’s notes", "Fortis programs from a first function to a web service with a database, each checked and run, with notes on what to look for.", "examples", None),
        "/why/": (marks.fill(source("why.html"), "why.html"), "Why Fortis: what you can see without running it",
                  "The case for Fortis, reason by reason: a real program for each, and what the checker says when the rule is broken.", "why", None),
        "/versions/": (marks.fill(source("versions.html"), "versions.html").replace("<!--rail-->", rail).replace("<!--versions-->", timeline),
                       f"Fortis versions: {entries[0]['version']} to {entries[-1]['version']}, line by line", "How Fortis grew from version to version, with the lines that each one changed.", "versions", None),
        "/start/": (marks.fill(source("start.html"), "start.html"), "Get started with Fortis", "Install Fortis with one command, start a web service, and put it in a container.", "start", None)}
    for k, e in enumerate(order):
        out[f"/examples/{e['id']}/"] = (commands(site, example_page(site, order, k)), f"{e['title']}: a Fortis example", site.plain(e["why"]), "examples", f"/examples/{e['id']}.md")
    return out
