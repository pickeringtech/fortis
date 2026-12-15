"""The regex engine against Python's `re`, on the dialect they share (Language Reference 16.2; X-145, X-1405).

    python3 -I conformance/tools/regex_oracle.py [--json] [--strings N] [--seed S]

For every accepted pattern of tests/cases/regex/patterns.json (holes filled with seeded texts) and every pattern of
matches.json, the pattern is translated to Python's syntax and both engines answer the same questions: the first
match from each offset (`search`), the whole-text match (`fullmatch`), and every match left to right with 16.2's
rule for an empty match where the previous one ended (`findAll`, which `split` and `replace` are made of). Each is
asked on the case's own text and on N seeded strings (200 by default) drawn from the pattern's scalars and a few
others; a pattern with a repetition inside a repetition is asked only on strings of at most 12 scalars, where
Python's backtracking stays quick, and the table's random patterns only on their own texts. Spans and every named group must agree.

The translation is made from interpreter/patterns.py's tree, so it tests the matcher; the parser is held by the
tables' hand-checked refusals and groups. `re.ASCII` gives `\\d`, `\\w`, `\\b` and the `i` flag their ASCII meaning;
`\\s` is written as LR 6.6's White_Space ranges, `$` without `m` as `\\Z` (the end of the text only), `.` keeps
Python's meaning (any scalar but a line feed, all with `s`). Exit 0 when every answer agrees, 1 otherwise."""
from __future__ import annotations

import argparse
import json
import os
import random
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, ROOT)
sys.path.insert(0, HERE)
from interpreter import patterns as P  # noqa: E402
import lexer  # noqa: E402

KEYWORDS = frozenset(lexer.KEYWORDS)
EXTRA = "ab1_ \n\t. é😀-AZ"
BUDGET = 400_000            # instructions times scalars for one pattern's seeded texts
ANCHORS = {"start": r"\A", "end": r"\Z", "bol": "^", "eol": "$", "word": r"\b", "notword": r"\B"}


def scalar(c: int) -> str:
    return "\\U%08x" % c


def translate(node, holes) -> str:
    kind = node[0]
    if kind == "lit":
        return re.escape(node[1])
    if kind == "hole":
        return "(?:" + re.escape(holes[node[1]]) + ")"
    if kind == "any":
        return "."
    if kind == "class":
        body = "".join(scalar(a) if a == b else scalar(a) + "-" + scalar(b) for a, b in node[1])
        return "[" + ("^" if node[2] else "") + body + "]"
    if kind == "assert":
        return ANCHORS[node[1]]
    if kind == "group":
        inner = translate(node[2], holes)
        return f"(?P<{node[1]}>{inner})" if node[1] is not None else f"(?:{inner})"
    if kind == "cat":
        return "".join("(?:" + translate(c, holes) + ")" for c in node[1])
    if kind == "alt":
        return "|".join("(?:" + translate(c, holes) + ")" for c in node[1])
    _, child, low, high, greedy = node
    q = "{%d,%s}" % (low, "" if high is None else high)
    return "(?:" + translate(child, holes) + ")" + q + ("" if greedy else "?")


def python_pattern(pattern: str, holes):
    tree, flags, groups = P.parse(P.runtime_items(pattern, list(holes)))
    options = re.ASCII
    if "i" in flags:
        options |= re.IGNORECASE
    if "m" in flags:
        options |= re.MULTILINE
    if "s" in flags:
        options |= re.DOTALL
    return re.compile(translate(tree, list(holes)), options), [name for name, _, _ in groups], tree


def nested(node, depth=0) -> bool:
    kind = node[0]
    if kind == "rep":
        if depth and (node[3] is None or node[3] > 1):
            return True
        return nested(node[1], depth + (1 if node[3] is None or node[3] > 1 else 0))
    if kind == "group":
        return nested(node[2], depth)
    if kind in ("cat", "alt"):
        return any(nested(c, depth) for c in node[1])
    return False


def python_slots(m, names):
    if m is None:
        return None
    out = [m.start(), m.end()]
    for name in names:
        s, e = m.span(name)
        out.extend([s, e])
    return out


def python_find_all(compiled, names, text):
    out, pos, last = [], 0, -1
    while pos <= len(text):
        m = compiled.search(text, pos)
        if m is None:
            break
        s, e = m.span()
        if s == e == last:
            pos = s + 1
            continue
        out.append(python_slots(m, names))
        last = e
        pos = e if e > s else e + 1
    return out


def compare(pattern, holes, texts, long_texts=()):
    """The disagreements of the two engines on one pattern: (question, text, ours, Python's). A long text (a case's
    own, such as one matched against a 64 KiB hole) is asked only for the whole-text match: a search would try the
    hole from every offset, the cost 16.2 states (the text's length times the pattern's, holes included)."""
    compiled, names, tree = python_pattern(pattern, holes)
    prog = P.program(pattern, holes)
    problems = []
    for text in list(texts) + list(long_texts):
        long = text in long_texts
        for start in sorted({0, len(text) // 2, len(text)}) if not long else ():
            ours, theirs = P.search(prog, text, start, False), python_slots(compiled.search(text, start), names)
            if ours != theirs:
                problems.append((f"search from {start}", text, ours, theirs))
        ours, theirs = P.search(prog, text, 0, True), python_slots(compiled.fullmatch(text), names)
        if ours != theirs:
            problems.append(("fullmatch", text, ours, theirs))
        if long:
            continue
        ours, theirs = P.find_all(prog, text), python_find_all(compiled, names, text)
        if ours != theirs:
            problems.append(("findAll", text, ours, theirs))
    return problems


def strings(rng, alphabet, count, longest):
    out = [""]
    for _ in range(count):
        out.append("".join(rng.choice(alphabet) for _ in range(rng.randint(0, longest))))
    return out


def scalars_of(node, out):
    kind = node[0]
    if kind == "lit":
        out.add(node[1])
    elif kind == "class":
        for a, b in node[1][:6]:
            out.update(chr(c) for c in {a, b, (a + b) // 2} if not 0xD800 <= c <= 0xDFFF)
    elif kind == "group":
        scalars_of(node[2], out)
    elif kind in ("cat", "alt"):
        for c in node[1]:
            scalars_of(c, out)
    elif kind == "rep":
        scalars_of(node[1], out)
    return out


def cases():
    """(name, run-time pattern, holes, the case's own texts) for every pattern the tables hold."""
    tables = os.path.join(ROOT, "tests", "cases", "regex")
    rng = random.Random(1405)
    with open(os.path.join(tables, "patterns.json"), encoding="utf-8") as f:
        for row in json.load(f):
            if row["expect"]["code"] is not None:
                continue
            segments = row["input"]["segments"]
            pattern = "\\h".join(segments)
            for k in range(3):
                holes = ["".join(rng.choice("ab.*") for _ in range(k)) for _ in segments[1:]]
                yield row["name"] + f" (holes {k})", pattern, holes, []
                if len(segments) == 1:
                    break
    with open(os.path.join(tables, "matches.json"), encoding="utf-8") as f:
        for row in json.load(f):
            yield row["name"], row["input"]["pattern"], row["input"]["holes"], [row["input"]["text"]]


def random_case(name) -> bool:
    """The table's random patterns (`fuzz_…`) nest repetitions three deep, where Python's backtracking takes
    exponential time on longer texts: they are asked only on their own short text."""
    return name.startswith("fuzz_")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--strings", type=int, default=200)
    ap.add_argument("--seed", type=int, default=145)
    args = ap.parse_args(argv)
    rng = random.Random(args.seed)
    checked, failures = 0, []
    for name, pattern, holes, own in cases():
        _, _, tree = python_pattern(pattern, holes)
        alphabet = "".join(sorted(scalars_of(tree, set()) | set(EXTRA) | set("".join(holes))))
        longest = 12 if nested(tree) else 40
        # the Python VM's work is the text's length times the program's: a large program is asked fewer, shorter texts
        size = len(P.program(pattern, holes).code)
        count = max(8, min(args.strings, BUDGET // (size * longest)))
        if size > 400:
            longest = 8
        texts = [t for t in own if len(t) <= 64] + ([] if random_case(name) else strings(rng, alphabet, count, longest))
        problems = compare(pattern, holes, texts, [t for t in own if len(t) > 64])
        checked += 1
        failures.extend({"case": name, "pattern": pattern, "holes": holes, "question": q, "text": t, "ours": o, "python": p}
                        for q, t, o, p in problems[:3])
    if args.json:
        print(json.dumps({"patterns": checked, "failures": failures}, ensure_ascii=False))
    else:
        for f in failures[:40]:
            print(f"DIFFER {f['case']}: {f['question']} on {f['text']!r}: ours {f['ours']}, Python {f['python']}")
        print(f"regex oracle: {checked} patterns, {len(failures)} disagreements")
    return 1 if failures else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
