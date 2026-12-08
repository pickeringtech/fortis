"""Platform 4.1 (v0.3 R5, R10; X-900, X-901): route templates, binding and conflicts over plain data."""
import unittest
from support import table_tests
from checker import http


def segs(route):
    return {"method": route[0], "segments": route[1]}


def check(test, data, expect):
    op = data["op"]
    if op == "template":
        segments, problem = http.parse_template(data["path"])
        if expect.get("problem"):
            test.assertIsNotNone(problem)
        else:
            test.assertIsNone(problem, problem)
            test.assertEqual([list(s) for s in segments], expect["segments"])
    elif op == "bind":
        segments, problem = http.parse_template(data["path"])
        test.assertIsNone(problem)
        places, problems = http.bind(data["method"], segments, [(n, "context" if c else "request") for n, c in data["params"]])
        test.assertEqual([[n, places[n]] for n, _ in data["params"]], expect["places"])
        test.assertEqual([[code, p] for code, p, _ in problems], expect["problems"])
    else:
        test.assertEqual(http.conflict(segs(data["a"]), segs(data["b"])), expect)
        test.assertEqual(http.conflict(segs(data["b"]), segs(data["a"])), expect)


class Routes(unittest.TestCase):
    pass


table_tests(Routes, "http/routes.json", check)
