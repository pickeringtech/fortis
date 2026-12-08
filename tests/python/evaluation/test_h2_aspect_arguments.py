"""v1.0 stream H2 (D-1678, X-1313): an aspect's argument is a value of its parameter's type (LR 11.8, X-1182), so the
interpreter binds it as a call binds an argument, through the parameter's declared type: a bare payload variant where a
function is expected is that variant's constructor (9.7). `load_aspect` keeps each parameter's type for that, and the
binding is end to end in conformance/programs/exec_h2_aspect_declaration_argument.ft on every backend."""
import unittest

from evaluation.context import evaluator
from interpreter.eval import BoundMember
from interpreter.values import EnumInfo, EnumValue
from tree import find_all, tokens
import lexer
from conformance.generated.fortis_parser import FortisParser

SOURCE = """enum Size {
  Small
  Large(weight: Int)
}
aspect shown(make: fn(Int) Size, label: String = "x", ...rest) {
  before {}
}
"""


def aspect_of(it):
    tree = FortisParser(lexer.lex(SOURCE)).parse("module")
    return it.load_aspect(find_all(tree, "aspectDecl")[0]), tree


class LoadAspect(unittest.TestCase):
    def test_each_parameter_keeps_its_type(self):
        a, _ = aspect_of(evaluator())
        self.assertEqual([p for p, _ in a["params"]], ["make", "label"])
        self.assertEqual(sorted(a["types"]), ["label", "make"])
        self.assertEqual([t.text for t in tokens(a["types"]["make"])], ["fn", "(", "Int", ")", "Size"])
        self.assertEqual([t.text for t in tokens(a["types"]["label"])], ["String"])
        self.assertTrue(a["rest"])

    def test_a_bare_payload_variant_at_a_function_type_is_its_constructor(self):
        it = evaluator()
        a, tree = aspect_of(it)
        it.enums["Size"] = EnumInfo("Size", {"Small": [], "Large": ["weight"]}, {})
        v = it.expected(EnumValue("", "Large", {}), a["types"]["make"])
        self.assertIsInstance(v, BoundMember)
        self.assertEqual(v.member, "Large")

    def test_a_value_at_a_plain_type_is_unchanged(self):
        it = evaluator()
        a, _ = aspect_of(it)
        self.assertEqual(it.expected("heavy", a["types"]["label"]), "heavy")


if __name__ == "__main__":
    unittest.main()
