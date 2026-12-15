"""The `regex` binding's engine (Language Reference 16.2; X-145, X-1405): a parser, a checker and a Pike VM.

One engine per toolchain language. This is the Python one, which the interpreter runs and the Python checker parses
with; `compiler/crates/fortis-runtime/src/regex.rs` is its Rust twin, which the VM, native code and the Rust checker
use. `tests/cases/regex/patterns.json` and `matches.json` hold both to the same answers, and
`conformance/tools/regex_oracle.py` holds this one to Python's `re` on the dialect they share.

A pattern is a sequence of items: one per scalar of the block's text, and an integer for each hole (its index). At run
time the generated code passes the text with each hole written `\\h` (an escape the checker refuses in source) and
the holes' display texts, each matched literally as one atom.

Matching never backtracks. The VM runs every thread in step over the text, in the order a backtracking matcher
would try them, and keeps one thread per instruction, so its time is linear in the text: at most the program's size
in threads per scalar. An iteration of a repetition beyond its minimum that matches nothing ends the repetition (its
captures stand), as a backtracking matcher's zero-width check does.
"""
from __future__ import annotations

from bisect import bisect_right

WHITE_SPACE = ((0x9, 0xD), (0x20, 0x20), (0x85, 0x85), (0xA0, 0xA0), (0x1680, 0x1680), (0x2000, 0x200A),
               (0x2028, 0x2029), (0x202F, 0x202F), (0x205F, 0x205F), (0x3000, 0x3000))   # LR 6.6's White_Space
DIGIT = ((0x30, 0x39),)
WORD = ((0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A))
MAX_SCALAR = 0x10FFFF
STEP_LIMIT = 10_000          # the compiled size a pattern may have (each atom, group boundary and alternative a step)
BOUND_LIMIT = 1_000          # the largest bound of a counted repetition
MAX_DIGITS = 18              # the longest digit group an integer field may take
ESCAPED = set("\\.*+?()[]{}|^$-/#")
CONTROL = {"n": "\n", "t": "\t", "r": "\r", "f": "\f", "v": "\v"}
HOLE_ESCAPE = "h"            # `\h`: a hole's slot in the run-time pattern; never valid in source


class PatternError(Exception):
    """A refused pattern: `code` E-EMB-002 or E-EMB-003, `offset` the item at fault (None: the opening fence),
    `construct` what was refused, in a word or two, and `message` the record's message."""

    def __init__(self, code: str, offset, construct: str, message: str):
        super().__init__(message)
        self.code, self.offset, self.construct, self.message = code, offset, construct, message

    def as_tuple(self):
        return (self.code, self.offset, self.construct, self.message)


def complement(ranges):
    out, lo = [], 0
    for a, b in sorted(ranges):
        if a > lo:
            out.append((lo, a - 1))
        lo = max(lo, b + 1)
    if lo <= MAX_SCALAR:
        out.append((lo, MAX_SCALAR))
    return tuple(out)


def merged(ranges):
    out = []
    for a, b in sorted(ranges):
        if out and a <= out[-1][1] + 1:
            out[-1] = (out[-1][0], max(out[-1][1], b))
        else:
            out.append((a, b))
    return tuple(out)


SHORTHAND = {"d": DIGIT, "w": WORD, "s": WHITE_SPACE}


def _is_hex(c):
    return isinstance(c, str) and c in "0123456789abcdefABCDEF"


# ---------------------------------------------------------------- the tree
# ('lit', scalar) ('hole', k, item offset) ('any',) ('class', ranges, negated) ('assert', kind) ('group', name, node, name_at)
# ('cat', [nodes]) ('alt', [nodes]) ('rep', node, min, max or None, greedy)
# assert kinds: 'start' (^ without m, \A), 'end' ($ without m, \z), 'bol', 'eol', 'word', 'notword'


class _Parser:
    def __init__(self, items):
        self.items = items
        self.i = 0
        self.flags = ""
        self.groups = []           # (name, offset of its first scalar, offset of its `(`)

    def at(self, k=0):
        j = self.i + k
        return self.items[j] if j < len(self.items) else None

    def bad(self, construct, message, offset=None):
        raise PatternError("E-EMB-002", self.i if offset is None else offset, construct, message)

    def hole_bad(self, context, message, offset):
        raise PatternError("E-EMB-003", offset, context, message)

    def text_at(self, k, word):
        return all(self.at(k + j) == c for j, c in enumerate(word))

    def parse(self):
        self.start_flags()
        node = self.alternation(top=True)
        return node

    def start_flags(self):
        if not self.text_at(0, "(?"):
            return
        j, letters = 2, ""
        while isinstance(self.at(j), str) and self.at(j).isascii() and self.at(j).isalpha():
            letters += self.at(j)
            j += 1
        if not letters or self.at(j) != ")":
            return                                      # an ordinary group, or a refused one, parsed as a group
        for k, c in enumerate(letters):
            if c not in "ims":
                self.bad("unknown flag", f"`{c}` is not a flag: the flags are i, m and s", 2 + k)
            if c in letters[:k]:
                self.bad("repeated flag", f"the flag `{c}` is written twice", 2 + k)
        self.flags = letters
        self.i = j + 1

    def alternation(self, top=False):
        branches = [self.concat()]
        while self.at() == "|":
            self.i += 1
            branches.append(self.concat())
        if top and self.i < len(self.items):
            self.bad("unbalanced parenthesis", "a `)` with no `(` before it")
        return branches[0] if len(branches) == 1 else ("alt", branches)

    def concat(self):
        parts = []
        while True:
            c = self.at()
            if c is None or c == "|" or c == ")":
                break
            parts.append(self.repeat())
        return parts[0] if len(parts) == 1 else ("cat", parts)

    def quantifier(self):
        """The quantifier at the cursor as (min, max, counted, length), or None."""
        c = self.at()
        if c == "*":
            return 0, None, False, 1
        if c == "+":
            return 1, None, False, 1
        if c == "?":
            return 0, 1, False, 1
        if c != "{":
            return None
        j = 1
        digits = ""
        while isinstance(self.at(j), str) and self.at(j) in "0123456789":
            digits += self.at(j)
            j += 1
        if not digits:
            return None
        low, high = int(digits), int(digits)
        if self.at(j) == ",":
            j += 1
            more = ""
            while isinstance(self.at(j), str) and self.at(j) in "0123456789":
                more += self.at(j)
                j += 1
            high = int(more) if more else None
        if self.at(j) != "}":
            return None
        return low, high, True, j + 1

    def repeat(self):
        atom = self.atom()
        q = self.quantifier()
        if q is None:
            return atom
        if atom[0] == "assert":
            self.bad("repetition of an anchor", "an anchor matches no text, so it cannot be repeated")
        low, high, counted, length = q
        at = self.i
        if counted:
            if low > BOUND_LIMIT or (high is not None and high > BOUND_LIMIT):
                self.bad("bound over 1,000", "a repetition's bounds are at most 1,000", at)
            if high is not None and high < low:
                self.bad("bounds out of order", f"the bounds {low} and {high} are out of order", at)
            hole = _first_hole(atom)
            if hole is not None:
                self.hole_bad("counted repetition", "a hole cannot be under a counted repetition; use ?, * or +, or repeat the value in code", hole)
        self.i += length
        greedy = True
        if self.at() == "?":
            greedy = False
            self.i += 1
        if self.at() == "+":
            self.bad("possessive repetition", "possessive repetition is not supported: Fortis patterns never backtrack, so write the repetition plainly")
        if self.quantifier() is not None:
            self.bad("repetition of a repetition", "a repetition cannot be repeated directly; put it in a group first")
        return ("rep", atom, low, high, greedy)

    def atom(self):
        c = self.at()
        at = self.i
        if isinstance(c, int):
            self.i += 1
            return ("hole", c, at)
        if c in ("\n", "\r"):
            self.bad("line end", "a pattern cannot hold a line end; write \\n")
        if c == "(":
            return self.group()
        if c == "[":
            return self.bracket()
        if c == ".":
            self.i += 1
            return ("any",)
        if c == "^":
            self.i += 1
            return ("assert", "bol" if "m" in self.flags else "start")
        if c == "$":
            self.i += 1
            return ("assert", "eol" if "m" in self.flags else "end")
        if c == "\\":
            return self.escape(in_class=False)
        if c in ("*", "+", "?"):
            self.bad("repetition of nothing", f"`{c}` repeats nothing; write \\{c} for the character")
        if c == "{":
            if self.quantifier() is not None:
                self.bad("repetition of nothing", "a counted repetition repeats nothing; write \\{ for the character")
            self.bad("unescaped brace", "a `{` that starts no repetition is written \\{")
        if c == "}":
            self.bad("unescaped brace", "a `}` is written \\}")
        if c == "]":
            self.bad("unescaped bracket", "a `]` outside a class is written \\]")
        self.i += 1
        return ("lit", c)

    def group(self):
        open_at = self.i
        if self.at(1) != "?":
            self.i += 1
            inner = self.alternation()
            self.close(open_at)
            return ("group", None, inner, None)
        nxt = self.at(2)
        if nxt == ":":
            self.i += 3
            inner = self.alternation()
            self.close(open_at)
            return ("group", None, inner, None)
        if nxt == "<" and self.at(3) not in ("=", "!"):
            self.i += 3
            name_at = self.i
            name = ""
            while True:
                c = self.at()
                if c is None:
                    self.bad("unclosed group name", "a group's name ends with `>`", open_at)
                if isinstance(c, int):
                    self.hole_bad("group name", "a hole cannot be part of a group's name", self.i)
                if c == ">":
                    break
                if c in ("\n", "\r"):
                    self.bad("line end", "a pattern cannot hold a line end; write \\n")
                name += c
                self.i += 1
            self.i += 1
            self.groups.append((name, name_at, open_at))
            inner = self.alternation()
            self.close(open_at)
            return ("group", name, inner, name_at)
        if nxt == "=" or nxt == "!":
            self.bad("lookahead", "lookahead is not supported: Fortis patterns match in linear time; match more and test the group", open_at)
        if nxt == "<":
            self.bad("lookbehind", "lookbehind is not supported: Fortis patterns match in linear time; match more and test the group", open_at)
        if nxt == ">":
            self.bad("atomic group", "an atomic group is not supported: Fortis patterns never backtrack, so write the group plainly", open_at)
        if nxt == "(":
            self.bad("conditional", "a conditional group is not supported; match each form as an alternative", open_at)
        if nxt == "P":
            self.bad("Python-style group", "a named group is written (?<name>…)", open_at)
        if nxt == "#":
            self.bad("comment group", "a pattern has no comments; write the comment in Fortis beside the block", open_at)
        if isinstance(nxt, int):
            self.hole_bad("flag group", "a hole cannot be part of a group's flags", self.i + 2)
        if isinstance(nxt, str) and (nxt.isascii() and nxt.isalpha() or nxt == "-"):
            self.bad("flag group after the start", "flags are written once, as (?ims) at the very start of the pattern", open_at)
        self.bad("unknown group", "`(?` starts no group Fortis patterns have: write (?:…) or (?<name>…)", open_at)

    def close(self, open_at):
        if self.at() != ")":
            self.bad("unbalanced parenthesis", "a `(` with no `)` to close it", open_at)
        self.i += 1

    def escape(self, in_class):
        at = self.i
        c = self.at(1)
        if c is None:
            self.bad("trailing backslash", "a `\\` at the end of a pattern escapes nothing")
        if isinstance(c, int):
            self.hole_bad("after a backslash", "a hole cannot follow `\\`", self.i + 1)
        if c in ESCAPED:
            self.i += 2
            return ("lit", c)
        if c in CONTROL:
            self.i += 2
            return ("lit", CONTROL[c])
        if c == "x":
            if _is_hex(self.at(2)) and _is_hex(self.at(3)):
                self.i += 4
                return ("lit", chr(int(self.at(-2) + self.at(-1), 16)))
            self.bad("hexadecimal escape", "\\x takes exactly two hexadecimal digits, as \\x41")
        if c == "u":
            if self.at(2) == "{":
                j, digits = 3, ""
                while _is_hex(self.at(j)) and len(digits) < 7:
                    digits += self.at(j)
                    j += 1
                if 1 <= len(digits) <= 6 and self.at(j) == "}":
                    value = int(digits, 16)
                    if value <= MAX_SCALAR and not 0xD800 <= value <= 0xDFFF:
                        self.i += j + 1
                        return ("lit", chr(value))
                    self.bad("scalar escape", f"U+{value:04X} is not a Unicode scalar value")
            self.bad("scalar escape", "\\u takes one to six hexadecimal digits in braces, as \\u{1F600}")
        if c in SHORTHAND or c.lower() in SHORTHAND:
            self.i += 2
            ranges = SHORTHAND[c.lower()]
            return ("class", ranges if c.islower() else complement(ranges), False)
        if c in ("A", "z", "b", "B"):
            if in_class:
                self.bad("anchor in a class", f"\\{c} is an anchor, which a class cannot hold")
            self.i += 2
            return ("assert", {"A": "start", "z": "end", "b": "word", "B": "notword"}[c])
        if c in "0123456789":
            self.bad("backreference", f"a backreference (`\\{c}`) is not supported: Fortis patterns match in linear time; match the parts and compare them in code")
        if c == "k":
            self.bad("backreference", "a backreference (`\\k<…>`) is not supported: Fortis patterns match in linear time; match the parts and compare them in code")
        if c in ("p", "P"):
            self.bad("Unicode property", f"a Unicode property (`\\{c}{{…}}`) is not supported; write the class's ranges")
        if c == "Z":
            self.bad("escape", "\\Z is not an escape of Fortis patterns; write \\z or $ for the end of the text")
        self.bad("escape", f"\\{c} is not an escape of Fortis patterns")

    def bracket(self):
        open_at = self.i
        self.i += 1
        negated = False
        if self.at() == "^":
            negated = True
            self.i += 1
        first = self.i
        ranges = []
        while True:
            c = self.at()
            if c is None:
                self.bad("unclosed class", "a `[` with no `]` to close it", open_at)
            if c == "]":
                if self.i == first:
                    self.bad("empty class", "a class needs at least one scalar; write \\] for the character")
                self.i += 1
                break
            item_at = self.i
            if isinstance(c, int):
                self.hole_bad("class", "a hole cannot stand in a class; to match one of several texts, write an alternation of holes", self.i)
            if c in ("\n", "\r"):
                self.bad("line end", "a pattern cannot hold a line end; write \\n")
            if c == "[":
                self.bad("unescaped bracket", "a `[` in a class is written \\[")
            if c == "-" and self.i != first and self.at(1) != "]":
                self.bad("misplaced hyphen", "a `-` in a class is first, last, or between the two ends of a range")
            lo = self.class_atom()
            if self.at() == "-" and self.at(1) != "]" and self.at(1) is not None:
                if lo is None:
                    self.bad("range of a class", "a range's ends are single scalars", item_at)
                self.i += 1
                if isinstance(self.at(), int):
                    self.hole_bad("class", "a hole cannot stand in a class; to match one of several texts, write an alternation of holes", self.i)
                hi_at = self.i
                if self.at() == "[":
                    self.bad("unescaped bracket", "a `[` in a class is written \\[")
                hi = self.class_atom()
                if hi is None:
                    self.bad("range of a class", "a range's ends are single scalars", hi_at)
                if ord(hi) < ord(lo):
                    self.bad("range out of order", f"the range's ends are out of order: U+{ord(lo):04X} is after U+{ord(hi):04X}", item_at)
                ranges.append((ord(lo), ord(hi)))
            elif lo is None:
                ranges.extend(self.last_class)
            else:
                ranges.append((ord(lo), ord(lo)))
        return ("class", merged(ranges), negated)

    def class_atom(self):
        """A class member at the cursor: its scalar, or None for a shorthand class (then in `self.last_class`)."""
        c = self.at()
        if c in ("\n", "\r"):
            self.bad("line end", "a pattern cannot hold a line end; write \\n")
        if c == "\\":
            node = self.escape(in_class=True)
            if node[0] == "class":
                self.last_class = node[1]
                return None
            return node[1]
        self.i += 1
        return c


def _first_hole(node):
    """The item offset of the first hole under a node, or None."""
    kind = node[0]
    if kind == "hole":
        return node[2]
    if kind in ("cat", "alt"):
        for child in node[1]:
            found = _first_hole(child)
            if found is not None:
                return found
    if kind == "group":
        return _first_hole(node[2])
    if kind == "rep":
        return _first_hole(node[1])
    return None


class Analysis:
    """A checked pattern: its flags, its named groups in order, each with whether it can be left out of a match and,
    when it matches only ASCII digits, the most it can match (else None), the pattern's compiled size, and the item
    offset of each group's name (`at`)."""

    def __init__(self, flags, groups, size, at=None):
        self.flags, self.groups, self.size, self.at = flags, groups, size, at or {}

    def as_json(self):
        return {"flags": self.flags, "size": self.size,
                "groups": [{"name": n, "optional": o, "digits": d} for n, o, d in self.groups]}


def size_of(node) -> int:
    kind = node[0]
    if kind in ("lit", "hole", "any", "class", "assert"):
        return 1
    if kind == "group":
        return size_of(node[2]) + 2
    if kind == "cat":
        return sum(size_of(c) for c in node[1])
    if kind == "alt":
        return sum(size_of(c) for c in node[1]) + len(node[1])
    _, child, low, high, _ = node
    return size_of(child) * (high if high is not None else low + 1) + 1


def digits_of(node):
    """(least, most) scalars when every text the node matches is ASCII digits (most None: unbounded), else None."""
    kind = node[0]
    if kind == "lit":
        return (1, 1) if "0" <= node[1] <= "9" else None
    if kind == "class":
        ranges, negated = node[1], node[2]
        return (1, 1) if not negated and ranges and all(0x30 <= a and b <= 0x39 for a, b in ranges) else None
    if kind == "assert":
        return (0, 0)
    if kind in ("hole", "any"):
        return None
    if kind == "group":
        return digits_of(node[2])
    if kind in ("cat", "alt"):
        parts = [digits_of(c) for c in node[1]]
        if any(p is None for p in parts):
            return None
        if kind == "cat":
            return sum(p[0] for p in parts), (None if any(p[1] is None for p in parts) else sum(p[1] for p in parts))
        return min(p[0] for p in parts), (None if any(p[1] is None for p in parts) else max(p[1] for p in parts))
    _, child, low, high, _ = node
    inner = digits_of(child)
    if inner is None:
        return None
    most = None if inner[1] is None or high is None else inner[1] * high
    if inner[1] == 0:
        most = 0
    return inner[0] * low, most


def _walk_groups(node, optional, out):
    kind = node[0]
    if kind == "group":
        if node[1] is not None:
            d = digits_of(node[2])
            out.append((node[1], optional, d[1] if d is not None and d[0] >= 1 and d[1] is not None and d[1] <= MAX_DIGITS else None))
        _walk_groups(node[2], optional, out)
    elif kind == "cat":
        for c in node[1]:
            _walk_groups(c, optional, out)
    elif kind == "alt":
        for c in node[1]:
            _walk_groups(c, True, out)
    elif kind == "rep":
        _walk_groups(node[1], optional or node[2] == 0, out)


def parse(items):
    """The tree, flags and groups of a pattern's items; PatternError for the first refusal, in the text's order."""
    parser = _Parser(list(items))
    tree = parser.parse()
    return tree, parser.flags, parser.groups


def check(items, keywords=frozenset()) -> Analysis:
    """The binding's check (LR 16.2; A.4.2 steps 3 to 5): parse, then the groups' names, then the size."""
    tree, flags, groups = parse(items)
    seen = set()
    for name, at, _ in groups:
        if not name or not (name[0] == "_" or "a" <= name[0] <= "z") or not all(c == "_" or c.isascii() and c.isalnum() for c in name):
            raise PatternError("E-EMB-002", at, "group name", f"a group's name is a lowercase identifier, as `year`; `{name}` is not")
        if name in keywords:
            raise PatternError("E-EMB-002", at, "group name", f"`{name}` is a keyword, so it cannot name a group's field")
        if name in seen:
            raise PatternError("E-EMB-002", at, "repeated group name", f"two groups are named `{name}`")
        seen.add(name)
    size = size_of(tree)
    if size > STEP_LIMIT:
        raise PatternError("E-EMB-002", None, "pattern too large", f"the pattern's compiled size is over the limit of {STEP_LIMIT:,} steps; split it, or check part of the text in code")
    found = []
    _walk_groups(tree, False, found)
    return Analysis(flags, found, size, {name: at for name, at, _ in groups})


# ---------------------------------------------------------------- run time: compile


def runtime_items(pattern: str, holes):
    """The items of a run-time pattern: `\\h` is the next hole, any other escape stays a pair."""
    items, k, i = [], 0, 0
    while i < len(pattern):
        c = pattern[i]
        if c == "\\" and i + 1 < len(pattern):
            if pattern[i + 1] == HOLE_ESCAPE:
                items.append(k)
                k += 1
            else:
                items.extend((c, pattern[i + 1]))
            i += 2
            continue
        items.append(c)
        i += 1
    if k != len(holes):
        raise ValueError(f"the pattern has {k} hole slots but {len(holes)} holes were given")
    return items


# instructions: (op, a, b)
CHAR, CHARS, CLASS, ANY, SPLIT, JMP, SAVE, MARK, ASSERT, CHECK, MATCH = range(11)


def _fold(c: str):
    if "a" <= c <= "z" or "A" <= c <= "Z":
        return c.swapcase()
    return None


class Program:
    """`enclosing[pc]`: the registers of the iterations instruction pc is inside. Two threads at one instruction and
    position are interchangeable when each of those iterations has, or has not, matched something in both; the
    earlier keeps its place (a backtracking matcher would try it first) and the later is dropped."""

    def __init__(self, code, slots, names, registers, enclosing):
        self.code, self.slots, self.names, self.registers = code, slots, names, registers
        self.enclosing = enclosing


def _nullable(node) -> bool:
    kind = node[0]
    if kind in ("lit", "any", "class"):
        return False
    if kind == "hole":
        return True                     # an empty hole matches nothing; the run-time compiler sees its text
    if kind == "assert":
        return True
    if kind == "group":
        return _nullable(node[2])
    if kind == "cat":
        return all(_nullable(c) for c in node[1])
    if kind == "alt":
        return any(_nullable(c) for c in node[1])
    return node[2] == 0 or _nullable(node[1])


class _Compiler:
    def __init__(self, flags, holes):
        self.code = []
        self.fold = "i" in flags
        self.dotall = "s" in flags
        self.holes = holes
        self.names = []
        self.registers = 0
        self.active = []             # the registers of the iterations an instruction is inside, outermost first
        self.enclosing = []          # per instruction: `active` when it was emitted

    def emit(self, op, a=None, b=None):
        self.code.append([op, a, b])
        self.enclosing.append(tuple(self.active))
        return len(self.code) - 1

    def char(self, c):
        other = _fold(c) if self.fold else None
        if other is None:
            self.emit(CHAR, c)
        else:
            self.emit(CHARS, (c, other))

    def node(self, node):
        kind = node[0]
        if kind == "lit":
            self.char(node[1])
        elif kind == "hole":
            for c in self.holes[node[1]]:
                self.char(c)
        elif kind == "any":
            self.emit(ANY, self.dotall)
        elif kind == "class":
            starts = tuple(a for a, _ in node[1])
            self.emit(CLASS, (starts, node[1], node[2]), self.fold)
        elif kind == "assert":
            self.emit(ASSERT, node[1])
        elif kind == "group":
            if node[1] is None:
                self.node(node[2])
            else:
                k = self.names.index(node[1]) + 1
                self.emit(SAVE, 2 * k)
                self.node(node[2])
                self.emit(SAVE, 2 * k + 1)
        elif kind == "cat":
            for c in node[1]:
                self.node(c)
        elif kind == "alt":
            jumps = []
            branches = node[1]
            for b in branches[:-1]:
                split = self.emit(SPLIT)
                self.code[split][1] = len(self.code)
                self.node(b)
                jumps.append(self.emit(JMP))
                self.code[split][2] = len(self.code)
            self.node(branches[-1])
            for j in jumps:
                self.code[j][1] = len(self.code)
        else:
            self.repeat(node)

    def repeat(self, node):
        _, child, low, high, greedy = node
        for _ in range(low):
            self.node(child)
        register = None
        if _nullable(child):
            register = self.registers
            self.registers += 1
        checks = []
        if high is None:
            head = self.emit(SPLIT)
            body = len(self.code)
            self.iteration(child, register, checks)
            self.emit(JMP, head)
            out = len(self.code)
            self.code[head][1:] = [body, out] if greedy else [out, body]
        else:
            splits = []
            for _ in range(high - low):
                split = self.emit(SPLIT)
                splits.append((split, len(self.code)))
                self.iteration(child, register, checks)
            out = len(self.code)
            for split, body in splits:
                self.code[split][1:] = [body, out] if greedy else [out, body]
        for pc in checks:
            self.code[pc][2] = out

    def iteration(self, child, register, checks):
        """One iteration beyond the minimum. When the child can match nothing, its start is marked and a check after
        it ends the repetition if it did (the check's exit is patched by the caller)."""
        if register is not None:
            self.active.append(register)
            self.emit(MARK, register)
        self.node(child)
        if register is not None:
            checks.append(self.emit(CHECK, register))
            self.active.pop()


def compile_pattern(pattern: str, holes=()) -> Program:
    """The program of a checked pattern and its holes' texts. A pattern the checker refused never reaches here; one
    that does is a toolchain defect, raised as ValueError."""
    items = runtime_items(pattern, list(holes))
    try:
        tree, flags, groups = parse(items)
    except PatternError as e:
        raise ValueError(f"a checked pattern was refused at run time: {e.message}") from None
    c = _Compiler(flags, list(holes))
    c.names = [name for name, _, _ in groups]
    c.emit(SAVE, 0)
    c.node(tree)
    c.emit(SAVE, 1)
    c.emit(MATCH)
    slots = 2 * (len(c.names) + 1)
    code = [tuple(i) for i in c.code]
    return Program(code, slots, c.names, c.registers, c.enclosing)


_CACHE: dict = {}
_CACHE_LIMIT = 512


def program(pattern: str, holes=()) -> Program:
    """The compiled program, cached per process: a block without holes compiles once (16.2)."""
    key = (pattern, tuple(holes))
    found = _CACHE.get(key)
    if found is None:
        if len(_CACHE) >= _CACHE_LIMIT:
            _CACHE.clear()
        found = _CACHE[key] = compile_pattern(pattern, holes)
    return found


# ---------------------------------------------------------------- run time: the Pike VM


def _is_word(text, i):
    if i < 0 or i >= len(text):
        return False
    c = text[i]
    return c == "_" or ("0" <= c <= "9") or ("a" <= c <= "z") or ("A" <= c <= "Z")


def _holds(kind, text, pos):
    if kind == "start":
        return pos == 0
    if kind == "end":
        return pos == len(text)
    if kind == "bol":
        return pos == 0 or text[pos - 1] == "\n"
    if kind == "eol":
        return pos == len(text) or text[pos] == "\n"
    word = _is_word(text, pos - 1) != _is_word(text, pos)
    return word if kind == "word" else not word


def _in_class(spec, fold, c):
    starts, ranges, negated = spec
    o = ord(c)
    k = bisect_right(starts, o) - 1
    hit = k >= 0 and o <= ranges[k][1]
    if not hit and fold:
        other = _fold(c)
        if other is not None:
            o = ord(other)
            k = bisect_right(starts, o) - 1
            hit = k >= 0 and o <= ranges[k][1]
    return hit != negated


def search(prog: Program, text: str, start: int = 0, whole: bool = False):
    """The slots of the first match at or after `start` (whole: anchored at `start` and the text's end), each a scalar
    offset or -1 for a group that took no part, or None when there is no match."""
    code = prog.code
    n = len(text)
    base = [-1] * (prog.slots + prog.registers)
    nslots = prog.slots
    matched = None
    clist = []
    seen = set()

    enclosing = prog.enclosing

    def add(lst, seen, pc, pos, slots):
        stack = [(pc, slots)]
        while stack:
            pc, slots = stack.pop()
            inside = enclosing[pc]
            key = (pc, tuple(slots[nslots + r] == pos for r in inside)) if inside else pc
            if key in seen:
                continue
            seen.add(key)
            op, a, b = code[pc]
            if op == JMP:
                stack.append((a, slots))
            elif op == SPLIT:
                stack.append((b, slots))
                stack.append((a, slots))
            elif op == SAVE or op == MARK:
                slots = list(slots)
                slots[a if op == SAVE else nslots + a] = pos
                stack.append((pc + 1, slots))
            elif op == ASSERT:
                if _holds(a, text, pos):
                    stack.append((pc + 1, slots))
            elif op == CHECK:
                # an iteration that matched nothing ends the repetition: its exit is b
                if slots[nslots + a] == pos:
                    stack.append((b, slots))
                else:
                    stack.append((pc + 1, slots))
            else:
                lst.append((pc, slots))

    pos = start
    while True:
        if matched is None and (not whole or pos == start):
            add(clist, seen, 0, pos, base)
        if not clist and (matched is not None or whole):
            break                                   # no thread is left, and none will start
        nlist = []
        nseen = set()
        c = text[pos] if pos < n else None
        for pc, slots in clist:
            op, a, b = code[pc]
            if op == MATCH:
                if whole and pos != n:
                    continue
                matched = slots
                break                               # lower-priority threads are cut
            if c is None:
                continue
            if op == CHAR:
                ok = c == a
            elif op == CHARS:
                ok = c == a[0] or c == a[1]
            elif op == ANY:
                ok = a or c != "\n"
            else:
                ok = _in_class(a, b, c)
            if ok:
                add(nlist, nseen, pc + 1, pos + 1, slots)
        if pos >= n:
            break
        clist, seen = nlist, nseen
        pos += 1
    return None if matched is None else matched[:nslots]


def find_all(prog: Program, text: str):
    """The matches left to right, none overlapping; an empty match where the previous match ended is skipped."""
    out, pos, last = [], 0, -1
    n = len(text)
    while pos <= n:
        m = search(prog, text, pos)
        if m is None:
            break
        s, e = m[0], m[1]
        if s == e == last:
            pos = s + 1
            continue
        out.append(m)
        last = e
        pos = e if e > s else e + 1
    return out


def split(prog: Program, text: str):
    """The text between the matches of find_all, left to right, empty pieces kept."""
    pieces, prev = [], 0
    for m in find_all(prog, text):
        pieces.append(text[prev:m[0]])
        prev = m[1]
    pieces.append(text[prev:])
    return pieces


def replace(prog: Program, text: str, new: str):
    """A copy of the text with each match of find_all replaced by `new`, literally."""
    out, prev = [], 0
    for m in find_all(prog, text):
        out.append(text[prev:m[0]])
        out.append(new)
        prev = m[1]
    out.append(text[prev:])
    return "".join(out)
