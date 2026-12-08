"""D-1015: the parser generator's lookahead tables do not follow a set's hash order, so the same grammar always
generates the same parsers, whatever hash seed `python3 -I` draws."""
import random
import unittest

from support import forall
from conformance.tools import gen_parser


def tuples(rng):
    words = ["KIND:LOWER", "KIND:UPPER", "(", ")", ":", "server", "state", "$ANY", "KIND:NL", "{", "}"]
    return [tuple(rng.choice(words) for _ in range(3)) for _ in range(rng.randint(1, 30))]


def keys_in_order(trie):
    if trie is None:
        return True
    return list(trie) == sorted(trie) and all(keys_in_order(sub) for sub in trie.values())


class GeneratorTables(unittest.TestCase):
    @forall(tuples, cases=200, seed=1015)
    def test_trie_keys_are_sorted_at_every_level(self, rows):
        self.assertTrue(keys_in_order(gen_parser.Generator.trie(None, set(rows))))

    @forall(tuples, cases=200, seed=1016)
    def test_trie_ignores_insertion_order(self, rows):
        shuffled = list(rows)
        random.Random(len(rows)).shuffle(shuffled)
        first, second = set(), set()
        for r in rows:
            first.add(r)
        for r in reversed(shuffled):
            second.add(r)
        self.assertEqual(repr(gen_parser.Generator.trie(None, first)), repr(gen_parser.Generator.trie(None, second)))


if __name__ == "__main__":
    unittest.main()
