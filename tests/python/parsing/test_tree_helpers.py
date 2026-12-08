"""The parse-tree helpers (conformance/tools/tree.py; D-2231) written as plain loops give exactly what their recursive
definitions give: the same nodes and tokens in the same order, the same objects, the same spliced children of a
checked lambda head, and a walk that reaches children appended while it runs."""
import random
import unittest

from support import ROOT, forall
from lexer import Token, lex
import parser
import tree


# ---- the recursive definitions the loops replace (tree.py before D-2231)
def ref_is_node(x):
    return isinstance(x, tuple)


def ref_name(node):
    return node[0] if ref_is_node(node) else None


def ref_children(node):
    if not ref_is_node(node):
        return []
    raw = node[1]
    head = next((c[1] for c in raw if ref_name(c) == "inferredLambdaHead"), None)
    if head is None:
        return raw
    out = [c for c in raw if ref_name(c) != "inferredLambdaHead"]
    at = next(i for i, c in enumerate(out) if isinstance(c, Token) and c.text == "fn") + 1
    out[at:at] = [c for c in ref_children(head) if ref_name(c) == "captureList" or isinstance(c, Token) and c.text in ("mut", "once")]
    return out


def ref_walk(node):
    if ref_is_node(node):
        yield node
        for c in node[1]:
            yield from ref_walk(c)


def ref_find_all(node, rule):
    return [n for n in ref_walk(node) if n[0] == rule]


def ref_find(node, rule):
    for n in ref_walk(node):
        if n[0] == rule:
            return n
    return None


def ref_tokens(node):
    if isinstance(node, Token):
        return [node]
    out = []
    for c in (node[1] if ref_is_node(node) else []):
        if ref_name(c) != "inferredLambdaHead":
            out.extend(ref_tokens(c))
    return out


RULES = ("expr", "block", "memberName", "typeRef", "lambda", "funcHead", "captureList", "inferredParamMode", "nothing")


def same_list(a, b):
    return len(a) == len(b) and all(x is y for x, y in zip(a, b))


def agree(case, node):
    case.assertIs(tree.is_node(node), ref_is_node(node))
    case.assertEqual(tree.name(node), ref_name(node))
    case.assertTrue(same_list(tree.children(node), ref_children(node)))
    case.assertIs(tree.children(node) is (node[1] if isinstance(node, tuple) else None),
                  ref_children(node) is (node[1] if isinstance(node, tuple) else None))
    case.assertTrue(same_list(list(tree.walk(node)), list(ref_walk(node))))
    case.assertTrue(same_list(tree.tokens(node), ref_tokens(node)))
    for rule in RULES:
        case.assertIs(tree.find(node, rule), ref_find(node, rule))
        case.assertTrue(same_list(tree.find_all(node, rule), ref_find_all(node, rule)))
    for k in range(4):                     # first_tokens is tokens' prefix (D-2236)
        case.assertTrue(same_list(tree.first_tokens(node, k), ref_tokens(node)[:k]))
    first = tree.first_of(node, RULES)     # first_of is find, rule by rule, from one walk (D-2236)
    case.assertEqual(sorted(first), sorted(r for r in RULES if ref_find(node, r) is not None))
    for rule in RULES:
        case.assertIs(first.get(rule), ref_find(node, rule))


def tok(text, kind="LOWER"):
    return Token(kind, text, 1, 1)


def random_tree(rng, depth=0):
    """A tree with every shape a reader meets: tokens, nested nodes, a checked lambda head and an inferred mode."""
    if depth > 4 or rng.random() < 0.25:
        return tok(rng.choice(["a", "fn", "mut", "once", "x"]), rng.choice(["LOWER", "KW"]))
    kids = [random_tree(rng, depth + 1) for _ in range(rng.randint(0, 4))]
    if rng.random() < 0.2:
        kids.append(("inferredParamMode", rng.choice(["owned", "editable"])))
    if rng.random() < 0.15:
        kids.insert(0, tok("fn", "KW"))
        kids.append(("inferredLambdaHead", ("lambda", [tok("fn", "KW"), tok("mut", "KW"), ("captureList", [tok("a")])])))
    return (rng.choice(RULES[:-1]), kids)


class Helpers(unittest.TestCase):
    @forall(random_tree, cases=300, seed=2231)
    def test_random_trees_read_alike(self, node):
        for n in [node] + list(ref_walk(node)):
            agree(self, n)

    def test_non_nodes(self):
        for x in (None, tok("a"), [], "text", ("only",)[0]):
            self.assertEqual(tree.children(x), ref_children(x))
            self.assertEqual(list(tree.walk(x)), list(ref_walk(x)))
            self.assertIsNone(tree.find(x, "expr"))
            self.assertEqual(tree.find_all(x, "expr"), [])
            self.assertEqual(tree.tokens(x), ref_tokens(x))
            for k in range(3):
                self.assertEqual(tree.first_tokens(x, k), ref_tokens(x)[:k])
            self.assertEqual(tree.first_of(x, ("expr",)), {})

    def test_a_child_appended_while_walking_is_walked(self):
        def grow(walker):
            root = ("module", [("a", [tok("x")]), ("b", [])])
            seen = []
            for n in walker(root):
                seen.append(n[0])
                if n[0] == "a":
                    n[1].append(("late", [tok("y")]))
                    root[1].append(("last", []))
            return seen
        self.assertEqual(grow(tree.walk), grow(ref_walk))
        self.assertEqual(grow(tree.walk), ["module", "a", "late", "b", "last"])

    def test_the_repository_library_and_examples_read_alike(self):
        rec = parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf"))
        paths = sorted((ROOT / "reference" / "library").rglob("*.ft")) + sorted((ROOT / "examples").glob("*.ft"))
        rng = random.Random(2231)
        compared = 0
        for path in paths:
            try:
                module = rec.parse(lex(path.read_text(encoding="utf-8")), "module")
            except Exception:  # noqa: BLE001  (a file the grammar refuses has no tree to read)
                continue
            nodes = list(ref_walk(module))
            for n in [module] + rng.sample(nodes, min(40, len(nodes))):
                agree(self, n)
                compared += 1
        self.assertGreater(compared, 500)


if __name__ == "__main__":
    unittest.main()
