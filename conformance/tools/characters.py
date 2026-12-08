"""The one table of what a line, a blank and a character are, for every file the toolchain reads (X-1298, for
review): the manifest (`project.yaml`, project.py) and lockfile (`fortis.lock`, package_lock.py) readers, and the
source lexer's messages (lexer.py, run.py). fortis-syntax's `characters` module is the same table for the production
toolchain, and the shared case table tests/cases/syntax/characters.json holds both to it.

- **A line** ends at a line feed, or at a carriage return directly before one; the text after a final line end is no
  line. Any other carriage return is a character of its line, and a refused one.
- **A blank** is what trimming removes around a key or a value: the Unicode `White_Space` characters LR 6 lists that
  are not refused below (tab, space, U+00A0, U+1680, U+2000 to U+200A, U+202F, U+205F and U+3000).
- **A refused character** is a control character (C0, DEL or C1) other than tab, or a line or paragraph separator
  (U+2028, U+2029), which some readers take as a line end. A manifest or a lockfile that holds one is refused, with a
  record at its line.
- **A character is rendered one way** in a message: `\\n`, `\\t`, `\\r`, `\\0`, `\\\\` and `\\'` for those six;
  `\\u{HEX}` (lower-case hexadecimal, as a failure's text writes a control character, X-1228) for a control character,
  a blank other than the space, a line or paragraph separator, and an invisible character: every character of Unicode's
  general category Cf (format) and every `Default_Ignorable_Code_Point` (`INVISIBLE`; X-1309, for review); itself
  otherwise. A message never holds a character that breaks its line, drives a terminal or cannot be seen. A message
  that quotes a manifest's or a lockfile's value passes through `visible`, which writes those characters so and leaves
  every other one as it is."""
from typing import List, Optional, Tuple

BLANKS = "\t   " + "".join(chr(c) for c in range(0x2000, 0x200B)) + "  　"
# The invisible characters, as inclusive ranges: Unicode's general category Cf (format) and its
# Default_Ignorable_Code_Point property, the same in Unicode 15 and 16 (D-2035). fortis-syntax's `INVISIBLE` is this list.
INVISIBLE = [(0xAD, 0xAD), (0x34F, 0x34F), (0x600, 0x605), (0x61C, 0x61C), (0x6DD, 0x6DD), (0x70F, 0x70F),
             (0x890, 0x891), (0x8E2, 0x8E2), (0x115F, 0x1160), (0x17B4, 0x17B5), (0x180B, 0x180F), (0x200B, 0x200F),
             (0x202A, 0x202E), (0x2060, 0x206F), (0x3164, 0x3164), (0xFE00, 0xFE0F), (0xFEFF, 0xFEFF), (0xFFA0, 0xFFA0),
             (0xFFF0, 0xFFFB), (0x110BD, 0x110BD), (0x110CD, 0x110CD), (0x13430, 0x1343F), (0x1BCA0, 0x1BCA3),
             (0x1D173, 0x1D17A), (0xE0000, 0xE0FFF)]
NAMED = {"\n": "\\n", "\t": "\\t", "\r": "\\r", "\0": "\\0", "\\": "\\\\", "'": "\\'"}


def lines(text: str) -> List[str]:
    """The lines of a text: split at each line feed, a carriage return directly before it removed; the empty text after
    a final line feed is no line."""
    pieces = text.split("\n")
    out = [p[:-1] if p.endswith("\r") else p for p in pieces[:-1]]
    if pieces[-1]:
        out.append(pieces[-1])          # the last piece had no line feed after it: a carriage return is a character of it
    return out


def blank(c: str) -> bool:
    return c in BLANKS


def trim(s: str) -> str:
    return s.strip(BLANKS)


def trim_start(s: str) -> str:
    return s.lstrip(BLANKS)


def control(c: str) -> bool:
    """C0, DEL or C1 (U+0000 to U+001F, U+007F to U+009F)."""
    return ord(c) <= 0x1F or 0x7F <= ord(c) <= 0x9F


def refused(c: str) -> bool:
    """A control character other than tab, or a line or paragraph separator."""
    return (control(c) and c != "\t") or c in "\u2028\u2029"


def first_refused(text: str) -> Optional[Tuple[int, int, str]]:
    """The first refused character of a text, as (line, column, the character), both from 1, the column in
    characters."""
    for i, line in enumerate(lines(text), 1):
        for j, c in enumerate(line, 1):
            if refused(c):
                return i, j, c
    return None


def refused_message(column: int, c: str) -> str:
    """The message a reader gives for a refused character: `control character '\\u{1f}' at column 11`."""
    what = "control character" if control(c) else "line separator"
    return f"{what} {quote(c)} at column {column}"


def not_utf8(prefix: str) -> str:
    """The text of a file that is not UTF-8, as every reader words it: the place of its first byte that is not, after
    `prefix`, the text before that byte (`not UTF-8 at line 2, column 12`)."""
    return f"not UTF-8 at line {prefix.count(chr(10)) + 1}, column {len(prefix.rsplit(chr(10), 1)[-1]) + 1}"


def decode(raw: bytes) -> str:
    """Bytes as text, or ValueError with the one wording of where they are not UTF-8 (`not_utf8`)."""
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ValueError(not_utf8(raw[:error.start].decode("utf-8"))) from None


def invisible(c: str) -> bool:
    """A format character (general category Cf) or a default-ignorable code point: one no reader can see."""
    return any(lo <= ord(c) <= hi for lo, hi in INVISIBLE)


def _escaped(c: str) -> bool:
    return control(c) or (blank(c) and c != " ") or c in "\u2028\u2029" or invisible(c)


def render(c: str) -> str:
    """One character as a message writes it."""
    if c in NAMED:
        return NAMED[c]
    return f"\\u{{{ord(c):x}}}" if _escaped(c) else c


def quote(s: str) -> str:
    """A text as a message quotes it: between single quotes, each character rendered."""
    return "'" + "".join(render(c) for c in s) + "'"


def visible(s: str) -> str:
    """A message's text with each character `render` escapes written so, every other character as it is: what a
    manifest's or a lockfile's refusal quotes from the file can neither break the record's line nor hide (D-2035)."""
    return "".join(render(c) if _escaped(c) else c for c in s)
