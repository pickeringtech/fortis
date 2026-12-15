"""A string literal's escapes (Language Reference 3.6; D-1911). `\\\\`, `\\"`, `\\$`, `\\n`, `\\t`, `\\r` and `\\0` are the
escapes 3.6 gives; a backslash before any other character makes that character stand for itself, silently, so `"\\u{1b}"`
is the text `u{1b}`, where a reader expects another language's Unicode escape. Edition 1 keeps that meaning (LR 4.8), and
`check` and `test` give the warning `E-NAM-014` at each such escape, in a string or a byte string, with a correction that
writes the character alone, which is what it means; Edition 2 refuses it. A raw string has no escapes. fortis-syntax's
`escapes`, which gives the same records."""
from typing import List

import diagnostics

# the characters 3.6 gives an escape for
ESCAPES = frozenset('\\"$ntr0')
# the token kinds whose text takes escapes: a string and a byte string
KINDS = ("STR", "BYTES")
# the token kinds whose text holds holes (`interps`), each an expression whose own strings take escapes: a string, a
# fenced block and a template
HOLED = ("STR", "BLOCK", "TEMPLATE")


def warnings(file: str, toks) -> List[dict]:
    """One `E-NAM-014` warning at each escape of `toks`' strings that 3.6 does not give, in source order: in a string's
    own text, never inside its holes, and in the strings of every hole of a string, a fenced block or a template, which
    are read as the expressions they are, so a raw string there has none (D-3089, D-3012). A string is on one line
    (3.6), so a character's column is its token's plus its place in the token's text."""
    out = []
    for tok in toks:
        if tok.kind in KINDS:
            out += _literal(file, tok)
        if tok.kind in HOLED:
            for source, line, col in getattr(tok, "interps", None) or ():
                out += warnings(file, _hole(source, line, col))
    return out


def _hole(source: str, line: int, col: int):
    """A hole's tokens, at their places in the module, or none when it does not lex (the syntax check reports it)."""
    import lexer
    try:
        inner = lexer.lex(source)
    except Exception:  # noqa: BLE001
        return []
    for t in inner:
        t.line += line - 1
        t.col += col - 1
    return inner


def _literal(file: str, tok) -> List[dict]:
    """The warnings of a string's own text, its holes left out: each hole is `${`, its source and `}`."""
    holes = [(c - tok.col - 2, c - tok.col + len(src) + 1) for src, ln, c in getattr(tok, "interps", None) or () if ln == tok.line]
    out = []
    text, i = tok.text, 0
    while i < len(text) - 1:
        hole = next((h for h in holes if h[0] <= i < h[1]), None)
        if hole is not None:
            i = hole[1]
            continue
        if text[i] != "\\":
            i += 1
            continue
        c = text[i + 1]
        if c not in ESCAPES:
            column = tok.col + i
            shown = "\\" + c
            edit = {"file": file, "line": tok.line, "column": column, "end_line": tok.line, "end_column": column + 1, "replacement": ""}
            out.append(diagnostics.make(
                "E-NAM-014", f"`{shown}` is not an escape: it stands for `{c}` alone, and Edition 2 refuses it; write `{c}`, or "
                f"`\\\\{c}` for a backslash before `{c}` (3.6)", "LANG-03-09", file, tok.line, column,
                {"name": shown, "candidates": [c, "\\" + shown]}, severity="warning",
                correction={"kind": "write the character alone", "edits": [edit]}))
        i += 2
    return out
