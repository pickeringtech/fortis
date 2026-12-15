"""The regex engine against the shared tables (LR 16.2; X-1405), which fortis-runtime's regex.rs passes too:
tests/cases/regex/patterns.json (each pattern's refusal, or its flags, groups and size) and matches.json (each
operation's result)."""
import time
import unittest

from support import table_tests
import lexer
from interpreter import patterns as P

KEYWORDS = frozenset(lexer.KEYWORDS)


def items(segments):
    out = []
    for k, seg in enumerate(segments):
        out.extend(seg)
        if k < len(segments) - 1:
            out.append(k)
    return out


def check_pattern(test, data, expect):
    try:
        analysis = P.check(items(data["segments"]), KEYWORDS)
    except P.PatternError as e:
        test.assertEqual({"code": e.code, "offset": e.offset, "construct": e.construct, "message": e.message}, expect)
    else:
        test.assertIsNone(expect["code"])
        test.assertEqual({"code": None, **analysis.as_json()}, expect)


def check_match(test, data, expect):
    prog = P.program(data["pattern"], data["holes"])
    test.assertEqual(prog.names, expect["names"])
    text, op = data["text"], data["op"]
    if op == "search":
        test.assertEqual(P.search(prog, text, data.get("from", 0), False), expect["slots"])
    elif op == "whole":
        test.assertEqual(P.search(prog, text, 0, True), expect["slots"])
    elif op == "findAll":
        test.assertEqual(P.find_all(prog, text), expect["matches"])
    elif op == "split":
        test.assertEqual(P.split(prog, text), expect["pieces"])
    else:
        test.assertEqual(P.replace(prog, text, data["new"]), expect["text"])


class RegexPatterns(unittest.TestCase):
    pass


class RegexMatches(unittest.TestCase):
    pass


table_tests(RegexPatterns, "regex/patterns.json", check_pattern)
table_tests(RegexMatches, "regex/matches.json", check_match)


class RegexEngine(unittest.TestCase):
    def test_hole_slots_count(self):
        with self.assertRaises(ValueError):
            P.compile_pattern("\\h\\h", ["a"])

    def test_a_refused_pattern_never_compiles(self):
        with self.assertRaises(ValueError):
            P.compile_pattern("(a", [])

    def test_compiled_once_per_pattern_and_holes(self):
        self.assertIs(P.program("a+b", ()), P.program("a+b", ()))
        self.assertIsNot(P.program("\\h", ("x",)), P.program("\\h", ("y",)))

    def test_linear_time(self):
        """Patterns a backtracking matcher takes exponential time on, on a text 16 times longer, take at most about 16
        times as long: a ratio, not a time, so a loaded machine does not fail it. Each length's time is the least of
        five runs, so one preemption during a run (a ratio of 90 under load on Python 3.12) does not fail it either."""
        for pattern in ["(?:a*)*b", "(?:a|a)*b", "(?:a+)+$", "(?:.*a){12}"]:
            prog = P.program(pattern)

            def run(n):
                text = "a" * n
                best = float("inf")
                for _ in range(5):
                    start = time.perf_counter()
                    P.search(prog, text)
                    best = min(best, time.perf_counter() - start)
                return best
            small = max(run(256), 1e-4)
            large = run(4096)
            with self.subTest(pattern=pattern):
                self.assertLess(large / small, 64)


if __name__ == "__main__":
    unittest.main()
