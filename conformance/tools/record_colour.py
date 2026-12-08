"""The parts of a record's text, and their colours: on a terminal (`fortis`), and on the website (highlight.py).

`spans(text)` cuts the text that PROG-DIA-07 gives a record, of the compiler or of a running program, into (part, text)
pairs; joined, they are the text. It reads the text alone, so a record looks the same wherever its text is shown.
`paint` writes the pairs in a terminal's own sixteen colours, which follow the reader's theme. The colours add nothing that
the words do not say, and only a terminal gets them: a file, a pipe or `NO_COLOR` (no-color.org) has the plain text.
fortis_diag::colour is the same for `fortisc`; tests/cases/records/colour.json checks both. X-1363.

Parts:
  error, warning, info, pass    the word that says how bad it is: a severity, a log's level, `failure`, `FAIL`, a status
  code                          what happened: a diagnostic's or a failure's code
  place                         where: a file, with its line and column
  quiet                         the rule, class and status, and the words between the others
  label                         a field's name
  value                         a field's value
  name                          a name or source text that a message quotes in backticks
"""
from __future__ import annotations

import os
import re
from typing import List, Optional, Tuple

Span = Tuple[Optional[str], str]
DIAGNOSTIC = re.compile(r"(.+?:\d+:\d+)(: )(error|warning) ([EW]-[A-Z]+-\d+)( \[[^\]]*\] \([^()]*\):)( .*)?", re.ASCII)
FAILURE = re.compile(r"(failure) (\S+)( in )(\S+)(?:( at )(\S+:\d+))?(.*)", re.ASCII)
LOG = re.compile(r"(info|warn|error)(:)( .*)", re.ASCII)
ACCESS = re.compile(r"(access:)( \S+ \S+ )(\d{3})( in \S+)(?:( failed )(\S+))?(.*)", re.ASCII)
TEST = re.compile(r"(PASS|FAIL|ERROR)( .*)", re.ASCII)
FIELD = re.compile(r"( {4})([A-Za-z_]\w*)(:)( .*)?", re.ASCII)
EDIT = re.compile(r"( {6})(.+?:\d+:\d+-\d+:\d+)( -> )(.*)", re.ASCII)
NOTE = re.compile(r"( {2}(?:note|replay):)( .*)", re.ASCII)
PAIRS = re.compile(r"(.*?)( \()([A-Za-z_]\w*: .*)(\))(.*)", re.ASCII)
LEVEL = {"info": "info", "warn": "warning", "warning": "warning", "error": "error"}


def _quoted(text: str) -> List[Span]:
    """A message: what it quotes in backticks, and the rest."""
    return [("name" if i % 2 else None, f"`{p}`" if i % 2 else p) for i, p in enumerate(re.split(r"`([^`]*)`", text))]


def _pairs(text: str) -> List[Span]:
    """`... (name: value, name: value)...`: a log's fields or a failure's payload, at its first such bracket."""
    m = PAIRS.fullmatch(text)
    if m is None:
        return _quoted(text)
    out = _quoted(m.group(1)) + [("quiet", m.group(2))]
    for i, pair in enumerate(re.split(r", (?=[A-Za-z_][A-Za-z0-9_]*: )", m.group(3))):
        name, value = pair.split(": ", 1)
        out += [("quiet", ", ")] if i else []
        out += [("label", name), ("quiet", ": "), ("value", value)]
    return out + [("quiet", m.group(4))] + _quoted(m.group(5))


def _line(line: str) -> List[Span]:
    if m := DIAGNOSTIC.fullmatch(line):
        return [("place", m.group(1)), ("quiet", m.group(2)), (LEVEL[m.group(3)], m.group(3)), (None, " "), ("code", m.group(4)), ("quiet", m.group(5))] + _quoted(m.group(6) or "")
    if m := FAILURE.fullmatch(line):
        return [("error", "failure"), (None, " "), ("code", m.group(2)), ("quiet", m.group(3)), (None, m.group(4)), ("quiet", m.group(5) or ""), ("place", m.group(6) or "")] + _pairs(m.group(7))
    if m := ACCESS.fullmatch(line):
        status = {"4": "warning", "5": "error"}.get(m.group(3)[0], "pass")
        return [("quiet", m.group(1)), (None, m.group(2)), (status, m.group(3)), ("quiet", m.group(4)), ("quiet", m.group(5) or ""), ("code", m.group(6) or ""), ("quiet", m.group(7))]
    if m := LOG.fullmatch(line):
        return [(LEVEL[m.group(1)], m.group(1)), ("quiet", ":")] + _pairs(m.group(3))
    if m := TEST.fullmatch(line):
        return [("pass" if m.group(1) == "PASS" else "error", m.group(1)), (None, m.group(2))]
    if m := EDIT.fullmatch(line):
        return [(None, m.group(1)), ("place", m.group(2)), ("quiet", m.group(3)), ("value", m.group(4))]
    if m := FIELD.fullmatch(line):
        return [(None, m.group(1)), ("label", m.group(2)), ("quiet", m.group(3)), ("value", m.group(4) or "")]
    if m := NOTE.fullmatch(line):
        return [("quiet", m.group(1)), (None, m.group(2))]
    if line.startswith("defect "):
        return [("error", "defect"), (None, line[6:])]
    return [(None, line)]


def spans(text: str) -> List[Span]:
    """The parts of a record's text in order, neighbours of one part joined and empty ones left out."""
    out: List[Span] = []
    for i, line in enumerate(text.split("\n")):
        for part, piece in ([(None, "\n")] if i else []) + _line(line):
            if piece and out and out[-1][0] == part:
                out[-1] = (part, out[-1][1] + piece)
            elif piece:
                out.append((part, piece))
    return out


# a terminal's own colours, by number: its theme decides the shades. The website's are the palette's (highlight.py).
ANSI = {"error": "1;31", "warning": "1;33", "info": "1;34", "pass": "1;32", "code": "1", "place": "36", "quiet": "2", "label": "35", "value": "32", "name": "1"}


def painted(text: str) -> str:
    return "".join(f"\x1b[{ANSI[part]}m{piece}\x1b[0m" if part else piece for part, piece in spans(text))


def wanted(stream) -> bool:
    """Whether a stream is a terminal that shows colours, and the reader has not turned them off."""
    if os.environ.get("NO_COLOR") or os.environ.get("TERM") in (None, "", "dumb"):
        return False
    try:
        return stream.isatty()
    except (AttributeError, ValueError):
        return False


def paint(text: str, stream) -> str:
    return painted(text) if wanted(stream) else text
