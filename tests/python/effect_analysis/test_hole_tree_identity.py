import os
import support
import unittest
from mopup.test_checker import LIB
from checker import check
from checker import effects as fx

# D-2173: the typer keys its per-expression tables (statement temporaries, consumed operands, fresh chains, closures)
# by id(node). An interpolation hole is parsed into a tree of its own; while that tree was freed after its check, a
# later hole's nodes could reuse its ids and inherit its entries, so a generic operand was taken for a statement
# temporary and its drop charged `T.cleanup`, depending on what the process had checked before.
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
GENERIC_HOLES = """pure func rel[T](a: T, b: T) String where T implements Comparable {
  return "${a < b}/${a <= b}/${a > b}/${a >= b}/${a == b}"
}

func main(console: Console) {
  console.print("${rel(1, 2)} ${rel("a", "b")}")
}
"""
WANT = "function rel: {alloc} terms [T.compare forbids {block: pure, io: pure, mutate: pure, nondet: pure, suspend: pure}, T.equals forbids {block: pure, io: pure, mutate: pure, nondet: pure, suspend: pure}]"


def nodes(tree, out):
    """The ids of every node and token of a tree."""
    out.add(id(tree))
    if isinstance(tree, tuple) and len(tree) == 2 and isinstance(tree[1], list):
        for child in tree[1]:
            nodes(child, out)
    return out


class HoleTreeIdentity(unittest.TestCase):
    def rel_summary(self):
        check.check_source(LIB, GENERIC_HOLES, "holes.ft")
        return fx.summaries_text(check.LAST_TYPER.summaries).splitlines()

    def test_generic_holes_charge_no_cleanup(self):
        line = [x for x in self.rel_summary() if x.startswith("function rel:")]
        self.assertEqual([x.split(" authorities")[0] for x in line], [WANT])

    def test_same_summary_after_other_checks(self):
        """The programs whose check left the stale ids behind in the corpus run (e1_cleanup_list and others)."""
        fresh = self.rel_summary()
        for name in ("e1_cleanup_list", "e1_cleanup_nested", "e2_future_cold_owned_cleanup", "defer_give", "dq7_mutex_nested"):
            path = os.path.join(ROOT, "conformance", "programs", name + ".ft")
            with open(path, encoding="utf-8") as f:
                check.check_source(LIB, f.read(), path)
            self.assertEqual(self.rel_summary(), fresh, name)

    def test_hole_trees_live_while_their_ids_are_held(self):
        check.check_source(LIB, GENERIC_HOLES, "holes.ft")
        ty = check.LAST_TYPER
        self.assertGreaterEqual(len(ty.parsed_trees), 6)        # five holes in rel, two in main
        live = set()
        for tree in ty.parsed_trees:
            nodes(tree, live)
        held = set(ty.temporary_values) | set(ty.consumed_ops) | set(ty.chain_fresh)
        # every id a table holds names a node that is still alive: one of the parsed trees or the module's own
        module = set()
        nodes(ty.module_tree, module)
        self.assertLessEqual(held, live | module)


if __name__ == "__main__":
    unittest.main()
