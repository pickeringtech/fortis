"""The library part of DeclChecker.load is made once per process for each library, import list and setting, and every
later checker starts from a copy of it (checker/decls.py `_library_load_state`; D-2238): the records of every check
are those of a fresh load, no check's changes reach the kept state or another check, and a checker whose inputs are
not all known (a package's session, a non-shared library) loads as before."""
import copy
import json
import os
import unittest
from unittest import mock

from support import ROOT
from checker import check, decls
from checker.decls import DeclChecker, Session, _state_print
import lexer
import names
import parser

GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")
SOURCE = "import fortis.host { Console }\nimport fortis.collections\n\nfunc main(console: Console, args: List[String]) {\n  console.print(\"x\")\n}\n"


def fixtures(step):
    syntax = json.loads((ROOT / "conformance" / "results.json").read_text(encoding="utf-8"))["results"]
    fx = [r for r in syntax if not (r["verdict"] == "illustrative" or "statements" in (r.get("detail") or "")
                                    or r["status"] not in ("PASS", "INFO"))]
    return fx[::step]


def records(lib, rows):
    out = {}
    for r in rows:
        src = (ROOT / r["path"]).read_text(encoding="utf-8")
        try:
            out[r["path"]] = json.dumps(names.with_import_lints(False, lambda: check.check_source(lib, src, r["path"])),
                                        sort_keys=True, default=repr)
        except Exception as e:  # noqa: BLE001  (a fixture the reference refuses with an exception is compared too)
            out[r["path"]] = "exception " + repr(e)
    return out


class LibraryLoad(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)
        self.lib = names.Library(self.rec)
        self.tree = self.rec.parse(lexer.lex(SOURCE), "module")

    def test_records_are_those_of_a_fresh_load(self):
        rows = fixtures(120)
        kept = records(self.lib, rows)
        with mock.patch.object(DeclChecker, "_library_load_key", lambda self, mtree: None):
            fresh = records(self.lib, rows)
        self.assertEqual(kept, fresh)
        with mock.patch.dict(os.environ, {decls.LIBRARY_LOAD_VERIFY_ENV: "1"}):
            self.assertEqual(records(self.lib, rows), fresh)

    def test_a_later_checker_starts_from_a_copy_and_loads_no_library_declaration(self):
        decls._LIBRARY_LOADS.clear()
        first = DeclChecker(self.lib, "a.ft")
        first.load(self.tree)
        second = DeclChecker(self.lib, "a.ft")
        kept = decls._LIBRARY_LOADS[second._library_load_key(self.tree)]
        with mock.patch.object(DeclChecker, "load_decl", side_effect=AssertionError("loaded again")) as again:
            second._install_library_load(kept)
            again.assert_not_called()
        self.assertEqual(_state_print({"t": second.table}), _state_print({"t": kept["checker"]["table"]}))
        self.assertIsNot(second.table, first.table)
        self.assertIsNot(second.table, kept["checker"]["table"])
        for k, d in second.table.decls.items():
            self.assertIsNot(d, first.table.decls[k])
            self.assertIsNot(d, kept["checker"]["table"].decls[k])
            if d.sig is not None:
                self.assertIsNot(d.sig, first.table.decls[k].sig)
        for k, d in second.prelude_decls.items():            # the prelude's view names the very copies the table holds
            self.assertIs(d, second.table.decls.get(k, d))

    def test_no_check_changes_the_kept_state(self):
        dc = DeclChecker(self.lib, "b.ft")
        dc.load(self.tree)
        key = DeclChecker(self.lib, "b.ft")._library_load_key(self.tree)
        before = _state_print(decls._LIBRARY_LOADS[key])
        for d in list(dc.table.decls.values()):
            d.methods.clear()
            d.fields["changed"] = None
            if d.sig is not None:
                d.sig.params.append(("changed", None, ""))
        dc.table.decls["Changed"] = copy.copy(next(iter(dc.table.decls.values())))
        self.assertEqual(_state_print(decls._LIBRARY_LOADS[key]), before)
        other = DeclChecker(self.lib, "b.ft")
        other.load(self.tree)
        self.assertNotIn("Changed", other.table.decls)

    def test_unknown_inputs_load_as_before(self):
        self.assertIsNone(DeclChecker(self.lib, "c.ft", session=self._used_session())._library_load_key(self.tree))

        class StandIn:
            def parse(self, toks, start):
                return parser.load_grammar(GRAMMAR).parse(toks, start)
        stand_in = names.Library(StandIn())
        self.assertIsNone(stand_in.fingerprint())
        self.assertIsNone(DeclChecker(stand_in, "c.ft")._library_load_key(self.tree))
        dc = DeclChecker(self.lib, "c.ft")
        dc.load(self.tree)
        self.assertIsNone(dc._library_load_key(self.tree))          # a checker already loaded is not fresh

    def test_a_library_part_with_a_finding_is_kept_for_its_file_only(self):
        tree = self.rec.parse(lexer.lex("import fortis.money\n\nfunc f() {}\n"), "module")
        load = DeclChecker._load_library_part
        calls = []

        def with_finding(self, mtree):
            calls.append(self.file)
            load(self, mtree)
            self.records.append({"code": "E-TEST", "file": self.file})
        with mock.patch.object(DeclChecker, "_load_library_part", with_finding), mock.patch.dict(decls._LIBRARY_LOADS, clear=True):
            for file in ("one.ft", "two.ft", "one.ft", "two.ft"):
                dc = DeclChecker(self.lib, file)
                dc.load(tree)
                self.assertEqual([r["file"] for r in dc.records if r.get("code") == "E-TEST"], [file])
        self.assertEqual(calls, ["one.ft", "two.ft"])        # each file's later checks start from its own kept part

    def _used_session(self):
        s = Session()
        s.inferred_consts[("m", "x")] = None
        return s

    def test_the_key_names_everything_the_library_part_reads(self):
        a = DeclChecker(self.lib, "d.ft")._library_load_key(self.tree)
        other_imports = self.rec.parse(lexer.lex("import fortis.text\n"), "module")
        self.assertNotEqual(a, DeclChecker(self.lib, "d.ft")._library_load_key(other_imports))
        self.assertNotEqual(a, DeclChecker(self.lib, "d.ft", module_name="other")._library_load_key(self.tree))
        self.assertNotEqual(a, DeclChecker(self.lib, "d.ft", package="p")._library_load_key(self.tree))
        self.assertEqual(a, DeclChecker(names.Library(parser.load_grammar(GRAMMAR)), "e.ft")._library_load_key(self.tree))
        lib = names.Library(self.rec)
        lib.test_modules.add("fortis.host")
        self.assertNotEqual(a, DeclChecker(lib, "d.ft")._library_load_key(self.tree))


if __name__ == "__main__":
    unittest.main()
