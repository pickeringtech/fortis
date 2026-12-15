"""The structured model grammar and the kit declarations (X-970, X-973)."""
import unittest
from support import table_tests, ROOT
import lexer
import names
import parser
import tree
from conformance.generated.fortis_parser import FortisParser, ParseError
from checker.check import check_source

GRAMMAR = parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf"))
LIB = names.Library(GRAMMAR)


def check(test, data, expect):
    source = data["source"]
    if not expect["parse"]:
        with test.assertRaises(parser.ParseFailure):
            GRAMMAR.parse(lexer.lex(source), "module")
        with test.assertRaises(ParseError):
            FortisParser(lexer.lex(source)).parse("module")
        return
    parsed = FortisParser(lexer.lex(source)).parse("module")
    test.assertEqual(parsed, GRAMMAR.parse(lexer.lex(source), "module"))
    head = tree.find(parsed, "headBlock")
    members = tree.find_all(head, "modelMember")
    test.assertEqual([tree.name(next(c for c in tree.children(m) if tree.is_node(c))) for m in members], expect["entries"])


class DataModels(unittest.TestCase):
    pass


table_tests(DataModels, "data/models.json", check)


def kit(test, data, expect):
    records = check_source(LIB, data["source"], "data.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)


class DataKit(unittest.TestCase):
    pass


class DataStatements(unittest.TestCase):
    pass


table_tests(DataKit, "data/kit.json", kit)
def statement(test, data, expect):
    from checker.models import analyse, statements, postgres_statements
    source = data["source"]
    test.assertEqual(FortisParser(lexer.lex(source)).parse("module"), GRAMMAR.parse(lexer.lex(source), "module"))
    models, problems = analyse(source)
    test.assertEqual(problems, [])
    test.assertEqual(len(models), 1)
    test.assertEqual(statements(models[0], data.get("where", [])), expect["statements"])
    # the same members for PostgreSQL, fixed byte for byte too (X-1407)
    test.assertEqual(postgres_statements(models[0], data.get("where", [])), expect["postgres"])


table_tests(DataStatements, "data/statements.json", statement)
