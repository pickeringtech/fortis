"""An enum's member is the class member `enumMember` wraps (LR 9.1, 9.3, 4.4), so it is read as a class's is: its
`export` (D-2028: an exported method of an exported enum was E-NAM-004 in another module) and its associated constant's
written type (D-1874: never checked). compiler/crates/fortis-types/tests/enum_members.rs is the twin."""
import os
import unittest

from support import ROOT
from lexer import lex
from conformance.generated.fortis_parser import FortisParser
from checker.decls import DeclChecker
from name_rules.test_resolution import library

ENUM = ("export enum Shape {\n  Dot\n  Line(length: Int)\n\n  export const unit = 1\n\n  export func label(self) Int => 1\n\n"
        "  export func line(n: Int) Shape => Line(length: n)\n\n  func hidden(self) Int => 0\n\n"
        "  export convert to Int(self) {\n    return 1\n  }\n}\n")


class EnumMembers(unittest.TestCase):
    def test_an_enum_member_s_export_is_its_own(self):
        dc = DeclChecker(library(), 'unit.ft')
        dc.load(FortisParser(lex(ENUM)).parse('module'))
        shape = dc.table.decls['Shape']
        self.assertEqual({m: shape.methods[m].exported for m in ('label', 'line', 'hidden')},
                         {'label': True, 'line': True, 'hidden': False})
        self.assertTrue(all(c.exported for c in shape.converts))
        self.assertIn('unit', shape.constants)

    def test_an_enum_s_constant_is_checked_against_its_type(self):
        import names
        import parser
        from checker import check
        source = ("enum Shape {\n  Dot\n\n  const small: Int<0..5> = 10\n  const text: String = 3\n  const fine: Int<0..5> = 4\n}\n\n"
                  "func main() {\n}\n")
        rec = parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))
        records = check.check_source(names.Library(rec), source, "unit.ft")
        self.assertEqual(sorted((r["line"], r["code"]) for r in records), [(4, "E-REF-001"), (5, "E-TYP-040")])


if __name__ == "__main__":
    unittest.main()
