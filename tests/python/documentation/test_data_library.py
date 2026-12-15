"""The public data-kit reference comes from declarations, including their effects."""
import os
import support
import unittest
import libref


# libref.model() reads `fortisc view`: a clean checkout runs the unit step before any build (D-1778)
@unittest.skipUnless(os.path.isfile(libref.FORTISC), 'the production compiler has not been built')
class DataLibrary(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.modules = {module: (module, about, cite, types, free)
                       for module, about, cite, types, free in libref.model()}

    def test_public_types_and_private_statement_boundary(self):
        self.assertIn("data", list(self.modules))
        self.assertIn("data.sqlite", list(self.modules))
        data = self.modules["data"]
        self.assertEqual({t["decl"]["name"] for t in data[3]},
                         {"Connection", "Database", "Db", "Tx", "Busy", "Conflict", "BadRow", "Unavailable", "MigrationMismatch",
                          "Query", "Change", "ChangeReturning", "RawQuery", "RawChange"})
        self.assertEqual(data[4], [])  # execute/query are not an application API
        for render in (libref.agent_page, libref.guide_page):
            page = render([data, self.modules["data.sqlite"]])
            for name in ("Database", "Db", "Tx", "Busy", "Conflict", "BadRow", "Unavailable", "MigrationMismatch", "Sqlite"):
                self.assertIn(name, page)
            self.assertNotIn("func execute", page)
            self.assertNotIn("func query", page)

    def test_synchronous_authority_effects_and_consuming_receivers(self):
        self.assertIn("data", list(self.modules))
        self.assertIn("data.sqlite", list(self.modules))
        members = {(module, t["decl"]["name"], d["name"]): d
                   for module in ("data", "data.sqlite")
                   for t in self.modules[module][3] for d in t["members"]}
        for owner, name, fallible, alloc in (
                ("Database", "migrate", True, True), ("Database", "connect", True, True), ("Database", "reachable", False, True),
                ("Db", "transaction", True, True), ("Tx", "commit", True, True),
                ("Tx", "rollback", False, True), ("Tx", "abandon", False, True),
                ("Sqlite", "open", True, True)):
            with self.subTest(owner=owner, name=name):
                module = "data.sqlite" if owner == "Sqlite" else "data"
                d = members[module, owner, name]
                self.assertEqual(set(d["_effects"]), {"io", "block"}
                                 | ({"fail"} if fallible else set())
                                 | ({"alloc"} if alloc else set()))
                if owner == "Tx":
                    self.assertIn("(owned self)", d["head"])
