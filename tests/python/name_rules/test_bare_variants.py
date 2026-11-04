"""LR 9.7, D-905: a compared bare variant takes its enum from the other operand, and uses the import that binds it;
D-928: the ambiguity correction names the import an unreached enum needs."""
import copy
import unittest
from unittest.mock import patch
from support import table_tests
from diagnostic_records.test_test_modules import REC, check
import names


class BareVariants(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.library = names.Library(REC)

    def setUp(self):
        def library(rec):
            result = copy.copy(self.library)
            result.modules = dict(self.library.modules)
            result.test_modules = set()
            return result
        self.enterContext(patch("names.Library", side_effect=library))


table_tests(BareVariants, "names/bare_variants.json", check)
