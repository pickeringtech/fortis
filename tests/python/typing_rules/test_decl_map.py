"""A table's declarations are a DeclMap (checker/decls.py; D-2237): every change to the map is counted, its index by
each declaration's own name is rebuilt after any change, and the searches that read the index find exactly the
declaration the scan of every table in order found."""
import copy
import unittest

from support import ROOT, forall
from checker.decls import Decl, DeclChecker, DeclMap, Session, Table
import names
import parser

NAMES = ["Item", "Order", "Money", "Host", "Clock"]
KINDS = ["class", "enum", "type", "func", "interface", "unknown"]
MODULES = ["shop.items", "fortis.host", "fortis.prelude", "main"]


def decl(rng):
    module = rng.choice(MODULES)
    return Decl(rng.choice(KINDS), rng.choice(NAMES), True, module, rng.choice(["", "shop@1.0.0", "fortis"]))


def tables(rng):
    """Several tables, each filled and changed through every way a dict changes."""
    out = []
    for _ in range(rng.randint(0, 4)):
        t = Table()
        for _ in range(rng.randint(0, 12)):
            op = rng.randrange(7)
            key = rng.choice(NAMES + [a + "." + n for a in ("host", "items") for n in NAMES])
            if op == 0 and t.decls:
                del t.decls[rng.choice(list(t.decls))]
            elif op == 1:
                t.decls.setdefault(key, decl(rng))
            elif op == 2:
                t.decls.update({key: decl(rng)})
            elif op == 3 and t.decls:
                t.decls.pop(rng.choice(list(t.decls)))
            elif op == 4:
                t.decls |= {key: decl(rng)}
            else:
                t.decls[key] = decl(rng)
            if rng.random() < 0.3:
                t.decls.by_name()                         # an index built part way, then outdated
        out.append(t)
    return out


def scan(tabs, name, package):
    for sub in tabs:
        for x in sub.decls.values():
            if x.name == name and x.type_identity == package and x.kind in DeclChecker._TYPE_KINDS:
                return x
    return None


class DeclMapIndex(unittest.TestCase):
    @forall(tables, cases=300, seed=2237)
    def test_the_loaded_search_finds_what_the_scan_found(self, tabs):
        dc = DeclChecker.__new__(DeclChecker)
        dc.session = Session()
        for i, t in enumerate(tabs):
            dc.session.loaded[(i, f"m{i}")] = t
        for t in tabs:
            index = t.decls.by_name()
            self.assertEqual({n: [x for x in t.decls.values() if x.name == n] for n in {x.name for x in t.decls.values()}},
                             {n: [x for _, x in entries] for n, entries in index.items()})
        for name in NAMES:
            for package in ("", "shop@1.0.0/shop.items", "fortis", "<single>/main"):
                self.assertIs(dc.decl_from_loaded(name, package), scan(tabs, name, package))

    def test_every_change_is_counted(self):
        m = DeclMap()
        d = Decl("class", "Item", True, "main")
        steps = [lambda: m.__setitem__("Item", d), lambda: m.setdefault("Other", d), lambda: m.update(x=d),
                 lambda: m.__ior__({"y": d}), lambda: m.pop("x"), lambda: m.popitem(), lambda: m.__delitem__("Item"),
                 lambda: m.clear()]
        for step in steps:
            before = m.changes
            step()
            self.assertEqual(m.changes, before + 1)

    def test_a_copy_is_a_map_with_its_own_count(self):
        m = DeclMap({"Item": Decl("class", "Item", True, "main")})
        m.by_name()
        for c in (copy.copy(m), copy.deepcopy(m), DeclMap(dict(m))):
            self.assertIs(type(c), DeclMap)
            c["Order"] = Decl("class", "Order", True, "main")
            self.assertIn("Order", c.by_name())
            self.assertNotIn("Order", m.by_name())

    def test_a_plain_dict_table_is_scanned(self):
        t = Table()
        t.decls = {"Item": Decl("class", "Item", True, "shop.items", "shop@1.0.0")}
        dc = DeclChecker.__new__(DeclChecker)
        dc.session = Session()
        dc.session.loaded[(0, "shop.items")] = t
        self.assertIs(dc.decl_from_loaded("Item", "shop@1.0.0/shop.items"), t.decls["Item"])

    def test_a_checked_package_reads_alike(self):
        from checker import check
        import resolve
        rec = parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf"))
        ps = resolve.PackageSet(str(ROOT / "examples" / "apps" / "orders"), str(ROOT / "examples" / "apps"), rec)
        self.assertEqual([r for r in check.check_package(ps) if r.get("severity") == "error"], [])
        self.assertIsInstance(names.Library(rec).modules, dict)


if __name__ == "__main__":
    unittest.main()
