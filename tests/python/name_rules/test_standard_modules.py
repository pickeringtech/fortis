"""LR 4.3 (D-1055): the modules a package may import after `fortis.`: the core modules and the kits' signature
modules, as a one-module program may. fortis-names' tests/standard_modules.rs reads the same table."""
import unittest

from support import table_tests
import resolve


def check(test, path, expect):
    test.assertEqual(resolve.is_standard_module(path), expect)


class StandardModules(unittest.TestCase):
    def test_core_modules_come_first_in_their_order(self):
        self.assertEqual(resolve.standard_modules()[:len(resolve.CORE_MODULES)], resolve.CORE_MODULES)

    def test_every_kit_signature_module_is_listed_once(self):
        listed = resolve.standard_modules()
        self.assertEqual(len(listed), len(set(listed)))
        self.assertIn("http.server", listed)
        self.assertIn("runtime", listed)


table_tests(StandardModules, 'names/standard_modules.json', check)
