"""D-2284: what a parser reads grows with the source and not twofold with each level of nesting (LR 3.2 P3: where
alternatives overlap they are tried in order). compiler/crates/fortis-syntax/tests/nesting.rs reads the same table."""
import unittest

from support import table_tests
from lexer import Token, lex
from conformance.generated.fortis_parser import FortisParser, ParseError


def source(inp, depth):
    return inp['before'] + inp['open'] * depth + inp['inside'] + inp['close'] * depth + inp['after']


def nodes(tree):
    """Each node of the tree by identity, with how often it is met."""
    met, stack = {}, [tree]
    while stack:
        node = stack.pop()
        if not isinstance(node, Token):
            met[id(node)] = met.get(id(node), 0) + 1
            stack.extend(node[1])
    return met


def nested(test, inp, expect):
    if expect:
        parser = FortisParser(lex(source(inp, 12)))
        tree = parser.parse('module')
        test.assertEqual(parser.fallbacks, 0)
        # the choices a parse makes: at most three for each level, where reading a level again for each made 2 ** 12
        test.assertLessEqual(parser.ordered, 3 * 12 + 2)
        test.assertEqual(set(nodes(tree).values()), {1})        # a subtree kept for the next alternative is in the tree once
    # and near the nesting quota (LR 3.1)
    deep = FortisParser(lex(source(inp, 80 if sum(inp['open'].count(b) for b in '([{') > 1 else 240)))
    if expect:
        deep.parse('module')
    else:
        with test.assertRaises(ParseError):
            deep.parse('module')


class Nesting(unittest.TestCase):
    pass


table_tests(Nesting, 'parser/nesting.json', nested)


if __name__ == '__main__':
    unittest.main()
