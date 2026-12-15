"""Fortis lexer for the G0 conformance tooling.

Implements Language Reference 3.1-3.7 and the lexer notes at the end of fortis.ebnf. It is
context-free: identifier category by first character, keywords always keyword tokens (the
grammar admits them as names in member position through `memberName`), literals, the
refinement delimiters as distinct tokens, newline termination with trailing and leading
continuation tokens, body versus expression braces, and raw template regions opened by the
lexical shape `view [Name [(...)]] {` at the start of a statement.
"""
from __future__ import annotations

import re
import bisect
import characters
from dataclasses import dataclass, field
from typing import List, Optional, Tuple

KEYWORDS = set("""
func fn let mut const type alias class trivial enum error interface mixin implement implements
with derive requires forbids excludes contract aspect needs before after on metadata lifetime from
where export import as
pure noalloc async try recovers editable owned dynamic linear trusted once
copy move
if else while for in loop break continue return fail give recover match when otherwise is or catch
discard defer await scope
true false null present success failure self Self
capture record report observation required version encoding
test cases property forall fuzz bench expect
application context model component view explore
inject provide action resource embed
""".split())
# `state` is not reserved (X-890): the `application` head's key and its `run(state:)` argument are ordinary names.
# Nor are the head prefixes `server`, `client` and `hybrid` (X-893): the grammar reads them by position, before a head word.

# Trailing tokens that continue the line (LR 3.2). The refinement delimiters are not among them.
TRAILING_CONTINUATION = {
    ",", "(", "[", "=", "=>", "+", "-", "*", "/", "%", "<<", ">>", "&", "|", "^", "&&", "||",
    "??", "==", "!=", "<", "<=", ">", ">=", "..", "..<", ".",
}
# Leading tokens that continue the previous line (LR 3.2).
LEADING_CONTINUATION = {".", "or", "catch", "??", "else", ")", "]", "with", "where", "implements", "derive", "from"}

# A "{" directly after one of these tokens opens an expression brace (LR 3.2, closed list).
EXPRESSION_BRACE_AFTER = {
    "=", "(", ",", ":", "[", "??", "return", "give", "fail", "recover",
    "+=", "-=", "*=", "/=", "%=", "==", "!=",
}

PUNCT = [
    "...", "..<", "..", "?.", "??", "=>", "==", "!=", "<=", ">=", "<<", ">>", "&&", "||",
    "+=", "-=", "*=", "/=", "%=",
    "(", ")", "[", "]", "{", "}", ",", ".", ":", "=", "+", "-", "*", "/", "%", "<", ">", "!",
    "&", "|", "^", "?", "@",
]

_IDENT = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# PUNCT as one alternation, tried in the list's order: a match is the first entry that starts at the position, as the
# entries were once tried one by one with str.startswith
_PUNCT = re.compile("|".join(re.escape(p) for p in PUNCT))
_DIGITS = r"[0-9](?:_?[0-9])*"
# Literal categories, LR 3.5 and the EBNF terminals; tried in this order.
_NUMBERS: List[Tuple[str, re.Pattern]] = [
    ("INT", re.compile(r"0[xX][0-9A-Fa-f](?:_?[0-9A-Fa-f])*|0[bB][01](?:_?[01])*|0[oO][0-7](?:_?[0-7])*")),
    ("DUR", re.compile(_DIGITS + r"(?:ns|us|ms|s|min|h)")),
    ("DEC", re.compile(_DIGITS + r"(?:\." + _DIGITS + r")?d")),
    ("FLOAT", re.compile(_DIGITS + r"(?:\." + _DIGITS + r")?[eE][+-]?" + _DIGITS + r"(?:f32)?|" + _DIGITS + r"\." + _DIGITS + r"(?:f32)?")),
    ("INT", re.compile(_DIGITS)),
]


class LexError(Exception):
    def __init__(self, message: str, line: int, col: int, code: str = "E-SYN-000", found: str = ""):
        super().__init__(f"{code}: {message} at {line}:{col}")
        self.line, self.col, self.code = line, col, code
        # the source text the record's `found_token` names, rendered as its message quotes it (characters.render;
        # X-1298): the character no token starts with, the `;`, or nothing
        self.message, self.found = message, found


class LimitError(LexError):
    """A source past a quota (PROG-SEC-01; E-LIM-002): what is too large, and the budget it exceeds, in the words of
    fortis-syntax's `limits`."""

    def __init__(self, operation: str, budget: str, line: int, col: int):
        super().__init__(f"{operation} exceeds the budget of {budget}", line, col, "E-LIM-002")
        self.operation, self.budget = operation, budget


@dataclass
class Token:
    kind: str   # NL LOWER UPPER KW INT FLOAT DEC DUR STR RAW BYTES TEMPLATE PUNCT REF_OPEN REF_CLOSE EOF
    text: str
    line: int
    col: int
    interps: List[Tuple[str, int, int]] = field(default_factory=list)   # STR: each ${...} source and position
    closes_type_args: bool = False
    # what a lower-case name names, which the interpreter's linker notes on a token of its own tree: no field, so a token is
    # compared, kept and read back (parser.py's cache) by its text and place alone
    key = None
    # on the `match` that the parse layer reads an `if let` or a `while let` as (parser.py `if_let_tokens`; LR 5.2, 5.3,
    # X-1414), the form written: "if let" or "while let"; on a map literal's key written as a name (parser.py
    # `list_literal_tokens`; X-1415), "map key"; None on every other token. No field: the reading's own token carries it,
    # and the parse cache's key holds it (parser.py `_token_text`)
    rewritten = None

    def __repr__(self):
        return f"{self.kind}({self.text!r})@{self.line}:{self.col}"


@dataclass
class Block:
    """A fenced token's decoded text. Positions index Unicode scalars in text, including holes."""
    tag: str
    text: str
    segments: List[str]
    holes: List[Tuple[str, int, int]]
    positions: List[Tuple[int, int]]
    end: int
    margin: str
    multiline: bool


def _scan_block_hole(src, at, pos):
    def error(code, message, offset):
        raise LexError(message, *pos(offset), code)
    j, depth = at, 1
    while j < len(src):
        if src[j] == '\n' or src.startswith('\r\n', j):
            error('E-SYN-013', 'a block hole must stay on one line', j)
        if src.startswith('```', j):
            error('E-SYN-013', 'a block hole cannot contain a fence', j)
        if src.startswith('//', j):
            error('E-SYN-013', 'a block hole cannot contain a comment', j)
        if src[j] == '"' or src.startswith('b"', j):
            begin = j
            try:
                if src.startswith('"""', j):
                    end = src.find('"""', j+3)
                    if end < 0:
                        error('E-SYN-013', 'unclosed raw string in a block hole', j)
                    j = end+3
                elif src.startswith('b"', j):
                    j = _scan_string(src,j+1,*pos(j+1),None)
                else:
                    j = _scan_string(src,j,*pos(j),[])
            except LexError as exc:
                if exc.code == "E-LIM-002":
                    raise
                # A forbidden fence or line end remains the precise cause even inside a string.
                for offset in range(begin,len(src)):
                    if src[offset] == '\n' or src.startswith('\r\n',offset) or src.startswith('```',offset):
                        error('E-SYN-013','a block hole cannot contain a line end or fence',offset)
                error('E-SYN-013', 'unclosed string in a block hole', begin)
            for offset in range(begin,j):
                if src[offset] == '\n' or src.startswith('\r\n',offset) or src.startswith('```',offset):
                    error('E-SYN-013','a block hole cannot contain a line end or fence',offset)
            continue
        if src[j] == '{':
            depth += 1
        elif src[j] == '}':
            depth -= 1
            if depth == 0:
                if not src[at:j].strip():
                    error('E-SYN-013', 'a block hole needs an expression', at)
                return j + 1
        j += 1
    error('E-SYN-013', 'unclosed block hole', at)


def scan_region_holes(text: str, line: int, col: int):
    """Scan holes only after the raw region's every-brace extent has been fixed (SP-23 2.6)."""
    newlines = [i for i, char in enumerate(text) if char == "\n"]
    def pos(at):
        count = bisect.bisect_left(newlines, at)
        return line + count, at - newlines[count-1] if count else col + at
    holes, i = [], 0
    while (opener := text.find("${", i)) >= 0:
        at = opener + 2
        stop = _scan_block_hole(text, at, pos)
        holes.append((text[at:stop-1], *pos(at)))
        i = stop
    return holes


def scan_block(src: str, i: int = 0, line: int = 1, col: int = 1) -> Block:
    """Read one block; end is the source scalar index after its closing fence (SP-23 2)."""
    start = i
    newlines, position_scan = [], start
    def pos(at):
        nonlocal position_scan
        while position_scan < at:
            found = src.find("\n", position_scan, at)
            if found < 0:
                position_scan = at
                break
            newlines.append(found)
            position_scan = found + 1
        count = bisect.bisect_left(newlines, at)
        return (line + count, at - newlines[count-1] if count else col + at - start)
    def error(code, message, at):
        raise LexError(message, *pos(at), code)
    fence = 0
    while i < len(src) and src[i] == '`':
        fence += 1
        i += 1
    tag_at = i
    match = re.compile(r'[a-z_][A-Za-z0-9_]*').match(src, i)
    if not match:
        error('E-SYN-010' if i == len(src) or src[i] in ' \t\r\n`' else 'E-SYN-012', 'expected a block tag', start if i == len(src) or src[i] in ' \t\r\n`' else i)
    tag = match.group()
    if tag in KEYWORDS:
        error('E-SYN-012', 'a keyword cannot name a block binding', tag_at)
    i += len(tag)
    mark_at = i
    while i < len(src) and src[i] == '$':
        i += 1
    mark = i - mark_at
    if mark == 1:
        error('E-SYN-012', 'a hole mark needs at least two dollar signs', mark_at)
    mark = max(1, mark)
    line_end = i
    while line_end < len(src) and src[line_end] in ' \t':
        line_end += 1
    multiline = line_end == len(src) or src[line_end] == '\n' or src.startswith('\r\n', line_end)
    if multiline:
        if line_end == len(src):
            error('E-SYN-010', 'unclosed block', start)
        body = i = line_end + (2 if src[line_end] == '\r' else 1)
    else:
        if i >= len(src) or src[i] != ' ':
            error('E-SYN-012', 'an inline block needs a space after its tag', i)
        body = i = i + 1
    raw_holes = []
    margin = ''
    while i < len(src):
        if multiline and (i == body or src[i-1] == '\n'):
            j = i
            while j < len(src) and src[j] in ' \t':
                j += 1
            k = j
            while k < len(src) and src[k] == '`':
                k += 1
            if k-j == fence:
                margin, close, end = src[i:j], i, k
                break
        if not multiline and src[i] in '\r\n' and (src[i] == '\n' or src.startswith('\r\n', i)):
            error('E-SYN-010', 'inline block is not closed on its line', start)
        if src[i] == '$':
            j = i
            while j < len(src) and src[j] == '$':
                j += 1
            if j-i >= mark and j < len(src) and src[j] == '{':
                stop = _scan_block_hole(src, j+1, pos)
                raw_holes.append((j-mark, j+1, stop))
                i = stop
                continue
            i = j
            continue
        if src[i] == '`':
            j = i
            while j < len(src) and src[j] == '`':
                j += 1
            if not multiline and j-i == fence:
                close, end = i, j
                break
            i = j
            continue
        i += 1
    else:
        error('E-SYN-010', 'unclosed block', start)
    chars, positions, offsets = [], [], []
    if multiline:
        stop = close
        if stop > body and src[stop-1] == '\n':
            stop -= 1
            if stop > body and src[stop-1] == '\r':
                stop -= 1
        j = body
        while j < stop:
            k = src.find('\n', j, stop)
            k = stop if k < 0 else k
            content_end = k-1 if k > j and src[k-1] == '\r' and k < stop else k
            content = src[j:content_end]
            if content.startswith(margin):
                begin = j + len(margin)
            elif not content.strip(' \t'):
                begin = content_end
            else:
                error('E-SYN-011', 'text does not start with the closing fence margin', j)
            for at in range(begin, content_end):
                chars.append(src[at]); positions.append(pos(at)); offsets.append(at)
            if k < stop:
                chars.append('\n'); positions.append(pos(k)); offsets.append(k)
            j = k + 1
    else:
        for at in range(body, close):
            chars.append(src[at]); positions.append(pos(at)); offsets.append(at)
    text = ''.join(chars)
    segments, holes, last = [], [], 0
    by_offset = {offset: index for index, offset in enumerate(offsets)}
    for opener, at, stop in raw_holes:
        lo, hi = by_offset[opener], by_offset[stop-1] + 1
        segments.append(text[last:lo])
        holes.append((src[at:stop-1], *pos(at)))
        last = hi
    segments.append(text[last:])
    positions.append(pos(offsets[-1] + 1 if offsets else body))
    return Block(tag, text, segments, holes, positions, end, margin, multiline)


def _scan_string(src: str, i: int, line: int, col: int, interps: Optional[list], _depth: int = 0) -> int:
    """Return the index just past a double-quoted string starting at src[i] == '"'. Handles
    escapes and ${ } interpolation (which may contain strings, raw strings and byte strings);
    records each interpolation's source in `interps` when given (None for byte strings)."""
    if _depth > 256:
        raise LimitError(f"string interpolation nested {_depth} deep", "nesting depth 256", line, col)
    j = i + 1
    while j < len(src):
        c = src[j]
        if c == "\\":
            if j + 1 < len(src) and src[j + 1] == "\n":
                raise LexError("newline inside string literal", line, col)
            j += 2
            continue
        if c == '"':
            return j + 1
        if c == "\n":
            raise LexError("newline inside string literal", line, col)
        if c == "$" and src.startswith("${", j) and interps is not None:
            depth = 1
            start = j + 2
            j += 2
            while j < len(src) and depth:
                c = src[j]
                if c == "{":
                    depth += 1
                    j += 1
                elif c == "}":
                    depth -= 1
                    j += 1
                elif c == "b" and src.startswith('b"', j) and not (j > 0 and (src[j - 1].isalnum() or src[j - 1] == "_")):
                    j = _scan_string(src, j + 1, line, col, None, _depth + 1)
                elif src.startswith('"""', j):
                    end = src.find('"""', j + 3)
                    if end < 0 or "\n" in src[j:end]:
                        raise LexError("unterminated raw string inside interpolation", line, col)
                    j = end + 3
                elif c == '"':
                    j = _scan_string(src, j, line, col, [], _depth + 1)
                elif src.startswith("//", j):
                    raise LexError("comment inside an interpolation", line, col)
                elif c == "\n":
                    raise LexError("newline inside interpolation", line, col)
                else:
                    j += 1
            if depth:
                raise LexError("unterminated interpolation", line, col)
            interps.append((src[start:j - 1], line, col + (start - i)))
            continue
        j += 1
    raise LexError("unterminated string literal", line, col)


def _is_member_of_type(sig: List[Token]) -> bool:
    """True when the last token is an UPPER name reached through "." from a complete type
    reference (`E.A`, `E[Int].A`, `Int<0..9>.Max`): a variant or associated member, which is a
    value, so a following "<" is a comparison (lexer note 2)."""
    if len(sig) >= 3 and sig[-2].kind == "PUNCT" and sig[-2].text == ".":
        before = sig[-3]
        return before.kind in ("UPPER", "REF_CLOSE") or (before.kind == "PUNCT" and before.text == "]" and before.closes_type_args)
    return False


def _opens_template(out: List[Token], stack: List[str]) -> bool:
    """LR 16: a "{" opens a raw template region when its statement so far is exactly
    `[export] [server|client|hybrid] view`, `… view Name` or `… view Name( ... )`, with that
    statement starting at a logical statement boundary (LR 3.2)."""
    k = len(out) - 1
    had_params = False
    if k >= 0 and out[k].kind == "PUNCT" and out[k].text == ")":
        depth = 0
        while k >= 0:
            t = out[k]
            if t.kind == "PUNCT" and t.text == ")":
                depth += 1
            elif t.kind == "PUNCT" and t.text == "(":
                depth -= 1
                if depth == 0:
                    k -= 1
                    break
            k -= 1
        else:
            return False
        had_params = True
    if k >= 0 and out[k].kind in ("UPPER", "LOWER"):
        k -= 1
    elif had_params:
        return False                      # parentheses only after a name
    if not (k >= 0 and out[k].kind == "KW" and out[k].text == "view"):
        return False
    k -= 1
    if k >= 0 and out[k].kind in ("KW", "LOWER") and out[k].text in ("server", "client", "hybrid"):
        k -= 1                            # at most one execution prefix
    if k >= 0 and out[k].kind == "KW" and out[k].text == "export":
        k -= 1                            # at most one export
    if k < 0:
        return True
    before = out[k]
    if before.kind == "PUNCT" and before.text == "{":
        return bool(stack) and stack[-1] == "body{"     # `{ statement }` on one line (LR 3.2)
    if before.kind != "NEWLINE":
        return False                      # after `}` or anything else a newline must separate items
    # the newline must end a statement: innermost delimiter is a body (or none) and the previous
    # significant token does not continue the line
    if stack and stack[-1] != "body{":
        return False
    j = k - 1
    while j >= 0 and out[j].kind == "NEWLINE":
        j -= 1
    return j < 0 or not (out[j].kind in ("PUNCT", "KW") and out[j].text in TRAILING_CONTINUATION)


def _raw_tokens(src: str) -> List[Token]:
    """Tokens with every physical newline as a NEWLINE token, before continuation handling."""
    if src.startswith("﻿"):
        raise LexError("byte-order mark", 1, 1)
    out: List[Token] = []
    sig: List[Token] = []          # significant (non-NEWLINE) tokens
    i, line, line_start = 0, 1, 0
    n = len(src)
    ref_depth = 0
    square_after_upper: List[bool] = []
    stack: List[str] = []          # open delimiters: "(" "[" "expr{" "body{" (for the template-region shape)

    def prev() -> Optional[Token]:
        return sig[-1] if sig else None

    def push(tok: Token):
        out.append(tok)
        sig.append(tok)

    while i < n:
        c = src[i]
        col = i - line_start + 1
        if c == "\n":
            out.append(Token("NEWLINE", "\n", line, col))
            i += 1
            line += 1
            line_start = i
            continue
        if c in " \t\r":
            i += 1
            continue
        if src.startswith("//", i):
            j = src.find("\n", i)
            i = n if j < 0 else j
            continue
        if c == ";":
            raise LexError("';' is not a token", line, col, "E-SYN-001", ";")
        if src.startswith("```", i):
            block = scan_block(src, i, line, col)
            text = src[i:block.end]
            push(Token("BLOCK", text, line, col, block.holes))
            line += text.count("\n")
            if "\n" in text:
                line_start = i + text.rfind("\n") + 1
            i = block.end
            continue
        if src.startswith('"""', i):
            j = src.find('"""', i + 3)
            if j < 0:
                raise LexError("unterminated raw string", line, col)
            text = src[i:j + 3]
            push(Token("RAW", text, line, col))
            line += text.count("\n")
            if "\n" in text:
                line_start = i + text.rfind("\n") + 1
            i = j + 3
            continue
        if c == '"':
            interps: list = []
            j = _scan_string(src, i, line, col, interps)
            push(Token("STR", src[i:j], line, col, interps))
            i = j
            continue
        if c == "b" and i + 1 < n and src[i + 1] == '"':
            j = _scan_string(src, i + 1, line, col, None)
            text = src[i:j]
            if not text.isascii():
                raise LexError("non-ASCII character in byte string", line, col)
            push(Token("BYTES", text, line, col))
            i = j
            continue
        m = _IDENT.match(src, i)
        if m:
            text = m.group(0)
            kind = "KW" if text in KEYWORDS else ("UPPER" if text[0].isupper() else "LOWER")
            push(Token(kind, text, line, col))
            i = m.end()
            continue
        if c.isdigit():
            for kind, pattern in _NUMBERS:
                m = pattern.match(src, i)
                if m and not (m.end() < n and (src[m.end()].isalnum() or src[m.end()] == "_")):
                    push(Token(kind, m.group(0), line, col))
                    i = m.end()
                    break
            else:
                raise LexError("malformed numeric literal", line, col)
            continue
        if c == "{" and _opens_template(out, stack):
            depth, j = 1, i + 1
            while j < n and depth:
                if src[j] == "{":
                    depth += 1
                elif src[j] == "}":
                    depth -= 1
                j += 1
            if depth:
                raise LexError("unterminated view body", line, col)
            push(Token("PUNCT", "{", line, col))
            text = src[i + 1:j - 1]
            push(Token("TEMPLATE", text, line, col + 1, scan_region_holes(text, line, col + 1)))
            # the "}" below closes it; nothing is pushed on the delimiter stack for a raw region
            line += text.count("\n")
            if "\n" in text:
                line_start = i + 1 + text.rfind("\n") + 1
            push(Token("PUNCT", "}", line, j - line_start))
            i = j
            continue
        pm = _PUNCT.match(src, i)          # the first of PUNCT that starts here (D-2234)
        if pm is None:
            # the character rendered one way, in the message and as the record's found token (X-1298)
            found = characters.render(c)
            raise LexError(f"unexpected character '{found}'", line, col, "E-SYN-000", found)
        p_text = pm.group(0)
        kind = "PUNCT"
        p = prev()
        if p_text == "<" and p is not None and (
            (p.kind == "UPPER" and not _is_member_of_type(sig))
            or (p.text == "]" and p.kind == "PUNCT" and p.closes_type_args)
        ):
            kind = "REF_OPEN"
            ref_depth += 1
        elif p_text == ">" and ref_depth > 0:
            kind = "REF_CLOSE"
            ref_depth -= 1
        elif p_text == ">=" and ref_depth > 0:
            push(Token("REF_CLOSE", ">", line, col))
            ref_depth -= 1
            push(Token("PUNCT", "=", line, col + 1))
            i += 2
            continue
        elif p_text == ">>" and ref_depth > 0:
            # a refinement closes before the shift operator can form: Int<0..Int<1..2>>
            push(Token("REF_CLOSE", ">", line, col))
            ref_depth -= 1
            i += 1
            continue
        tok = Token(kind, p_text, line, col)
        if p_text == "[":
            square_after_upper.append(p is not None and p.kind == "UPPER")
        elif p_text == "]":
            tok.closes_type_args = square_after_upper.pop() if square_after_upper else False
        if p_text in ("(", "["):
            stack.append(p_text)
        elif p_text == "{":
            is_expr = p is not None and p.kind in ("PUNCT", "KW") and p.text in EXPRESSION_BRACE_AFTER
            stack.append("expr{" if is_expr else "body{")
        elif p_text in (")", "]", "}") and stack:
            stack.pop()
        push(tok)
        i += len(p_text)
    out.append(Token("NEWLINE", "\n", line, i - line_start + 1))
    return out


def limits(toks):
    """The token and nesting quotas, after lexing and before parsing, which recurses on nesting (PROG-SEC-01; fortis-syntax's
    `limits::tokens`). Block holes share the surrounding budgets, before any hole is parsed."""
    total = 0
    def group(tokens, base):
        nonlocal total
        total += len(tokens)
        if total > 2_000_000:
            raise LimitError(f"a source file of {total} tokens", "2000000 tokens per source file", 1, 1)
        depth, run, prev = base, 0, None
        for token in tokens:
            if token.kind == "PUNCT":
                if token.text in ("(", "[", "{"):
                    depth += 1
                elif token.text in (")", "]", "}"):
                    depth = max(0, depth - 1)
            prefix = token.text in ("!", "-", "~") and (prev is None or prev.kind == "PUNCT" and prev.text not in (")", "]", "}"))
            run = run + 1 if prefix else 0
            if depth > 256 or run + base > 256:
                what = "a run of prefix operators" if run + base > 256 else "nesting"
                raise LimitError(f"{what} {max(depth, run + base)} deep", "nesting depth 256", token.line, token.col)
            if token.kind in ("BLOCK", "TEMPLATE") or base > 0 and token.kind == "STR":
                for source, line, col in token.interps:
                    try:
                        inner = lex(source)
                    except LexError:
                        continue  # the syntax judgement reports the malformed expression
                    for t in inner:
                        t.line += line - 1
                        t.col += col - 1
                    group(inner, depth + 1)
            prev = token
    group(toks, 0)


def lex(src: str) -> List[Token]:
    """Tokens with NL emitted only where a newline ends a statement (LR 3.2)."""
    raw = _raw_tokens(src)
    out: List[Token] = []
    stack: List[str] = []    # open delimiters: "(" "[" "expr{" "body{"
    k = 0
    while k < len(raw):
        t = raw[k]
        if t.kind == "NEWLINE":
            j = k + 1
            while j < len(raw) and raw[j].kind == "NEWLINE":
                j += 1
            nxt = raw[j] if j < len(raw) else None
            prv = out[-1] if out else None
            suppressed = False
            if stack and stack[-1] in ("(", "[", "expr{"):
                suppressed = True
            elif prv is not None and prv.kind in ("PUNCT", "KW") and prv.text in TRAILING_CONTINUATION:
                suppressed = True
            elif nxt is not None and nxt.kind in ("PUNCT", "KW") and nxt.text in LEADING_CONTINUATION:
                suppressed = True
            if not suppressed and prv is not None and prv.kind != "NL":
                out.append(Token("NL", "\n", t.line, t.col))
            k = j
            continue
        if t.kind == "PUNCT":
            if t.text in ("(", "["):
                stack.append(t.text)
            elif t.text == "{":
                prv = out[-1] if out else None
                is_expr = prv is not None and prv.kind in ("PUNCT", "KW") and prv.text in EXPRESSION_BRACE_AFTER
                stack.append("expr{" if is_expr else "body{")
            elif t.text in (")", "]", "}"):
                if stack:
                    stack.pop()
        out.append(t)
        k += 1
    if out and out[-1].kind != "NL":
        out.append(Token("NL", "\n", raw[-1].line, raw[-1].col))
    out.append(Token("EOF", "", raw[-1].line, raw[-1].col))
    if any(t.kind in ("BLOCK", "TEMPLATE") for t in out):
        limits(out)
    return out


if __name__ == "__main__":
    import sys
    for tok in lex(open(sys.argv[1], encoding="utf-8").read()):
        print(tok)
