"""Editions (Language Reference 4.8): the editions this toolchain knows and the forms each one retires.

Fortis 1.0 fixes edition 1, which retires nothing. A manifest without `edition` is edition 1 (X-1244). Each module
is judged by its own package's edition, so packages of different editions build together. An edition only refuses
forms, each with a diagnostic and a correction; it never disables a check (PROG-FND-04), so the backends never read
it. compiler/crates/fortis-names/src/edition.rs is the same table for the production frontend.

Edition 2 exists only for the tests (X-1245). The unit tests register it with `test_edition()`, which no command
calls; a test that runs the reference toolchain as a process runs it through tests/python/edition_rules/
fortis_test_edition.py, which registers it first. No environment or argument reaches it from `bin/fortis` (X-1328), as
no environment reaches it in a release build of fortisc (its FORTIS_TEST_EDITION=2 is read only by a build with debug
assertions). It retires one form, `export` on the entry module's `main` (4.6), which `fortis fmt` removes, so
`fortis migrate` reaches it mechanically.
"""
from __future__ import annotations

from contextlib import contextmanager

import tree
from lexer import Token

# The editions users see. A release that adds an edition appends it here and to edition.rs.
EDITIONS = (1,)
TEST_EDITION = 2
_TEST = [False]
# The forms each edition refuses, by name: an edition retires every form an earlier one did.
RETIRES = {1: (), TEST_EDITION: ("exported-entry-main",)}


def test_edition_enabled() -> bool:
    return _TEST[0]


@contextmanager
def test_edition():
    """Register the test-only edition for the tests inside the block, and restore the table after it."""
    saved = _TEST[0]
    _TEST[0] = True
    try:
        yield
    finally:
        _TEST[0] = saved


def known() -> list:
    return list(EDITIONS) + ([TEST_EDITION] if test_edition_enabled() else [])


def latest() -> int:
    return known()[-1]


def known_text() -> str:
    """`edition 1`, or `editions 1 and 2`."""
    k = [str(e) for e in known()]
    return f"edition {k[0]}" if len(k) == 1 else "editions " + ", ".join(k[:-1]) + " and " + k[-1]


def parse(value) -> int:
    """The edition a manifest's `edition` value states. A value that is not the decimal spelling of an edition this
    toolchain knows raises ValueError with the correction."""
    text = value if isinstance(value, str) else ""
    if text in [str(e) for e in known()]:
        return int(text)
    raise ValueError(refusal(text))


def refusal(written: str) -> str:
    """The refusal of an `edition` value, quoting it as the manifest writes it (`edition: [1]`; D-2084), with the
    correction. edition.rs's `refusal`."""
    return (f"`edition: {written}` is not an edition this toolchain knows; it knows {known_text()}: "
            f"state one of them, or leave `edition` out for edition 1")


def removal_end(module_tree, export) -> int:
    """The end column of the edit that removes a retired `export` (`export ` on the entry `main`): the word and the
    blanks after it, up to the next token on its line (4.8; D-2084). edition.rs's `removal_end`."""
    toks = tree.tokens(module_tree)
    at = next((i for i, t in enumerate(toks) if t.line == export.line and t.col == export.col), None)
    nxt = toks[at + 1] if at is not None and at + 1 < len(toks) else None
    return nxt.col if nxt is not None and nxt.line == export.line else export.col + len(export.text)


def stated_twice() -> str:
    """The refusal of an `edition` key stated twice (4.8): it names the editions this toolchain knows and the
    correction, as an unknown edition's does (X-1328)."""
    return (f"`edition` is stated twice; this toolchain knows {known_text()}: state one of them once, or leave "
            f"`edition` out for edition 1")


def retires(edition: int) -> tuple:
    return RETIRES.get(edition, ())


def retired_forms(module_tree, entry: bool, edition: int) -> list:
    """(token, message) for each form of the module that its package's edition retires. `entry` says whether the
    module is its package's entry module and not one of its exports (an exported entry keeps a library role)."""
    out = []
    if "exported-entry-main" in retires(edition) and entry and module_tree is not None:
        for decl in tree.children(module_tree):
            if tree.name(decl) != "declaration":
                continue
            export = next((c for c in tree.children(decl) if isinstance(c, Token) and c.text == "export"), None)
            func = next((c for c in tree.children(decl) if tree.name(c) == "funcDecl"), None)
            if export is None or func is None:
                continue
            head = tree.direct_tokens(tree.find(func, "funcHead"))
            at = next((i for i, t in enumerate(head) if t.text == "func"), None)
            if at is not None and at + 1 < len(head) and head[at + 1].text == "main":
                out.append((export, f"edition {edition} does not accept `export` on the entry `main`: the runtime "
                                    f"calls it and nothing imports it (4.6); remove `export` (`fortis migrate` does)"))
    return out


def edition_line(manifest_text: str, edition: int) -> str:
    """The manifest with `edition: N` stated: the value of an existing top-level `edition` line replaced, or a line
    added after `version` (after the last top-level key when there is none). Every other byte is kept."""
    lines = manifest_text.split("\n")
    line = f"edition: {edition}"
    top = [i for i, l in enumerate(lines) if l and not l[0].isspace() and not l.startswith("#") and ":" in l]
    for i in top:
        if lines[i].split(":", 1)[0].strip() == "edition":
            # a comment after the value is kept, with the blanks before it (X-1328)
            from project import without_comment  # project imports this module
            body = lines[i][:-1] if lines[i].endswith("\r") else lines[i]
            kept = without_comment(body)
            comment = body[len(kept):]
            blanks = kept[len(kept.rstrip()):] if comment else ""
            lines[i] = line + blanks + comment + ("\r" if lines[i].endswith("\r") else "")
            return "\n".join(lines)
    version = next((i for i in top if lines[i].split(":", 1)[0].strip() == "version"), None)
    at = version if version is not None else (top[-1] if top else None)
    if at is None:
        return manifest_text + ("" if manifest_text.endswith("\n") or not manifest_text else "\n") + line + "\n"
    ending = "\r" if lines[at].endswith("\r") else ""
    lines.insert(at + 1, line + ending)
    return "\n".join(lines)
