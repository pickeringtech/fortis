"""LR 6.9 (X-1173, D-1643): the variant map literal's completeness, keys and values, through the shared table."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source


def check(test, data, expect):
    records = check_source(LIB, data["source"], "variant_maps.ft")
    test.assertEqual(records, expect["records"])
    test.assertEqual(sorted({r["code"] for r in records}), expect["codes"])


class VariantMaps(unittest.TestCase):
    pass


table_tests(VariantMaps, "types/v08o_variant_maps.json", check)
