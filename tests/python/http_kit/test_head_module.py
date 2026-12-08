"""Platform 2.3, LR 14 (v0.3 R13; D-1057): the module whose `application` head the interpreter's host serves. A test
under a package's `tests/` starts the application the entry module declares, so the host finds the head in the
package's module whose `state:` names the type of the state `start` was given, not in the test's own module."""
import unittest
from types import SimpleNamespace

from support import forall
from lexer import lex
from conformance.generated.fortis_parser import FortisParser
from interpreter.http_host import head_module
from interpreter.link import Link, LinkedModule
from interpreter.values import ClassInfo, Instance


def tree(src):
    return FortisParser(lex(src)).parse("module")


def application(name, state):
    return (f"import fortis.http.server {{ operations }}\nexport class {state} {{\n  count: Int\n}}\n"
            f"application {name} {{\n  state: {state}\n  routes: [operations]\n}}\n")


TEST = 'import fortis.host { Network }\ntest "starts" (network: Network) {\n}\n'


def interpreter(running, modules, colliding=()):
    link = Link()
    link.colliding = set(colliding)
    for key, src in modules.items():
        link.modules[key] = LinkedModule(key, key + ".ft", tree(src), None)
    return SimpleNamespace(module=link.modules[running].tree, link=link)


def state(cls):
    return Instance(ClassInfo(cls, {}, {}, {}), {})


class HeadModule(unittest.TestCase):
    def test_the_running_module_with_a_head_serves_its_own(self):
        it = interpreter("app.main", {"app.main": application("Shop", "Shelf")})
        self.assertIs(head_module(it, state("Shelf")), it.module)

    def test_a_test_module_starts_the_head_of_the_entry_module(self):
        it = interpreter("app.tests.service", {"app.main": application("Shop", "Shelf"), "app.tests.service": TEST})
        self.assertIs(head_module(it, state("Shelf")), it.link.modules["app.main"].tree)

    def test_of_two_heads_the_one_naming_the_state_type_is_served(self):
        modules = {"app.one": application("One", "Left"), "app.two": application("Two", "Right"), "app.tests.t": TEST}
        it = interpreter("app.tests.t", modules)
        self.assertIs(head_module(it, state("Right")), it.link.modules["app.two"].tree)
        self.assertIs(head_module(it, state("Left")), it.link.modules["app.one"].tree)

    def test_a_colliding_state_name_is_matched_by_its_program_key(self):
        modules = {"app.one": application("One", "Book"), "app.two": application("Two", "Book"), "app.tests.t": TEST}
        it = interpreter("app.tests.t", modules, colliding={"Book"})
        self.assertIs(head_module(it, state("Book@app.two")), it.link.modules["app.two"].tree)

    @forall(lambda r: r.randrange(1, 6), cases=10)
    def test_the_head_is_found_among_any_number_of_modules_without_one(self, extra):
        modules = {f"app.m{i}": TEST for i in range(extra)}
        modules["app.main"] = application("Shop", "Shelf")
        it = interpreter("app.m0", modules)
        self.assertIs(head_module(it, state("Shelf")), it.link.modules["app.main"].tree)

    def test_without_a_link_the_running_module_is_kept(self):
        it = SimpleNamespace(module=tree(TEST), link=None)
        self.assertIs(head_module(it, state("Shelf")), it.module)


if __name__ == "__main__":
    unittest.main()
