"""v0.9 R11 (X-349; X-1207 to X-1210; PROG-PRD-45; LR 4.1): `fortis trace`, `fortis view --spec` and
`fortis view --why` against an independent implementation.

`python3 -I conformance/tools/trace_check.py [--json]`

1. **The oracle.** This tool reads each package with the reference manifest reader (project.py), its spec Markdown,
   and every module's declarations over the **reference** parser's tree (conformance/tools/parser.py), written from
   LR 4.1's definitions and independent of the Rust code (fortis-trace). From them it computes the trace rows and the
   records. `fortisc trace --format json DIR/` must print them byte for byte, with the same exit status, for every
   selection of features a fixture names; `fortisc view --spec ID DIR/ --json` must print the oracle's view of every
   item, and `fortisc view --why FILE:LINE --json` its view at each declaration's first, name and last lines and at a
   line outside every declaration (each view less the declaration heads, which the oracle does not render). The
   packages are every fixture under conformance/trace and every package in conformance/packages and examples whose
   manifest names `specs` or `features`.
2. **The fixtures.** Each conformance/trace package's `expect.json` gives its exit status, the codes of its records
   and the feature selections to run; `trace.txt` is its text form, and `views.txt`, where present, the text form of
   the views `expect.json` lists. Every E-TRC code has a fixture.
3. **Invocations.** An unknown feature, an item no spec holds, a file in no package and a file that is not a module
   exit with status 2; `bin/fortis` gives fortisc's output.
4. **Never writes.** The checked packages' files are the same before and after.

The tables tests/cases/trace/*.json and tests/cases/names/manifest_tracing.json hold the reading rules' unit cases;
tests/python/feature_tracing runs them against this oracle, and fortis-trace's and fortis-names' tests against Rust.
"""
import json
import os
import posixpath
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import diagnostics  # noqa: E402
import lexer  # noqa: E402
import parser  # noqa: E402
import project  # noqa: E402
import hostcmd  # noqa: E402  # how this host starts the toolchain (D-1789)
import resolve  # noqa: E402
from tree import child, children, direct_tokens, first_token, is_node, name, tokens, walk  # noqa: E402

FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
FORTIS = os.path.join(ROOT, "bin", "fortis")
FIXTURES = os.path.join(ROOT, "conformance", "trace")
RULE = "PROG-PRD-45"
CODES = ("E-TRC-001", "E-TRC-002", "E-TRC-003", "E-TRC-004")
UPPER = set("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
UPPER_DIGITS = UPPER | set("0123456789")


# ---------------------------------------------------------------- reading rules (LR 4.1; X-1208)

def is_id(word):
    """`[A-Z][A-Z0-9]*(-[A-Z0-9]+)+`."""
    parts = word.split("-")
    return len(parts) >= 2 and parts[0][:1] in UPPER and all(p and all(c in UPPER_DIGITS for c in p) for p in parts)


def text_lines(text):
    return [line[:-1] if line.endswith("\r") else line for line in text.split("\n")]


def _fence(line):
    body = line.lstrip(" ")
    if len(line) - len(body) > 3 or not body or body[0] not in "`~":
        return None
    n = len(body) - len(body.lstrip(body[0]))
    return (body[0], n) if n >= 3 else None


def _heading(line):
    body = line.lstrip(" ")
    if len(line) - len(body) > 3:
        return None
    level = len(body) - len(body.lstrip("#"))
    rest = body[level:]
    if not 1 <= level <= 6 or not (rest == "" or rest[0] in " \t"):
        return None
    text = rest.strip(" \t")
    opening = text.rstrip("#")
    if opening == "":
        text = ""
    elif opening[-1] in " \t":
        text = opening.rstrip(" \t")
    return level, text


def spec_items(text):
    """A Markdown text's items: headings outside fences whose first word is an ID, each to the next heading of the
    same or a higher level, less trailing blank lines."""
    lines = text_lines(text)
    heads, fence, comment = [], None, False
    for i, line in enumerate(lines):
        if comment:
            comment = "-->" not in line
            continue
        if fence:
            c, n = fence
            body = line.lstrip(" ")
            run = len(body) - len(body.lstrip(c))
            if len(line) - len(body) <= 3 and run >= n and all(x in " \t" for x in body[run:]):
                fence = None
            continue
        f = _fence(line)
        if f:
            fence = f
            continue
        # an HTML comment block (CommonMark's second kind) runs to the first line holding `-->` (D-1748)
        body = line.lstrip(" ")
        if len(line) - len(body) <= 3 and body.startswith("<!--"):
            comment = "-->" not in line
            continue
        h = _heading(line)
        if h:
            heads.append((i + 1, h[0], h[1]))
    out = []
    for k, (line, level, text) in enumerate(heads):
        parts = re.split(r"[ \t]", text, maxsplit=1)
        if not is_id(parts[0]):
            continue
        end = next((l for l, lv, _ in heads[k + 1:] if lv <= level), len(lines) + 1) - 1
        while end > line and lines[end - 1].strip(" \t") == "":
            end -= 1
        title = (parts[1] if len(parts) > 1 else "").strip(" \t")
        out.append({"id": parts[0], "title": title, "level": level, "line": line, "end_line": end})
    return out


def link_of(line):
    """The link a source line holds: {"verb", "column", "words": [(word, column)]}, or None."""
    space = " \t"
    i = 0
    while i < len(line) and line[i] in space:
        i += 1
    if line[i:i + 2] != "//":
        return None
    i += 2
    while i < len(line) and line[i] in space:
        i += 1
    start = i
    while i < len(line) and line[i] not in space:
        i += 1
    verb = line[start:i]
    if verb not in ("implements", "verifies") or not (i < len(line) and line[i] in space):
        return None
    words = []
    while i < len(line):
        if line[i] in space or line[i] == ",":
            i += 1
            continue
        at = i
        while i < len(line) and line[i] not in space and line[i] != ",":
            i += 1
        words.append((line[at:i], at + 1))
    if not words or not (words[0][0][:1] in UPPER and "-" in words[0][0]):
        return None
    return {"verb": verb, "column": start + 1, "words": words}


def comment_line(line):
    return line.lstrip(" \t").startswith("//")


def normal(path):
    # a manifest's and a command's paths are `/` paths, normalised as fortis-trace's `normal` does on every host: on
    # Windows os.path.normpath would write `\\`, and the same spec read under two spellings is read twice (D-2200)
    return posixpath.normpath(path) if path else "."


def shown(prefix, rel):
    return normal(f"{prefix}/{rel}") if prefix else normal(rel)


# ---------------------------------------------------------------- declarations over the reference tree

DECL_RULES = {"funcDecl": "func", "classDecl": "class", "enumDecl": "enum", "errorDecl": "error", "interfaceDecl": "interface",
              "typeDecl": "type", "constDecl": "const", "aspectDecl": "aspect", "observationDecl": "observation",
              "contractDecl": "contract", "mixinDecl": "mixin", "implementDecl": "implement", "testDecl": "test",
              "propertyDecl": "property"}
LINE_ENDS = ("NL", "NEWLINE")


def head_name(head):
    """The token after `func` in a function or method head."""
    kids = children(head)
    for i, k in enumerate(kids):
        if not is_node(k) and k.text == "func":
            if i + 1 >= len(kids):
                return None
            nxt = kids[i + 1]
            return tokens(nxt)[0] if is_node(nxt) else nxt
    return None


def line_span(node):
    ts = [t for t in tokens(node) if t.kind not in LINE_ENDS]
    if not ts:
        return 1, 1
    return ts[0].line, ts[-1].line + ts[-1].text.count("\n")


def declarations(tree, text):
    """A module's top-level declarations and their members (methods, fields and constants), in (line, column) order:
    kind, name, the name's position, the first and last lines, whether exported, and the owner's name for a member."""
    lines = text.split("\n")
    out = []
    for d in [c for c in children(tree) if name(c) == "declaration"]:
        exported = any(t.text == "export" for t in direct_tokens(d))
        body = next((c for c in children(d) if is_node(c) and name(c) in DECL_RULES), None)
        if body is None:
            continue
        kind = DECL_RULES[name(body)]
        fh = child(body, "funcHead")
        if fh is not None:
            tok = head_name(fh)
        elif kind == "implement":
            # an `implement` block is named by the type it is for, whose members its methods are (X-1200; D-1951)
            kids = children(body)
            at = next((i for i, k in enumerate(kids) if not is_node(k) and k.text == "for"), None)
            target = kids[at + 1] if at is not None and at + 1 < len(kids) else None
            tok = next((t for t in (tokens(target) if is_node(target) else [target] if target else []) if t.kind == "UPPER"), None)
        else:
            toks = direct_tokens(body)
            at = next((i for i, t in enumerate(toks) if t.text == kind), None)
            tok = toks[at + 1] if at is not None and at + 1 < len(toks) else None
            if tok is None:
                tok = next((t for t in toks if t.kind in ("UPPER", "LOWER", "STR")), None)
        if tok is None:
            continue
        first, last = line_span(d)
        out.append({"kind": kind, "name": tok.text, "line": tok.line, "column": tok.col, "exported": exported, "start": first, "end": last, "owner": None})
        for member in [n for n in walk(body) if name(n) == "methodHead"]:
            t = head_name(member)
            if t is None:
                continue
            member_first = first_token(member).line
            node = next((n for n in walk(body) if name(n) == "classMember" and child(n, "methodHead") is member), member)
            # a class member's aspects come first in its node (`aspectUse NL`): its documentation run is above them (D-1752)
            aspects, end = line_span(node)
            exported_m = 0 < member_first <= len(lines) and lines[member_first - 1].lstrip().startswith("export")
            out.append({"kind": "method", "name": t.text, "line": t.line, "column": t.col, "exported": exported_m, "start": member_first, "aspects": min(aspects, member_first), "end": end, "owner": tok.text})
        # its fields (an `inject` slot is one) and constants: members too, documented as a method is (X-1209, D-1926)
        for member in [n for n in walk(body) if name(n) == "classMember"]:
            decl = next((c for c in children(member) if is_node(c) and name(c) in ("fieldDecl", "injectDecl", "constDecl")), None)
            if decl is None:
                continue
            dt = direct_tokens(decl)
            if name(decl) == "fieldDecl":
                kind, t = "field", (dt[0] if dt else None)
            elif name(decl) == "injectDecl":
                kind, t = "field", next((x for x in dt if x.kind == "LOWER"), None)
            else:
                at = next((i for i, x in enumerate(dt) if x.text == "const"), None)
                kind, t = "const", (dt[at + 1] if at is not None and at + 1 < len(dt) else None)
            if t is None:
                continue
            # its own first line, after its aspects
            own = [k for k in children(member) if not (is_node(k) and name(k) == "aspectUse")]
            own_tokens = [x for k in own for x in (tokens(k) if is_node(k) else [k]) if x.kind not in LINE_ENDS]
            member_first = own_tokens[0].line if own_tokens else t.line
            aspects, end = line_span(member)
            exported_m = any(x.text == "export" for x in direct_tokens(member))
            out.append({"kind": kind, "name": t.text, "line": t.line, "column": t.col, "exported": exported_m, "start": member_first, "aspects": min(aspects, member_first), "end": end, "owner": tok.text})
    out.sort(key=lambda x: (x["line"], x["column"]))
    return out


# ---------------------------------------------------------------- the trace (X-1209) and the views (X-1210)

def record(code, message, file, line, column, item, subject, features):
    severity = "warning" if code in ("E-TRC-002", "E-TRC-003") else "error"
    return diagnostics.make(code, message, RULE, file, line, column, {"item": item, "subject": subject, "features": features}, severity=severity)


def positions(text):
    """The `specs` key's line and each feature's (line, column), read as the manifest reader reads sections."""
    specs, features, seen, current = 1, {}, False, None
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    for i, raw in enumerate(lines):
        line = raw[:-1] if raw.endswith("\r") else raw
        if not line.strip() or line.strip().startswith("#"):
            continue
        if line.startswith("  ") and current is not None:
            if current == "features":
                key = line.strip().partition(":")[0].strip()
                features.setdefault(key, (i + 1, len(line) - len(line.lstrip()) + 1))
            continue
        key, _, value = line.partition(":")
        key = key.strip()
        if key == "specs" and not seen:
            specs, seen = i + 1, True
        current = key if not value.strip() else None
    return specs, features


def markdown_below(root, base):
    out = []
    for b, _, files in os.walk(base):
        for f in files:
            p = os.path.join(b, f)
            if f.endswith(".md") and os.path.isfile(p):
                out.append(os.path.relpath(p, root).replace(os.sep, "/"))
    return out


class Refused(Exception):
    def __init__(self, rec):
        super().__init__(rec["message"])
        self.record = rec


class Traced:
    """A package read for tracing, as fortis-trace's `Traced` reads it."""

    def __init__(self, rec, directory):
        self.prefix = directory
        root = directory or "."
        manifest_path = os.path.join(root, "project.yaml")
        self.manifest = shown(directory, "project.yaml")
        try:
            package = project.Package(root)
        except project.ManifestError as error:
            raise Refused(resolve.manifest_record(error, manifest_path)) from None
        self.settings = project.trace_settings(package.manifest)
        with open(manifest_path, encoding="utf-8", newline="") as f:
            specs_line, feature_at = positions(f.read())
        self.modules = list(package.modules)
        self.specs, self.decls, self.unparsed, self.errors, self.files, self.items = [], [], [], [], [], {}
        self.refused = []
        files = set()
        for d in self.settings["specs"]:
            path = os.path.join(root, normal(d))
            if os.path.isdir(path):
                files.update(markdown_below(root, path))
            else:
                self.errors.append(record("E-TRC-004", f"`specs` names `{d}`, which is not a directory of the package", self.manifest, specs_line, 1, "", d, []))
        for f in self.settings["features"]:
            rel = normal(f["spec"])
            if os.path.isfile(os.path.join(root, rel)):
                files.add(rel)
            else:
                line, column = feature_at.get(f["name"], (1, 1))
                self.errors.append(record("E-TRC-004", f"feature `{f['name']}`: its spec `{f['spec']}` does not exist", self.manifest, line, column, "", f["spec"], [f["name"]]))
            for p in f["modules"]:
                if not any(m == p or m.startswith(p + ".") for m in self.modules):
                    line, column = feature_at.get(f["name"], (1, 1))
                    self.errors.append(record("E-TRC-004", f"feature `{f['name']}`: module prefix `{p}` matches no module of the package", self.manifest, line, column, "", p, [f["name"]]))
        for rel in sorted(files):
            file = shown(self.prefix, rel)
            features = self.spec_features(rel)
            try:
                with open(os.path.join(root, rel), encoding="utf-8", newline="") as f:
                    text = f.read()
            except (OSError, UnicodeDecodeError):
                self.errors.append(record("E-TRC-004", f"spec `{rel}` cannot be read as UTF-8 text", file, 1, 1, "", file, features))
                continue
            items = spec_items(text)
            for k, item in enumerate(items):
                if item["id"] in self.items:
                    s, i = self.items[item["id"]]
                    at, line = (self.specs[s]["file"], self.specs[s]["items"][i]["line"]) if s < len(self.specs) else (file, items[i]["line"])
                    message = f"item {item['id']} is also at {at}:{line}"
                    self.errors.append(record("E-TRC-004", message, file, item["line"], 1, item["id"], file, features))
                else:
                    self.items[item["id"]] = (len(self.specs), k)
            self.specs.append({"rel": rel, "file": file, "items": items, "lines": text_lines(text)})
        for path, module in package.modules.items():
            rel = os.path.relpath(module.file, root).replace(os.sep, "/")
            file = shown(self.prefix, rel)
            self.files.append(file)
            try:
                with open(module.file, encoding="utf-8", newline="") as f:
                    text = f.read()
            except Exception:  # noqa: BLE001  (an unreadable file)
                self.unparsed.append(file)
                continue
            # read as `check` reads a module (the reference's judgement, bin/fortis `judged`; X-1297): one it refuses is
            # not traced, and its records are all the trace and its views give (D-2025)
            tree, refused = judgement(rec, file, text, (path.split("."), package))
            if tree is None:
                self.unparsed.append(file)
                self.refused += refused
                continue
            lines = text_lines(text)
            documented = set()
            for d in declarations(tree, text):
                start = d.get("aspects", d["start"])
                while start > 1 and comment_line(lines[start - 2]):
                    start -= 1
                documented.update(range(start, d["start"]))
                # the comment lines between a declaration's aspects and its head belong to its run too (LANG-03-07;
                # X-1411), as `fortis doc` reads it
                between = [l for l in range(d["start"], d["line"]) if comment_line(lines[l - 1])]
                documented.update(between)
                links = [(l, link_of(lines[l - 1])) for l in [*range(start, d["start"]), *between]]
                owner = f"{path}.{d['owner']}" if d["owner"] is not None else None
                self.decls.append({**d, "module": path, "file": file, "doc_start": start, "owner": owner,
                                   "qualified": f"{owner or path}.{d['name']}", "links": [(l, k) for l, k in links if k]})
            # a link line in a comment that no documentation run holds links nothing, and is reported (X-1294; D-1952)
            code = set()
            for t in lexer.lex(text):
                if t.kind not in ("NL", "NEWLINE", "EOF"):
                    code.update(range(t.line, t.line + t.text.count("\n") + 1))
            for number, line in enumerate(lines, 1):
                link = None if number in code or number in documented else link_of(line)
                if link:
                    message = f"`{link['verb']}` line documents no declaration: a link sits in the comment lines directly above a declaration, a method, a field or a constant"
                    self.errors.append(record("E-TRC-004", message, file, number, link["column"], ", ".join(w for w, _ in link["words"]), "", self.covering(path)))
        for d in self.decls:
            features = self.covering(d["module"])
            for line, link in d["links"]:
                words = [w for w, _ in link["words"]]
                if link["verb"] == "verifies" and not is_test(d):
                    self.errors.append(record("E-TRC-004", f"`verifies` on {d['kind']} {d['qualified']}, which is not a test", d["file"], line, link["column"], ", ".join(words), d["qualified"], features))
                if link["verb"] == "implements" and is_test(d):
                    self.errors.append(record("E-TRC-004", f"`implements` on test {d['name']}: a test verifies items and implements none", d["file"], line, link["column"], ", ".join(words), d["qualified"], features))
                for word, column in link["words"]:
                    if not is_id(word):
                        message = f"`{link['verb']} {word}`: `{word}` is not an item ID"
                    elif word not in self.items:
                        message = f"`{link['verb']} {word}`: no spec of the package has an item {word}"
                    else:
                        continue
                    self.errors.append(record("E-TRC-001", message, d["file"], line, column, word, d["qualified"], features))

    def covering(self, module):
        return [f["name"] for f in self.settings["features"] if any(module == p or module.startswith(p + ".") for p in f["modules"])]

    def spec_features(self, rel):
        return [f["name"] for f in self.settings["features"] if normal(f["spec"]) == rel]

    def implementers(self, ident):
        return [{"declaration": d["qualified"], "file": d["file"], "line": d["line"], "column": d["column"]}
                for d in self.decls if not is_test(d) and names(d, "implements", ident)]

    def verifiers(self, ident):
        return [{"test": d["name"], "module": d["module"], "file": d["file"], "line": d["line"], "column": d["column"]}
                for d in self.decls if is_test(d) and names(d, "verifies", ident)]

    def trace(self, selected):
        rows, records = [], list(self.errors)
        listed_items, listed_decls = set(), set()
        for f in [f for f in self.settings["features"] if not selected or f["name"] in selected]:
            rel = normal(f["spec"])
            rows.append({"kind": "trace-feature", "feature": f["name"], "spec": shown(self.prefix, rel), "modules": f["modules"]})
            spec = next((s for s in self.specs if s["rel"] == rel), None)
            for item in (spec["items"] if spec else []):
                implemented = self.implementers(item["id"])
                if not implemented and (spec["rel"], item["id"], item["line"]) not in listed_items:
                    listed_items.add((spec["rel"], item["id"], item["line"]))
                    records.append(record("E-TRC-002", f"item {item['id']} has no `implements` line naming it", spec["file"], item["line"], 1, item["id"], spec["file"], self.spec_features(spec["rel"])))
                rows.append({"kind": "trace-item", "feature": f["name"], "id": item["id"], "title": item["title"], "file": spec["file"], "line": item["line"],
                             "implemented_by": implemented, "verified_by": self.verifiers(item["id"])})
            for k, d in enumerate(self.decls):
                covered = any(d["module"] == p or d["module"].startswith(p + ".") for p in f["modules"])
                if d["owner"] is not None or is_test(d) or not d["exported"] or not covered or k in listed_decls:
                    continue
                listed_decls.add(k)
                explained = implements_any(d) or any(m["owner"] == d["qualified"] and implements_any(m) for m in self.decls)
                if not explained:
                    records.append(record("E-TRC-003", f"exported {d['kind']} {d['qualified']} has no `implements` line", d["file"], d["line"], d["column"], "", d["qualified"], self.covering(d["module"])))
        records.sort(key=lambda r: (r["file"], r["line"], r["column"], r["code"], r["message"]))
        return rows, records

    def spec_view(self, ident):
        if ident not in self.items:
            return None
        s, i = self.items[ident]
        spec, item = self.specs[s], self.specs[s]["items"][i]
        return {"kind": "spec-item", "id": item["id"], "title": item["title"], "file": spec["file"], "line": item["line"], "end_line": item["end_line"],
                "features": self.spec_features(spec["rel"]), "text": "\n".join(spec["lines"][item["line"] - 1:item["end_line"]]),
                "implemented_by": self.implementers(ident), "verified_by": self.verifiers(ident)}

    def why(self, file, line):
        best = None
        for d in self.decls:
            if d["file"] == file and d["doc_start"] <= line <= d["end"]:
                if best is None or (d["doc_start"], -d["end"]) >= (best["doc_start"], -best["end"]):
                    best = d
        if best is None:
            return None
        owner = next((o for o in self.decls if not best["links"] and best["owner"] == o["qualified"]), None)
        source, through = (owner, owner["qualified"]) if owner else (best, None)
        links = []
        for _, link in source["links"]:
            for word, _ in link["words"]:
                found = self.items.get(word)
                spec, item = (self.specs[found[0]], self.specs[found[0]]["items"][found[1]]) if found else (None, None)
                links.append({"verb": link["verb"], "id": word, "title": item["title"] if item else None, "file": spec["file"] if spec else None,
                              "line": item["line"] if item else None, "through": through})
        features = [{"feature": n, "spec": shown(self.prefix, normal(next(f["spec"] for f in self.settings["features"] if f["name"] == n)))} for n in self.covering(best["module"])]
        return {"kind": "why", "declaration": best["qualified"], "declaration_kind": best["kind"], "file": best["file"], "line": best["line"],
                "column": best["column"], "features": features, "links": links}


def is_test(d):
    return d["kind"] in ("test", "property")


def names(d, verb, ident):
    return any(k["verb"] == verb and any(w == ident for w, _ in k["words"]) for _, k in d["links"])


def implements_any(d):
    return any(k["verb"] == "implements" for _, k in d["links"])


def line_of(value):
    """A record's line as `--format json` writes it: keys sorted, compact, each character as itself."""
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def judgement(rec, file, text, within):
    """A module as the reference's syntax runner judges it (bin/fortis `judged`; X-1297): (its tree, []) or (None, the
    records that refuse it). `within` is its path and its package, whose codes an error without one is not given (10.3)."""
    import error_codes
    import run  # noqa: E402  (the syntax runner keeps its records in module state)
    run.CURRENT_FILE[0] = file
    del run.RECORDS[:]
    ok, *_ = run.try_parse(rec, text, "module")
    if not ok and run.RECORDS and run.RECORDS[0]["code"] == "E-SYN-000":
        # judged again with its package's codes, which only a refused module needs read
        del run.RECORDS[:]
        run.CURRENT_PACKAGE[0] = (error_codes.code_module(within[0], within[1].name), error_codes.package_codes(within[1]))
        try:
            run.try_parse(rec, text, "module")
        finally:
            run.CURRENT_PACKAGE[0] = None
    if not ok and run.RECORDS:
        return None, list(run.RECORDS)
    try:
        return rec.parse(lexer.lex(text), "module"), []
    except Exception:  # noqa: BLE001  (a LexError or a ParseFailure the runner did not record)
        return None, []


def oracle_refused(t):
    """The stdout lines of trace, `view --spec` and `view --why` for a package one of whose modules the judgement
    refuses: the judgement's records alone (D-2025)."""
    return [line_of(r) for r in t.refused]


def oracle_trace(rec, directory, selected=()):
    """(stdout lines, exit status) that `fortisc trace --format json DIRECTORY SELECTED...` must give."""
    try:
        t = Traced(rec, directory)
    except Refused as refused:
        return [line_of(refused.record)], 1
    if t.unparsed:
        return oracle_refused(t), 1
    rows, records = t.trace(list(selected))
    status = 1 if t.unparsed or any(r["severity"] == "error" for r in records) else 0
    return [line_of(r) for r in rows] + [line_of(r) for r in records], status


# ---------------------------------------------------------------- the check

def fortisc(args, timeout=120):
    r = subprocess.run([FORTISC] + args, capture_output=True, text=True, cwd=ROOT, timeout=timeout, encoding="utf-8")
    return r.stdout, r.returncode, r.stderr


def headless(text):
    """A view's JSON line, less the declaration heads the oracle does not render."""
    value = json.loads(text)
    value.pop("head", None)
    for d in value.get("implemented_by", []):
        d.pop("head", None)
    return value


def traced_packages():
    """The fixtures, then every other package whose manifest names `specs` or `features`."""
    out = [f"conformance/trace/{d}" for d in sorted(os.listdir(FIXTURES)) if os.path.isfile(os.path.join(FIXTURES, d, "project.yaml"))]
    for base in ("conformance/packages", "examples"):
        for root, dirs, files in os.walk(os.path.join(ROOT, base)):
            dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d not in ("build", "target"))
            if "project.yaml" in files:
                text = open(os.path.join(root, "project.yaml"), encoding="utf-8").read()
                if re.search(r"^(specs|features)\s*:", text, re.M):
                    out.append(os.path.relpath(root, ROOT).replace(os.sep, "/"))   # as a command names it (D-2200)
    return out


def snapshot(dirs):
    """The packages' files (less build output, which other gate steps may write beside them at the same time)."""
    snap = {}
    for d in dirs:
        for root, subdirs, files in os.walk(os.path.join(ROOT, d)):
            subdirs[:] = [x for x in subdirs if not x.startswith(".") and x not in ("build", "target")]
            for f in files:
                p = os.path.join(root, f)
                st = os.stat(p)
                snap[p] = (st.st_size, st.st_mtime_ns)
    return snap


def main(argv):
    rec = parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))
    packages = traced_packages()
    before = snapshot(packages)
    problems, rows, codes_seen = [], [], set()

    def judge(ok, what):
        if not ok:
            problems.append(what)
        return ok

    for pkg in packages:
        directory = pkg + "/"
        expect_path = os.path.join(ROOT, pkg, "expect.json")
        fixture = pkg.startswith("conformance/trace/")
        expect = json.load(open(expect_path, encoding="utf-8")) if fixture and os.path.exists(expect_path) else {}
        agree = True
        for selected in [[]] + expect.get("features", []):
            got, status, _ = fortisc(["trace", "--format", "json", directory] + selected)
            want, want_status = oracle_trace(rec, directory, selected)
            same = got.splitlines() == want and status == want_status
            agree &= judge(same, f"{pkg} {selected}: fortisc trace differs from the oracle (exit {status}, oracle {want_status})"
                                 + ("" if same else f"\n  only fortisc: {sorted(set(got.splitlines()) - set(want))[:2]}\n  only oracle: {sorted(set(want) - set(got.splitlines()))[:2]}"))
        try:
            t = Traced(rec, directory)
        except Refused:
            t = None
        views = 0
        if t is not None:
            for ident in sorted(t.items):
                got, status, _ = fortisc(["view", "--spec", ident, directory, "--json"])
                views += 1
                if t.unparsed:
                    agree &= judge(status == 1 and got.splitlines() == oracle_refused(t), f"{pkg}: view --spec {ident} gives more than the judgement's records")
                    continue
                agree &= judge(status == 0 and headless(got) == t.spec_view(ident), f"{pkg}: view --spec {ident} differs from the oracle")
            lines_seen = set()
            for d in t.decls:
                for line in sorted({d["doc_start"], d["line"], d["end"]}):
                    if (d["file"], line) in lines_seen:
                        continue
                    lines_seen.add((d["file"], line))
                    got, status, _ = fortisc(["view", "--why", f"{d['file']}:{line}", "--json"])
                    views += 1
                    if t.unparsed:
                        agree &= judge(status == 1 and got.splitlines() == oracle_refused(t), f"{pkg}: view --why {d['file']}:{line} gives more than the judgement's records")
                        continue
                    agree &= judge(status == 0 and headless(got) == t.why(d["file"], line), f"{pkg}: view --why {d['file']}:{line} differs from the oracle")
            for file in t.files:
                if file in t.unparsed:
                    continue
                n = sum(1 for _ in open(os.path.join(ROOT, file), encoding="utf-8")) + 1
                outside = next((l for l in range(1, n + 1) if t.why(file, l) is None), None)
                if outside is not None:
                    _, status, _ = fortisc(["view", "--why", f"{file}:{outside}", "--json"])
                    views += 1
                    agree &= judge(status == 1, f"{pkg}: view --why {file}:{outside} (no declaration) exits {status}, not 1")
        if fixture:
            got, status, _ = fortisc(["trace", "--format", "json", directory])
            codes = sorted({json.loads(l)["code"] for l in got.splitlines() if '"code"' in l})
            codes_seen |= set(codes)
            agree &= judge(codes == sorted(expect.get("codes", [])) and status == expect.get("exit"), f"{pkg}: codes {codes} and exit {status}, expected {expect.get('codes')} and {expect.get('exit')}")
            text, _, _ = fortisc(["trace", "--format", "text", directory])
            golden = open(os.path.join(ROOT, pkg, "trace.txt"), encoding="utf-8").read()
            agree &= judge(text == golden, f"{pkg}: the text form differs from trace.txt")
            if expect.get("views"):
                shown_views = []
                for args in expect["views"]:
                    args = [a.replace("DIR/", directory) for a in args]
                    out, _, _ = fortisc(["view"] + args)
                    shown_views.append("$ fortis view " + " ".join(args) + "\n" + out)
                golden = open(os.path.join(ROOT, pkg, "views.txt"), encoding="utf-8").read()
                agree &= judge("\n".join(shown_views) == golden, f"{pkg}: the views' text form differs from views.txt")
        rows.append({"package": pkg, "agree": agree, "views": views})
        print(f"{'PASS' if agree else 'FAIL'} {pkg} ({views} views)")
    judge(codes_seen >= set(CODES), f"codes without a fixture: {sorted(set(CODES) - codes_seen)}")
    # invocations
    shop = "conformance/trace/shop/"
    for args, what in ((["trace", shop, "nosuch"], "an unknown feature"), (["view", "--spec", "NOPE-1", shop], "an item no spec holds"),
                       (["view", "--why", "conformance/no-package-here.ft:1"], "a file in no package"),
                       (["view", "--why", shop + "specs/checkout.md:1"], "a file that is not a module"), (["trace", "--colour"], "an unknown flag")):
        _, status, err = fortisc(args)
        judge(status == 2 and err.strip(), f"{what} ({' '.join(args)}) exits {status}, not 2")
    via_fortis = subprocess.run([*hostcmd.command(FORTIS), "trace", "--format", "json", shop], capture_output=True, text=True, cwd=ROOT, timeout=120, encoding="utf-8")
    direct, status, _ = fortisc(["trace", "--format", "json", shop])
    judge(via_fortis.stdout == direct and via_fortis.returncode == status, "bin/fortis trace differs from fortisc trace")
    checked = subprocess.run([FORTISC, "check", shop, "--format", "json"], capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
    judge(checked.returncode == 0, f"the shop fixture does not check: {checked.stdout[:200]}")
    unchanged = before == snapshot(packages)
    judge(unchanged, "the checked packages' files changed")
    print(f"{'PASS' if unchanged else 'FAIL'} never writes: {len(before)} files unchanged")
    for p in problems:
        print("FAIL " + p)
    print(f"\n{len(packages)} packages, {sum(r['agree'] for r in rows)} agree with the oracle; codes with fixtures: {', '.join(sorted(codes_seen & set(CODES)))}")
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"packages": rows, "problems": problems, "codes": sorted(codes_seen)}, open(os.path.join(ROOT, "build", "trace.json"), "w", encoding="utf-8", newline=""), indent=1)
    print("trace check: " + ("OK" if not problems else "FAILED"))
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
