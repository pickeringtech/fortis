"""The YAML of Prometheus rules and configuration files, of `promtool test rules` files and of OpenTelemetry Collector
configurations, with the line and column of every value (X-1412): what the query check (telemetry/querycheck.py) and
the gate's monitoring step read.

One document of block mappings and sequences (a sequence's items may be compact mappings), flow sequences and
mappings over several lines, plain scalars (over several lines in block context), single- and double-quoted scalars,
literal (`|`) and folded (`>`) block scalars with their chomping and indentation indicators, and `#` comments. Every
scalar is read as text, as Prometheus's own reader reads into its string fields; `null` and `~` are kept as written.
Anchors, aliases, tags, directives, complex keys and a second document are refused with their line, never guessed at
(telemetry/yamlite.py, the plans' reader, refuses more)."""
from __future__ import annotations

import re
from typing import List, Optional, Tuple


class YamlError(Exception):
    def __init__(self, message: str, line: int, column: int = 1):
        super().__init__(f"line {line}: {message}")
        self.message, self.line, self.column = message, line, column


class Scalar:
    __slots__ = ("value", "line", "column", "style")

    def __init__(self, value: str, line: int, column: int, style: str):
        self.value, self.line, self.column, self.style = value, line, column, style

    def plain(self):
        return self.value


class Mapping:
    __slots__ = ("items", "line", "column")

    def __init__(self, line: int, column: int):
        self.items: List[Tuple[Scalar, object]] = []
        self.line, self.column = line, column

    def get(self, key: str, default=None):
        for k, v in self.items:
            if k.value == key:
                return v
        return default

    def keys(self) -> List[str]:
        return [k.value for k, _ in self.items]

    def plain(self):
        return {k.value: (v.plain() if v is not None else None) for k, v in self.items}


class Sequence:
    __slots__ = ("items", "line", "column")

    def __init__(self, line: int, column: int):
        self.items: List[object] = []
        self.line, self.column = line, column

    def plain(self):
        return [v.plain() if v is not None else None for v in self.items]


ESCAPES = {"0": "\0", "a": "\a", "b": "\b", "t": "\t", "\t": "\t", "n": "\n", "v": "\v", "f": "\f", "r": "\r", "e": "\x1b",
           " ": " ", '"': '"', "/": "/", "\\": "\\", "N": "\x85", "_": "\xa0", "L": " ", "P": " "}


def _comment_at(text: str, i: int) -> bool:
    return text[i] == "#" and (i == 0 or text[i - 1] in " \t")


def _strip_comment(text: str) -> str:
    """A plain scalar's text without a trailing comment."""
    for i, c in enumerate(text):
        if _comment_at(text, i):
            return text[:i].rstrip()
    return text.rstrip()


class Reader:
    def __init__(self, text: str):
        if text.startswith("﻿"):
            text = text[1:]
        text = text.replace("\r\n", "\n")
        self.lines = (text[:-1] if text.endswith("\n") else text).split("\n")
        self.i = 0

    # -- lines ----------------------------------------------------------------------------------------------------

    def _blank(self, k: int) -> bool:
        s = self.lines[k].strip()
        return not s or s.startswith("#")

    def _skip(self) -> None:
        while self.i < len(self.lines) and self._blank(self.i):
            self.i += 1

    def _indent(self, k: int) -> int:
        line = self.lines[k]
        n = len(line) - len(line.lstrip(" "))
        if line[n:n + 1] == "\t":
            raise YamlError("a tab indents this line; YAML indents with spaces", k + 1, n + 1)
        return n

    # -- the document ---------------------------------------------------------------------------------------------

    def document(self):
        self._skip()
        if self.i < len(self.lines) and self.lines[self.i].startswith("%"):
            raise YamlError("a directive: this reader takes one plain document", self.i + 1)
        if self.i < len(self.lines) and re.match(r"---(\s|$)", self.lines[self.i]):
            rest = self.lines[self.i][3:].strip()
            if rest and not rest.startswith("#"):
                raise YamlError("content after `---` on its line", self.i + 1, 5)
            self.i += 1
            self._skip()
        if self.i >= len(self.lines):
            return None
        node = self.node(self._indent(self.i), -1)
        self._skip()
        if self.i < len(self.lines):
            line = self.lines[self.i]
            if re.match(r"---(\s|$)", line):
                raise YamlError("a second document: this reader takes one", self.i + 1)
            if re.match(r"\.\.\.(\s|$)", line):
                self.i += 1
                self._skip()
                if self.i < len(self.lines):
                    raise YamlError("text after the document's end", self.i + 1)
            else:
                raise YamlError("this line is not part of the structure above it (check its indentation)", self.i + 1,
                                self._indent(self.i) + 1)
        return node

    def node(self, col: int, parent: int):
        """The block node whose first line is self.i, starting at column `col` (0-based), inside a parent at `parent`."""
        line = self.lines[self.i]
        rest = line[col:]
        self._refuse(rest, self.i, col)
        if rest == "-" or rest.startswith("- ") or rest.startswith("-\t"):
            return self.sequence(col)
        if self._key(rest) is not None:
            return self.mapping(col)
        return self.scalar_at(self.i, col, parent)

    def _refuse(self, rest: str, k: int, col: int) -> None:
        c = rest[:1]
        if c in ("&", "*", "!"):
            raise YamlError({"&": "an anchor", "*": "an alias", "!": "a tag"}[c] + ": this reader does not follow them", k + 1, col + 1)
        if c == "?" and rest[1:2] in (" ", ""):
            raise YamlError("a complex key: this reader takes plain or quoted keys", k + 1, col + 1)

    def _key(self, rest: str) -> Optional[Tuple[Scalar, int]]:
        """The key that starts `rest` and the offset of its value, or None when `rest` is not `key: value`."""
        if not rest or rest[0] in "#[{" or (rest[0] == "-" and rest[1:2] in (" ", "\t", "")):
            return None
        if rest[0] in "\"'":
            end = _quote_end(rest, 0)
            if end is None:
                return None
            j = end
            while j < len(rest) and rest[j] in " \t":
                j += 1
            if j < len(rest) and rest[j] == ":" and (j + 1 == len(rest) or rest[j + 1] in " \t"):
                return Scalar(_unquote(rest[:end], self.i + 1, 0), 0, 0, "double" if rest[0] == '"' else "single"), j + 1
            return None
        depth = 0
        for j, c in enumerate(rest):
            if _comment_at(rest, j):
                return None
            if c in "[{":
                depth += 1
            elif c in "]}":
                depth -= 1
            elif c == ":" and depth <= 0 and (j + 1 == len(rest) or rest[j + 1] in " \t"):
                key = rest[:j].rstrip()
                if not key:
                    return None
                return Scalar(key, 0, 0, "plain"), j + 1
        return None

    def _marker(self) -> bool:
        return bool(re.match(r"(---|\.\.\.)(\s|$)", self.lines[self.i]))

    def mapping(self, col: int) -> Mapping:
        m = Mapping(self.i + 1, col + 1)
        while True:
            self._skip()
            if self.i >= len(self.lines) or self._indent(self.i) != col or self._marker():
                return m
            line = self.lines[self.i]
            rest = line[col:]
            self._refuse(rest, self.i, col)
            found = self._key(rest)
            if found is None:
                if rest.startswith("- ") or rest == "-":
                    return m
                raise YamlError("expected `key: value` at this indentation", self.i + 1, col + 1)
            key, after = found
            key.line, key.column = self.i + 1, col + 1
            if key.value in m.keys():
                raise YamlError(f"the key `{key.value}` is given twice", self.i + 1, col + 1)
            m.items.append((key, self.value(col, col + after)))

    def value(self, col: int, at: int):
        """The value after a key or a sequence's dash: on the same line from `at`, or the block below."""
        line = self.lines[self.i]
        j = at
        while j < len(line) and line[j] in " \t":
            j += 1
        if j >= len(line) or _comment_at(line, j):
            self.i += 1
            self._skip()
            if self.i >= len(self.lines):
                return None
            ind = self._indent(self.i)
            nxt = self.lines[self.i][ind:]
            if ind > col or (ind == col and (nxt.startswith("- ") or nxt == "-")):
                return self.node(ind, col)
            return None
        return self.scalar_at(self.i, j, col)

    def sequence(self, col: int) -> Sequence:
        s = Sequence(self.i + 1, col + 1)
        while True:
            self._skip()
            if self.i >= len(self.lines) or self._indent(self.i) != col or self._marker():
                return s
            line = self.lines[self.i]
            if not (line[col:] == "-" or line[col:col + 2] in ("- ", "-\t")):
                return s
            j = col + 1
            while j < len(line) and line[j] in " \t":
                j += 1
            if j >= len(line) or _comment_at(line, j):
                s.items.append(self.value(col, j))
                continue
            rest = line[j:]
            self._refuse(rest, self.i, j)
            if rest == "-" or rest.startswith("- ") or self._key(rest) is not None:
                # a compact node: the item continues at the column of its first character
                self.lines[self.i] = " " * j + rest
                s.items.append(self.node(j, col))
            else:
                s.items.append(self.scalar_at(self.i, j, col))

    # -- scalars --------------------------------------------------------------------------------------------------

    def scalar_at(self, k: int, j: int, parent: int):
        line = self.lines[k]
        rest = line[j:]
        self._refuse(rest, k, j)
        c = rest[0]
        if c in "|>":
            return self.block_scalar(k, j, parent)
        if c in "[{":
            return self.flow(k, j)
        if c in "\"'":
            return self.quoted(k, j)
        if c in "@`" or c == "%":
            raise YamlError(f"a plain scalar cannot start with `{c}`: quote it", k + 1, j + 1)
        text = _strip_comment(rest)
        parts = [text]
        self.i = k + 1
        while self.i < len(self.lines):
            nl = self.lines[self.i]
            if not nl.strip():
                blank = self.i
                while blank < len(self.lines) and not self.lines[blank].strip():
                    blank += 1
                if blank < len(self.lines) and self._indent(blank) > parent and not self.lines[blank].strip().startswith("#"):
                    parts.append("\n" * (blank - self.i))
                    self.i = blank
                    continue
                break
            if self._indent(self.i) <= parent or nl.strip().startswith("#"):
                break
            if self._key(nl.strip()) is not None and self._indent(self.i) <= j:
                break
            parts.append(_strip_comment(nl.strip()))
            self.i += 1
        value = ""
        for p in parts:
            if p.startswith("\n"):
                value += p[1:] if len(p) > 1 else "\n"
                value = value.rstrip(" ")
            else:
                value = (value + " " + p) if value and not value.endswith("\n") else value + p
        return Scalar(value, k + 1, j + 1, "plain")

    def quoted(self, k: int, j: int) -> Scalar:
        text, starts = self._joined(k, j)
        end = _quote_end(text, 0)
        if end is None:
            raise YamlError("a quoted scalar is not closed", k + 1, j + 1)
        value = _unquote(text[:end], k + 1, j + 1)
        line_end, col = starts(end)
        after = self.lines[line_end][col:].strip()
        if after and not after.startswith("#"):
            raise YamlError("text after a quoted scalar", line_end + 1, col + 1)
        self.i = line_end + 1
        return Scalar(value, k + 1, j + 2, "double" if text[0] == '"' else "single")

    def _joined(self, k: int, j: int):
        """The text from line k, column j, to the end, lines joined by `\\n`, and a function from an offset in it to
        (line, column)."""
        pieces = [self.lines[k][j:]] + self.lines[k + 1:]
        text = "\n".join(pieces)
        offsets = []
        pos = 0
        for n, p in enumerate(pieces):
            offsets.append(pos)
            pos += len(p) + 1

        def starts(off: int):
            n = max(i for i, o in enumerate(offsets) if o <= off)
            return k + n, (j if n == 0 else 0) + off - offsets[n]
        return text, starts

    def block_scalar(self, k: int, j: int, parent: int) -> Scalar:
        head = _strip_comment(self.lines[k][j:])
        m = re.fullmatch(r"([|>])([+-]?)([1-9]?)([+-]?)", head)
        if not m or (m.group(2) and m.group(4)):
            raise YamlError(f"`{head}` is not a block scalar's header", k + 1, j + 1)
        style, chomp, width = m.group(1), m.group(2) or m.group(4), m.group(3)
        self.i = k + 1
        body: List[str] = []
        indent = parent + int(width) if width else None
        first = None
        while self.i < len(self.lines):
            nl = self.lines[self.i]
            if not nl.strip():
                body.append("")
                self.i += 1
                continue
            ind = len(nl) - len(nl.lstrip(" "))
            if indent is None:
                if ind <= parent:
                    break
                indent = ind
            if ind < indent:
                break
            if first is None:
                first = (self.i + 1, indent + 1)
            body.append(nl[indent:])
            self.i += 1
        content = list(body)
        trailing = 0
        while content and content[-1] == "":
            content.pop()
            trailing += 1
        if style == "|":
            text = "\n".join(content)
        else:
            text = ""
            prev_more = False
            for n, ln in enumerate(content):
                more = ln.startswith(" ") or ln.startswith("\t")
                if n == 0:
                    text = ln
                elif ln == "":
                    text += "\n"
                elif text.endswith("\n") or more or prev_more:
                    text += ("" if text.endswith("\n") else "\n") + ln
                else:
                    text += " " + ln
                prev_more = more
        if content:
            if chomp == "-":
                pass
            elif chomp == "+":
                text += "\n" * (trailing + 1)
            else:
                text += "\n"
        line, column = first if first else (k + 1, j + 1)
        return Scalar(text, line, column, "literal" if style == "|" else "folded")

    def flow(self, k: int, j: int):
        text, starts = self._joined(k, j)
        p = _Flow(text, starts)
        node = p.node()
        end_line, end_col = starts(p.i)
        after = self.lines[end_line][end_col:].strip()
        if after and not after.startswith("#"):
            raise YamlError("text after a flow collection", end_line + 1, end_col + 1)
        self.i = end_line + 1
        return node


def _quote_end(text: str, i: int) -> Optional[int]:
    """The offset just past the quoted scalar that starts at text[i]."""
    q = text[i]
    j = i + 1
    while j < len(text):
        c = text[j]
        if q == '"' and c == "\\":
            j += 2
            continue
        if c == q:
            if q == "'" and text[j + 1:j + 2] == "'":
                j += 2
                continue
            return j + 1
        j += 1
    return None


def _fold(lines: List[str]) -> str:
    """A quoted scalar's lines folded: a line break between two lines is a space, and each blank line a line feed."""
    out, blank = lines[0].rstrip(" \t"), 0
    for n, ln in enumerate(lines[1:], 1):
        last = n == len(lines) - 1
        s = ln.lstrip(" \t") if last else ln.strip(" \t")
        if not s and not last:
            blank += 1
            continue
        out += ("\n" * blank if blank else " ") + s
        blank = 0
    return out


def _unquote(text: str, line: int, column: int) -> str:
    q, body = text[0], text[1:-1]
    if "\n" in body:
        body = _fold(body.split("\n"))
    if q == "'":
        return body.replace("''", "'")
    out, j = [], 0
    while j < len(body):
        c = body[j]
        if c != "\\":
            out.append(c)
            j += 1
            continue
        e = body[j + 1:j + 2]
        if e in ESCAPES:
            out.append(ESCAPES[e])
            j += 2
        elif e in ("x", "u", "U"):
            n = {"x": 2, "u": 4, "U": 8}[e]
            digits = body[j + 2:j + 2 + n]
            if not re.fullmatch(r"[0-9A-Fa-f]{%d}" % n, digits):
                raise YamlError(f"`\\{e}{digits}` is not an escape", line, column)
            out.append(chr(int(digits, 16)))
            j += 2 + n
        elif e == "\n":
            j += 2
            while j < len(body) and body[j] in " \t":
                j += 1
        else:
            raise YamlError(f"`\\{e}` is not an escape", line, column)
    return "".join(out)


class _Flow:
    def __init__(self, text: str, starts):
        self.text, self.starts, self.i = text, starts, 0

    def err(self, message: str):
        line, col = self.starts(min(self.i, len(self.text) - 1))
        return YamlError(message, line + 1, col + 1)

    def ws(self) -> None:
        while self.i < len(self.text):
            c = self.text[self.i]
            if c in " \t\n":
                self.i += 1
            elif c == "#" and (self.i == 0 or self.text[self.i - 1] in " \t\n"):
                while self.i < len(self.text) and self.text[self.i] != "\n":
                    self.i += 1
            else:
                return

    def node(self):
        self.ws()
        if self.i >= len(self.text):
            raise self.err("a flow collection is not closed")
        c = self.text[self.i]
        line, col = self.starts(self.i)
        if c == "[":
            s = Sequence(line + 1, col + 1)
            self.i += 1
            while True:
                self.ws()
                if self.text[self.i:self.i + 1] == "]":
                    self.i += 1
                    return s
                s.items.append(self.node())
                self.ws()
                c = self.text[self.i:self.i + 1]
                if c == ",":
                    self.i += 1
                elif c != "]":
                    raise self.err("expected `,` or `]` in a flow sequence")
        if c == "{":
            m = Mapping(line + 1, col + 1)
            self.i += 1
            while True:
                self.ws()
                if self.text[self.i:self.i + 1] == "}":
                    self.i += 1
                    return m
                key = self.node()
                if not isinstance(key, Scalar):
                    raise self.err("a flow mapping's key is a scalar")
                self.ws()
                if self.text[self.i:self.i + 1] == ":":
                    self.i += 1
                    self.ws()
                    value = None if self.text[self.i:self.i + 1] in (",", "}") else self.node()
                else:
                    value = None
                if key.value in m.keys():
                    raise self.err(f"the key `{key.value}` is given twice")
                m.items.append((key, value))
                self.ws()
                c = self.text[self.i:self.i + 1]
                if c == ",":
                    self.i += 1
                elif c != "}":
                    raise self.err("expected `,` or `}` in a flow mapping")
        if c in "&*!":
            raise self.err({"&": "an anchor", "*": "an alias", "!": "a tag"}[c] + ": this reader does not follow them")
        if c in "\"'":
            end = _quote_end(self.text, self.i)
            if end is None:
                raise self.err("a quoted scalar is not closed")
            value = _unquote(self.text[self.i:end], line + 1, col + 1)
            self.i = end
            return Scalar(value, line + 1, col + 2, "double" if c == '"' else "single")
        start = self.i
        while self.i < len(self.text):
            c = self.text[self.i]
            if c in ",[]{}" or (c == ":" and self.text[self.i + 1:self.i + 2] in (" ", "\t", "\n", ",", "]", "}", "")):
                break
            if c == "#" and self.text[self.i - 1] in " \t\n":
                break
            self.i += 1
        value = " ".join(self.text[start:self.i].split())
        if not value:
            raise self.err("an empty value in a flow collection")
        return Scalar(value, line + 1, col + 1, "plain")


def read(text: str):
    """The document's root node (Mapping, Sequence or Scalar), or None for an empty one."""
    return Reader(text).document()
