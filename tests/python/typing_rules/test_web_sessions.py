"""The session checks share their cases with the production checker."""
import unittest
from support import ROOT, table_tests
import names
import parser
import lexer
from checker import heads
from checker.check import check_source, check_tree
from checker.decls import Session
LIB = names.Library(parser.load_grammar(str(ROOT / "reference/grammar/fortis.ebnf")))
def check(test, data, expect):
    lib = LIB
    if data.get("modules"):
        lib = names.Library(LIB.rec)
        for name, source in data["modules"].items():
            parsed = lib.rec.parse(lexer.lex(heads.elaborate(source).text), "module")
            lib.modules[name] = names.LibraryModule(name + ".ft", lib.rec, parsed, "sample")
    if data.get("entryModules"):
        entry_lib = names.Library(LIB.rec)
        for name, source in data["entryModules"].items():
            parsed = entry_lib.rec.parse(lexer.lex(heads.elaborate(source).text), "module")
            entry_lib.modules[name] = names.LibraryModule(name + ".ft", entry_lib.rec, parsed, "app")
        session = Session()
        session.web_entry_libraries = (lib, entry_lib)
        parsed = lib.rec.parse(lexer.lex(heads.elaborate(data["source"]).text), "module")
        records = check_tree(lib, parsed, "web_sessions.ft", module=data["module"], package="sample", session=session)
    else:
        records = check_source(lib, data["source"], "web_sessions.ft", module=data.get("module", "main"), package="sample" if data.get("modules") else "")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)
class Sessions(unittest.TestCase):
    pass
table_tests(Sessions, "http/session_checks.json", check)
