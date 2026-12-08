"""The core library's signature modules are built once per process and shared by every names.Library (D-2232): each
Library has tables of its own, a shared module is exactly the module a fresh build gives, a changed source gives
another module, a stand-in grammar shares nothing, no check changes a shared module, and FORTIS_LIBRARY_VERIFY=1
refuses one that a reader changed."""
import os
import tempfile
import unittest

from support import ROOT
from checker import check
import names
import parser

GRAMMAR = str(ROOT / "reference" / "grammar" / "fortis.ebnf")


def fresh_modules(rec):
    """The modules as names.Library built them before D-2232: a new LibraryModule for each file."""
    out = {}
    for m in names.CORE_MODULES:
        p = os.path.join(names.LIB, m + ".ft")
        if os.path.exists(p):
            out["fortis." + m] = names.LibraryModule(p, rec)
    for sub in ("kits", "examples"):
        d = os.path.join(names.LIB, sub)
        for f in sorted(os.listdir(d)) if os.path.isdir(d) else []:
            if f.endswith(".ft"):
                out[f[:-3]] = names.LibraryModule(os.path.join(d, f), rec, package=("fortis" if sub == "kits" else f[:-3].rsplit(".", 1)[0] + "@0.0.0"))
    return out


class SharedModules(unittest.TestCase):
    def setUp(self):
        self.rec = parser.load_grammar(GRAMMAR)

    def test_two_libraries_share_their_modules_but_not_their_tables(self):
        a, b = names.Library(self.rec), names.Library(parser.load_grammar(GRAMMAR))
        self.assertEqual(list(a.modules), list(b.modules))
        for k in a.modules:
            self.assertIs(a.modules[k], b.modules[k])
        self.assertIsNot(a.modules, b.modules)
        self.assertIsNot(a.test_modules, b.test_modules)
        self.assertIs(a.prelude, a.modules["fortis.prelude"])
        a.modules["extra"] = a.modules["fortis.prelude"]
        a.test_modules.add("extra")
        self.assertNotIn("extra", b.modules)
        self.assertNotIn("extra", names.Library(self.rec).modules)
        self.assertEqual(names.Library(self.rec).test_modules, set())

    def test_a_shared_module_is_the_module_a_fresh_build_gives(self):
        shared = names.Library(self.rec).modules
        fresh = fresh_modules(self.rec)
        self.assertEqual(list(shared), list(fresh))
        for k in fresh:
            self.assertEqual(names.module_print(shared[k]), names.module_print(fresh[k]), k)
            self.assertEqual((shared[k].path, shared[k].package), (fresh[k].path, fresh[k].package))

    def test_a_changed_source_is_another_module(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "m.ft")
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("export class A {}\n")
            first = names.shared_module(path, self.rec)
            self.assertIs(first, names.shared_module(path, self.rec))
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("export class B {}\n")
            second = names.shared_module(path, self.rec)
            self.assertIsNot(first, second)
            self.assertEqual(sorted(second.decls), ["B"])
            self.assertIsNot(names.shared_module(path, self.rec, package="other"), second)

    def test_a_stand_in_grammar_shares_nothing(self):
        class StandIn:
            def __init__(self, rec):
                self.rec = rec

            def parse(self, toks, start):
                return self.rec.parse(toks, start)
        stand_in = StandIn(self.rec)
        a, b = names.Library(stand_in), names.Library(stand_in)
        self.assertIsNot(a.modules["fortis.prelude"], b.modules["fortis.prelude"])

    def test_checking_programs_leaves_the_shared_modules_unchanged(self):
        lib = names.Library(self.rec)
        before = {k: names.module_print(m) for k, m in lib.modules.items()}
        programs = sorted((ROOT / "conformance" / "programs").glob("*.ft"))[::400] + sorted((ROOT / "examples").glob("0[1-5]_*.ft"))
        for path in programs:
            src = path.read_text(encoding="utf-8")
            try:
                names.with_import_lints(False, lambda: check.check_source(lib, src, str(path.relative_to(ROOT))))
            except Exception:  # noqa: BLE001  (a program the reference refuses still reads the library)
                pass
        self.assertEqual({k: names.module_print(m) for k, m in lib.modules.items()}, before)

    def test_verification_refuses_a_module_a_reader_changed(self):
        lib = names.Library(self.rec)
        node = lib.modules["fortis.money"].tree
        saved = os.environ.get(names.LIBRARY_VERIFY_ENV)
        node[1].append(("changed", []))
        try:
            os.environ[names.LIBRARY_VERIFY_ENV] = "1"
            with self.assertRaises(AssertionError):
                names.Library(self.rec)
        finally:
            node[1].pop()
            if saved is None:
                os.environ.pop(names.LIBRARY_VERIFY_ENV, None)
            else:
                os.environ[names.LIBRARY_VERIFY_ENV] = saved
        os.environ[names.LIBRARY_VERIFY_ENV] = "1"
        try:
            names.Library(self.rec)                     # unchanged again: verified and shared
        finally:
            if saved is None:
                os.environ.pop(names.LIBRARY_VERIFY_ENV, None)
            else:
                os.environ[names.LIBRARY_VERIFY_ENV] = saved


if __name__ == "__main__":
    unittest.main()
