"""v0.9 R5, R6: the review section of conformance/tools/view_check.py, the independent oracle the `review` gate step
compares `fortisc review` and `fortisc view --review` with."""
import difflib
import os
import unittest
from subprocess import CompletedProcess
from unittest.mock import patch

from support import forall
import view_check as v

REC = v.parser.load_grammar(os.path.join(v.ROOT, "reference", "grammar", "fortis.ebnf"))


def markers(src):
    tree, shift = v.parse(REC, src)
    return sorted(v.marker_oracle(tree, shift))


def record(group, decl):
    return {"kind": "guarantee", "group": group, "declaration": decl}


def edits(rng):
    """Two short texts over a small alphabet of lines, the last line sometimes without its line feed."""
    words = ["a\n", "b\n", "c\n", "d\n", "e"]
    side = lambda: "".join(rng.choice(words) for _ in range(rng.randrange(9)))
    return side(), side()


class Markers(unittest.TestCase):
    def test_each_marker_position_has_its_class(self):
        src = ("func f(xs: editable List[Int], ys: owned List[Int]) {\n  let a = copy ys\n  let b = alias a\n"
               "  give(move b)\n  for x in move xs { use(x) }\n}\n")
        self.assertEqual(markers(src), [(1, 12, 8, "exceptional"), (2, 11, 4, "routine"), (3, 11, 5, "routine"),
                                        (4, 8, 4, "routine"), (5, 12, 4, "routine")])

    def test_member_names_and_the_cleanup_form_are_not_markers(self):
        self.assertEqual(markers("func f(xs: List[Int]) {\n  let c = xs.copy()\n}\n"), [])
        cleanup = "class Res {\n  cleanup(editable self) {\n    let n = copy self.name\n  }\n}\n"
        self.assertEqual(markers(cleanup), [(3, 13, 4, "routine")])

    def test_editable_self_and_a_fragment_keep_their_columns(self):
        self.assertEqual(markers("class A {\n  func f(editable self) { }\n}\n"), [(2, 10, 8, "exceptional")])
        self.assertEqual(markers("let a = move b\n"), [(1, 9, 4, "routine")])


class Hunks(unittest.TestCase):
    VIEW = ("a.f   x.ft:3   exported, breaking\n  effects  + io\n\n1 changed, 1 breaking: effects 1\n\n"
            "x.ft\n@@ -1,2 +1,2 @@\n a\n-b\n+c\n\\ No newline at end of file\n")

    def test_the_view_splits_into_guarantees_and_files(self):
        head, files = v.parse_view(self.VIEW)
        self.assertEqual(head, ["a.f   x.ft:3   exported, breaking", "  effects  + io", "1 changed, 1 breaking: effects 1"])
        self.assertEqual(files, {"x.ft": [(1, 2, 1, 2, [(" ", "a", True), ("-", "b", True), ("+", "c", False)])]})

    def test_hunks_rebuild_the_new_version_and_refuse_a_wrong_one(self):
        _, files = v.parse_view(self.VIEW)
        self.assertEqual(v.apply_hunks(v.split_lines("a\nb\n"), files["x.ft"]), v.split_lines("a\nc"))
        self.assertIsNone(v.apply_hunks(v.split_lines("a\nz\n"), files["x.ft"]))

    def test_a_pure_insertion_starts_after_the_line_it_follows(self):
        hunk = [(3, 0, 4, 1, [("+", "d", True)])]
        self.assertEqual(v.apply_hunks(v.split_lines("a\nb\nc\n"), hunk), v.split_lines("a\nb\nc\nd\n"))

    @forall(edits, cases=150, seed=1204)
    def test_lcs_agrees_with_difflib_on_what_two_texts_share(self, pair):
        a, b = (v.split_lines(t) for t in pair)
        n = v.lcs_length(a, b)
        self.assertLessEqual(sum(m.size for m in difflib.SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks()), n)
        self.assertEqual(v.lcs_length(a, a), len(a))


class Order(unittest.TestCase):
    def test_a_declaration_leads_with_its_first_group(self):
        records = [record("effects", "a"), record("claims", "b"), record("authority", "b"), record("api", "c"),
                   {"kind": "diff-summary"}]
        self.assertEqual(v.guarantee_order(records), [("b", ["authority", "claims"]), ("a", ["effects"]), ("c", ["api"])])

    def test_the_rendered_order_reads_declarations_and_their_rows(self):
        head = ["b   x.ft:1   exported", "  authority  + Console", "  claims     - pure", "a   x.ft:9",
                "  effects    + io", "               console.print()   9:3", "2 changed, 1 breaking: authority 1"]
        self.assertEqual(v.rendered_order(head), [("b", ["authority", "claims"]), ("a", ["effects"])])
        self.assertEqual(v.rendered_order(["no guarantee changes"]), [])


class Step(unittest.TestCase):
    def test_both_tiers_run_the_review_section(self):
        import gate
        for tier in ("quick", "full"):
            step = next(s for s in gate.tier_steps(tier) if s[0] == "review")
            self.assertEqual(step[1], "python3 -I conformance/tools/view_check.py --review --json")


class Cases(unittest.TestCase):
    def test_a_package_case_compares_directories_and_any_other_its_single_file(self):
        self.assertEqual(v.case_args(os.path.join(v.REVIEW, "shop")), ["old", "new"])
        self.assertEqual(v.case_args(os.path.join(v.REVIEW, "line-price")), ["old/prices.ft", "new/prices.ft"])

    def test_the_changed_files_are_found_on_each_side(self):
        self.assertEqual(v.differing(os.path.join(v.REVIEW, "shop"), ["old", "new"]),
                         {"project.yaml", "src/adapters.ft", "src/audit.ft", "src/domain.ft", "src/legacy.ft", "src/main.ft"})
        self.assertEqual(v.differing(os.path.join(v.REVIEW, "quiet"), ["old/notes.ft", "new/notes.ft"]), {"notes.ft"})

    def test_the_live_diff_is_skipped_until_it_is_built_and_compared_after(self):
        stub = CompletedProcess([], 2, "", "fortisc diff: not built yet\n")
        with patch.object(v, "run_in", return_value=stub):
            self.assertIsNone(v.live_diff(os.path.join(v.REVIEW, "line-price"), "unused"))
        refused = CompletedProcess([], 1, '{"code": "E-SYN-000"}\n', "")
        with patch.object(v, "run_in", return_value=refused):
            self.assertEqual(v.live_diff(os.path.join(v.REVIEW, "line-price"), "unused"), {"same_records": True})
        differs = [CompletedProcess([], 1, "a\n", ""), CompletedProcess([], 1, "b\n", "")]
        with patch.object(v, "run_in", side_effect=differs):
            self.assertEqual(v.live_diff(os.path.join(v.REVIEW, "line-price"), "unused"), {"same_records": False})


if __name__ == "__main__":
    unittest.main()
