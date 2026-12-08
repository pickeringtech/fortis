"""v0.9 R3: conformance/tools/diff_check.py's own functions. `render` is the reference's rendering of the guarantee
records, which the check compares with `fortisc diff --format text` (fortis_types::diff::text, tested in
fortis-types); the corpus walk finds each version, and the kinds the corpus must cover are R3's groups."""
import unittest

import support
import diff_check

GUARANTEE = {"kind": "guarantee", "group": "claims", "change": "removed", "declaration": "prices.linePrice",
             "file": "new/prices.ft", "line": 8, "column": 12, "before": ["pure", "try"], "after": ["try"],
             "exported": True, "compatibility": "breaking",
             "explain": [{"file": "new/prices.ft", "line": 8, "column": 12, "reason": "the head no longer says `pure`"}]}


class Render(unittest.TestCase):
    def test_a_guarantee_record_and_its_reasons(self):
        self.assertEqual(diff_check.render([GUARANTEE]),
                         "new/prices.ft:8:12: claims removed: prices.linePrice: {pure, try} -> {try} (breaking, exported)\n"
                         "  new/prices.ft:8:12: the head no longer says `pure`\n")

    def test_a_private_declaration_says_nothing_of_export(self):
        record = dict(GUARANTEE, exported=False, compatibility="none", explain=[])
        self.assertTrue(diff_check.render([record]).endswith("(none)\n"))

    def test_the_summary_names_groups_in_order(self):
        summary = {"kind": "diff-summary", "old": "a", "new": "b", "changed": 2, "breaking": 1,
                   "groups": {"api": 1, "authority": 2}}
        self.assertEqual(diff_check.render([summary]), "diff a b: 2 declarations changed, 1 breaking; authority 2, api 1\n")
        one = dict(summary, changed=1, groups={"claims": 1})
        self.assertEqual(diff_check.render([one]), "diff a b: 1 declaration changed, 1 breaking; claims 1\n")
        none = dict(summary, changed=0, breaking=0, groups={})
        self.assertEqual(diff_check.render([none]), "diff a b: no guarantee changed\n")


class Summary(unittest.TestCase):
    SUMMARY = {"kind": "diff-summary", "old": "a", "new": "b", "changed": 1, "breaking": 1, "groups": {"claims": 1}}

    def test_a_summary_that_agrees_with_its_records(self):
        self.assertEqual(diff_check.summary_problems([GUARANTEE, self.SUMMARY]), [])
        self.assertEqual(diff_check.summary_problems([dict(self.SUMMARY, changed=0, breaking=0, groups={})]), [])

    def test_a_summary_that_disagrees(self):
        self.assertTrue(diff_check.summary_problems([GUARANTEE, dict(self.SUMMARY, groups={"claims": 1, "speed": 0})]))
        self.assertTrue(diff_check.summary_problems([GUARANTEE, dict(self.SUMMARY, breaking=0)]))
        self.assertTrue(diff_check.summary_problems([GUARANTEE, dict(self.SUMMARY, changed=2)]))
        self.assertTrue(diff_check.summary_problems([self.SUMMARY, GUARANTEE]))
        api = dict(GUARANTEE, group="api")
        both = dict(self.SUMMARY, groups={"claims": 1, "api": 1})
        self.assertEqual(diff_check.summary_problems([GUARANTEE, api, both]), [])
        self.assertTrue(diff_check.summary_problems([api, GUARANTEE, both]), "group order")


class Corpus(unittest.TestCase):
    def test_a_version_is_a_package_or_one_module(self):
        case = support.ROOT / "conformance" / "diff" / "line-price"
        self.assertEqual(diff_check.side(case, "old").name, "prices.ft")
        package = support.ROOT / "conformance" / "diff" / "architecture"
        self.assertEqual(diff_check.side(package, "new").name, "new")

    def test_kinds_and_explain(self):
        kinds, compat = diff_check.kinds([GUARANTEE, {"kind": "diff-summary"}])
        self.assertEqual((kinds, compat), ({("claims", "removed")}, {"breaking"}))
        self.assertEqual(diff_check.without_explain([GUARANTEE])[0].keys(), set(GUARANTEE) - {"explain"})

    def test_every_kind_is_a_group_and_change_of_the_schema(self):
        schema = diff_check.diagnostics.REVIEW_SCHEMA["allOf"][0]["then"]["properties"]
        for group, change in diff_check.KINDS:
            self.assertIn(group, schema["group"]["enum"])
            self.assertIn(change, schema["change"]["enum"])
        self.assertEqual({g for g, _ in diff_check.KINDS}, set(diff_check.GROUPS))
        self.assertEqual(diff_check.COMPATIBILITIES, set(schema["compatibility"]["enum"]))


class FileComparison(unittest.TestCase):
    """X-1292: a package case's module files are compared with the package; each record belongs to its declaration's
    module, which is its place's module unless a mixin of another module placed it."""

    def record(self, declaration, file, group='api'):
        return dict(GUARANTEE, declaration=declaration, file=file, group=group)

    def test_a_record_belongs_to_the_module_of_its_place(self):
        self.assertEqual(diff_check.module_of(self.record('orders.place', 'c/new/src/orders.ft')), 'orders')
        self.assertEqual(diff_check.module_of(self.record('shop.orders.Box.f', 'c/new/src/shop/orders.ft')), 'shop.orders')
        # an architecture record's declaration is its module
        self.assertEqual(diff_check.module_of(self.record('shop.pricing', 'c/new/src/shop/pricing.ft', 'architecture')), 'shop.pricing')

    def test_a_mixins_method_belongs_to_the_class_that_applies_it(self):
        self.assertEqual(diff_check.module_of(self.record('box.Box.size', 'c/new/src/named.ft')), 'box')
        self.assertEqual(diff_check.module_of(self.record('a.b.Box.size', 'c/new/src/named.ft')), 'a.b')
        self.assertEqual(diff_check.module_of(self.record('a.b.f', 'c/new/src/named.ft')), 'a.b')

    def test_every_package_case_is_compared_file_by_file(self):
        cases = [c for c in sorted(diff_check.Path(diff_check.CORPUS).iterdir())
                 if (c / 'old' / 'project.yaml').exists() and (c / 'new' / 'project.yaml').exists()]
        self.assertIn('mixin-methods', [c.name for c in cases])
        self.assertIn('version-bump', [c.name for c in cases])


if __name__ == "__main__":
    unittest.main()
