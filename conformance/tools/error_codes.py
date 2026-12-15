"""An `error` declaration's `code` (LR 10.3; X-1364, for review): the stable name that logs, HTTP answers and callers
match on, so every error writes one and no two errors of a package share it.

- A declaration without one does not parse. Its record says so (`missing`) and its correction writes a suggested code.
- The suggestion (`suggested`) is one rule: the module's name, a dot, and the error's name, each word in snake case
  (`orders.too_many` for `TooMany` in the module `orders`). A file outside every package is the module its file name
  gives. A package's module named `errors`, where it keeps its exported errors, gives the package's name instead
  (`code_module`; X-1401). A code the package already declares is never suggested: `_2`, `_3` and so on follow it.
- Two errors of one package with the same code are the warning `E-NAM-012` at the second, and an empty code is the warning
  `E-NAM-013` (`warnings`). Edition 1 accepts both programs (4.8), so neither is an error.

A code is the text between its quotes, as every backend reads it. fortis-syntax's `error_codes` is the same module for
the production toolchain, and tests/cases/names/error_codes.json holds both to it."""
from __future__ import annotations

import re
from typing import Iterable, List, Optional, Set, Tuple

import characters
import diagnostics
import lexer
import parser
import tree

WHY = "the stable name that logs, HTTP answers and callers match on"


def snake(name: str) -> str:
    """A name in snake case, as a configuration key or a metric spells it (Platform 6.6; checker/literals.py): an
    underscore before each capital that follows a lower-case letter or a digit, then lower case."""
    return re.sub(r"[A-Z]", lambda m: m.group().lower(), re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name))


def segment(name: str) -> str:
    """One part of a module's name as a code writes it: snake case, every run of other characters one underscore, and
    nothing before its first letter (`02_outcomes` gives `outcomes`)."""
    return re.sub(r"[^a-z0-9]+", "_", snake(name)).lstrip("0123456789_").rstrip("_")


def file_module(file: str) -> List[str]:
    """The module a file checked on its own is: its file name without `.ft`, one part whatever it holds."""
    name = file.replace("\\", "/").rsplit("/", 1)[-1]
    return [name[:-3] if name.endswith(".ft") else name]


def code_module(module: Iterable[str], package: str = "") -> List[str]:
    """The parts of a package module's name that a suggested code starts with. A package keeps its exported errors in a
    module named `errors` (src/errors.ft, one per folder in a large package; a convention, the owner's decision of 9
    December 2026, X-1401), so that part is left out, and where nothing is left the package's name stands in its place:
    `notes.no_such_note` for `NoSuchNote` in the package `notes`'s `errors`, `billing.too_many` in `billing.errors`.
    A file checked on its own has no package, and keeps its file's name."""
    parts = list(module)
    if parts and parts[-1] == "errors" and package:
        return parts[:-1] or package.split(".")
    return parts


def suggested(module: Iterable[str], name: str, taken: Set[str]) -> str:
    """The code suggested for the error `name` of `module` (its name's parts), none of `taken`."""
    parts = [p for p in map(segment, module) if p] or ["app"]
    base = code = ".".join(parts + [snake(name)])
    n = 1
    while code in taken:
        n += 1
        code = f"{base}_{n}"
    return code


def _skip(toks, i: int) -> int:
    while toks[i].kind == "NL":
        i += 1
    return i


def _opens(toks, i: int) -> bool:
    """Whether `toks[i]` is the `{` of an `error` declaration."""
    return i >= 2 and toks[i].text == "{" and toks[i - 1].kind == "UPPER" and toks[i - 2].kind == "KW" and toks[i - 2].text == "error"


def declared(toks) -> Set[str]:
    """The codes a module's errors declare, from its tokens: the module need not parse."""
    out = set()
    for i in range(2, len(toks)):
        if _opens(toks, i):
            j = _skip(toks, i + 1)
            if [t.text for t in toks[j:j + 2]] == ["code", ":"] and toks[j + 2].kind == "STR":
                out.add(toks[j + 2].text[1:-1])
    return out


def package_codes(package) -> Set[str]:
    """The codes the errors of a package's modules declare, those of a module that does not parse, or that was not read
    yet, included."""
    out: Set[str] = set()
    for m in package.modules.values():
        if m.tree is not None:
            out |= {code_token(d).text[1:-1] for d in m.decls if d["kind"] == "error"}
            continue
        try:
            out |= declared(lexer.lex(m.source if m.source is not None else open(m.file, encoding="utf-8", newline="").read()))
        except (lexer.LexError, OSError, UnicodeDecodeError):
            pass
    return out


def code_token(decl):
    return next(t for t in tree.direct_tokens(decl["node"]) if t.kind == "STR")


def _items(toks, i: int) -> Tuple[List[Tuple[str, int, int]], Optional[int]]:
    """The items of an error's body after its `{` at `i`, in any order, each (word, first token, last token), and its
    `}`; None for the `}` when something else is written there."""
    items: List[Tuple[str, int, int]] = []
    i = _skip(toks, i + 1)
    while toks[i].text != "}":
        word, last = toks[i].text, i + 2
        if word == "payload" and toks[i + 1].text == "{":
            depth, last = 1, i + 1
            while depth and toks[last].kind != "EOF":
                last += 1
                depth += {"{": 1, "}": -1}.get(toks[last].text, 0) if toks[last].kind == "PUNCT" else 0
        elif not (word in ("code", "message") and toks[i + 1].text == ":" and toks[i + 2].kind == "STR"):
            return items, None
        if toks[last].kind == "EOF":
            return items, None
        items.append((word, i, last))
        i = _skip(toks, last + 1)
    return items, i


def apply(src: str, edits) -> str:
    """A text with a correction's edits made: (line, column, end line, end column, replacement), none overlapping."""
    starts = [0]
    for line in src.split("\n"):
        starts.append(starts[-1] + len(line) + 1)
    for line, col, end_line, end_col, new in sorted(edits, reverse=True):
        src = src[:starts[line - 1] + col - 1] + new + src[starts[end_line - 1] + end_col - 1:]
    return src


def _holds(rec, src: str, edits, start: str, at: Tuple[int, int]) -> bool:
    """Whether the corrected text reads, by `start`, past the error declared at `at`: whole, or failing only further on
    (another error without a code, or a later mistake of its own)."""
    try:
        toks = lexer.lex(apply(src, edits))
    except lexer.LexError:
        return False
    try:
        rec.parse(toks, start)
        return True
    except parser.ParseFailure as e:
        opening = next((i for i in range(2, len(toks)) if _opens(toks, i) and (toks[i - 2].line, toks[i - 2].col) == at), None)
        if opening is None:
            return False
        close = _items(toks, opening)[1]
        return close is not None and (e.token.line, e.token.col) > (toks[close].line, toks[close].col)


def unnamed(toks, idx: int) -> Optional[Tuple[int, Optional[int]]]:
    """Where the parse failed at `toks[idx]` because an `error` declaration does not write its `code` first: its name's
    index, and its `{`'s, or None for a declaration with no body at all."""
    i = idx
    while i > 0 and toks[i - 1].kind == "NL":
        i -= 1
    if _opens(toks, i - 1) and toks[idx].text != "code":
        return i - 2, i - 1
    if i >= 2 and toks[idx].kind in ("NL", "EOF") and toks[i - 1].kind == "UPPER" and toks[i - 2].kind == "KW" and toks[i - 2].text == "error":
        return i - 1, None
    return None


def missing(rec, src: str, toks, idx: int, start: str, module: Iterable[str], taken: Set[str]):
    """The record of an `error` declaration the parse refused at `toks[idx]` because it does not write its `code` first:
    (message, correction's kind, its edits), the last two None when no edit leaves a declaration that reads; None when
    the parse failed for another reason."""
    found = unnamed(toks, idx)
    if found is None:
        return None
    name_at, opening = found
    name, head = toks[name_at], toks[name_at - 1]
    lines = src.split("\n")

    def lead(line: int) -> str:
        text = lines[line - 1]
        return text[:len(text) - len(text.lstrip(" \t"))]

    def end(i: int) -> Tuple[int, int]:
        return toks[i].line, toks[i].col + len(toks[i].text)
    indent = lead(head.line)
    items, close = _items(toks, opening) if opening is not None else ([], None)
    written = next((x for x in items if x[0] == "code"), None)
    edits: List[Tuple[int, int, int, int, str]] = []
    if written is not None:
        # the code is there, after the payload or the message: the declaration writes it first
        message, kind = f"the `code` of error `{name.text}` comes first in its braces, before its `payload` and its `message` (10.3)", "write the code first"
        first, code = toks[items[0][1]], toks[written[1]]
        text = f"code: {toks[written[2]].text}"
        if first.line > toks[opening].line and lines[code.line - 1].strip() == text and code.line < len(lines):
            edits = [(first.line, first.col, first.line, first.col, f"{text}\n{lead(first.line)}"), (code.line, 1, code.line + 1, 1, "")]
    else:
        text = f'code: "{suggested(module, name.text, taken)}"'
        message, kind = f"error `{name.text}` needs a `code`, {WHY}: write `{text}` first in its braces (10.3)", "give the error a code"
        if opening is None:
            edits = [(*end(name_at), *end(name_at), f" {{\n{indent}  {text}\n{indent}}}")]
        elif close is not None:
            places = [(opening, opening)] + [(a, b) for _, a, b in items] + [(close, close)]
            for k, ((_, before), (after, _)) in enumerate(zip(places, places[1:])):
                t, inner = toks[after], "" if after == close else "  "
                if k == 0 and t.line > toks[before].line:
                    edits.append((t.line, t.col, t.line, t.col, f"{'' if inner else '  '}{text}\n{lead(t.line)}"))
                elif t.line == end(before)[0]:          # each item ends its line, so one written on one line is laid out
                    edits.append((*end(before), t.line, t.col, (f"\n{indent}  {text}" if k == 0 else "") + f"\n{indent}{inner}"))
    if not edits or not _holds(rec, src, edits, start, (head.line, head.col)):
        return message, None, None
    return message, kind, edits


def warnings(modules, package: str = "") -> List[dict]:
    """The warnings on the codes of one package's errors: `modules` gives, in the check's order, each module's path (""
    for a file checked on its own), its file as its records name it, and its declarations; `package` is the package's
    name, which a suggested code of its `errors` module starts with (`code_module`)."""
    errors = [(path, file, d, code_token(d)) for path, file, decls in modules for d in decls if d["kind"] == "error"]
    taken = {tok.text[1:-1] for *_, tok in errors}
    first, out = {}, []
    for path, file, d, tok in errors:
        code, name = tok.text[1:-1], d["name"]
        if not code:
            new = suggested(code_module(path.split("."), package) if path else file_module(file), name, taken)
            taken.add(new)
            edit = {"file": file, "line": tok.line, "column": tok.col, "end_line": tok.line, "end_column": tok.col + len(tok.text), "replacement": f'"{new}"'}
            out.append(diagnostics.make("E-NAM-013", f"the `code` of error `{name}` is empty; it is {WHY}: write one, such as `\"{new}\"` (10.3)", "LANG-10-07",
                                        file, tok.line, tok.col, {"name": name, "candidates": [new]}, severity="warning",
                                        correction={"kind": "give the error a code", "edits": [edit]}))
        elif code in first:
            where, other = first[code]
            of = f" of module `{where}`" if where != path else ""
            out.append(diagnostics.make("E-NAM-012", f"error `{name}` has the code `{characters.visible(code)}`, which error `{other}`{of} already has: a code is unique in its package, "
                                        "so that logs, HTTP answers and callers can tell the two apart; give one of them another (10.3)", "LANG-10-07",
                                        file, tok.line, tok.col, {"name": code, "candidates": [f"{where}.{other}" if where != path else other]}, severity="warning"))
        else:
            first[code] = (path, name)
    return out
