import support
import importlib.util
import unittest
from unittest.mock import patch
from pathlib import Path

path = support.ROOT / "docs/delivery/tools/limitations.py"
if not path.exists():
    raise unittest.SkipTest("maintainers' limitation generator is absent from the public tree")
spec = importlib.util.spec_from_file_location("mopup_limitations", path)
limitations = importlib.util.module_from_spec(spec)
spec.loader.exec_module(limitations)


class StreamHLimitations(unittest.TestCase):
    def test_fixed_records_are_absent_from_current_limitations(self):
        defects, entries, duplicates = limitations.load()
        for defect in ('D-51.5', 'D-54.6', 'D-285', 'D-640'):
            with self.subTest(defect=defect):
                self.assertTrue(limitations.is_fixed(defect, defects, duplicates))
                self.assertNotIn(defect, {row[1] for row in limitations.ROWS})

class Limitations(unittest.TestCase):
    def test_checkpoint_gap_is_listed_for_later_with_its_record(self):
        # D-863 belongs to v0.7, outside the page's scope, so only the release's own list can name it.
        defects, _entries, _duplicates = limitations.load()
        self.assertEqual(defects["D-863"]["release"], "v0.7")
        rows = [row for row in limitations.RELEASE_LIMITS if row[2] == "D-863"]
        self.assertEqual(len(rows), 1)
        self.assertIn("checkpoint()", rows[0][0])
        self.assertIn("v0.7", rows[0][0])

    def test_pool_launch_gap_is_listed_for_later_with_its_record(self):
        # D-886 belongs to v0.7, like D-863; its row names no diagnostic code, which cite_check would reject.
        defects, _entries, _duplicates = limitations.load()
        self.assertEqual((defects["D-886"]["release"], defects["D-886"]["status"]), ("v0.7", "open"))
        rows = [row for row in limitations.RELEASE_LIMITS if row[2] == "D-886"]
        self.assertEqual(len(rows), 1)
        self.assertFalse(limitations.CODE.search(rows[0][0] + rows[0][1]))

    def test_reassigned_open_defect_stays_on_the_affected_release_page(self):
        record = {"release": "v1.0", "recorded_release": "v0.1", "status": "open",
                  "summary": "Removal is linear.", "workaround": "Batch removals."}
        self.assertEqual(limitations.extra_rows({"D-999": record}, {}, {}, set()),
                         [("checker", "D-999", "Removal is linear.", "Batch removals.")])
        record["status"] = "fixed"
        self.assertEqual(limitations.extra_rows({"D-999": record}, {}, {}, set()), [])

    def test_open_release_defect_keeps_its_workaround(self):
        defects = {"D-999": {"release": "v0.1", "status": "open", "kind": "other", "summary": "A valid call is rejected.", "workaround": "Use a loop."}}
        self.assertEqual(limitations.extra_rows(defects, {}, {}, set()), [("checker", "D-999", "A valid call is rejected.", "Use a loop.")])

    def test_fixed_defect_and_future_release_are_not_listed(self):
        defects = {"D-998": {"release": "v0.1", "status": "fixed", "kind": "other"}, "D-999": {"release": "v0.4", "status": "open", "kind": "other"}}
        self.assertEqual(limitations.extra_rows(defects, {}, {}, set()), [])

    def test_triage_subentry_uses_parent_workaround(self):
        defects = {"D-999": {"status": "open", "kind": "other", "workaround": "Bind the value first."}}
        entries = {"D-999.1": {"release": "v0.1", "summary": "A nested value is rejected."}}
        self.assertEqual(limitations.extra_rows(defects, entries, {}, set())[0][3], "Bind the value first.")


class CarriedLimitations(unittest.TestCase):
    def test_previous_release_disagreement_requires_a_row(self):
        defects = {"D-750": {"status": "open", "kind": "backends disagree", "carried_from": "v0.0.2"}}
        with patch.object(limitations, "CARRIED", []):
            self.assertEqual(len(limitations.carried_problems(defects)), 1)
        with patch.object(limitations, "CARRIED", [("D-750", "failure", "workaround")]):
            self.assertEqual(limitations.carried_problems(defects), [])

    def test_fixed_defect_cannot_remain_carried(self):
        defects = {"D-750": {"status": "fixed", "kind": "backends disagree", "carried_from": "v0.0.2"}}
        with patch.object(limitations, "CARRIED", [("D-750", "failure", "workaround")]):
            self.assertEqual(len(limitations.carried_problems(defects)), 1)

    def test_existing_summary_marker_still_requires_a_row(self):
        defects = {"old": {"status": "open", "kind": "wrong-result", "summary": "Pre-existing since v0.0.1"}}
        with patch.object(limitations, "CARRIED", []):
            self.assertEqual(len(limitations.carried_problems(defects)), 1)


class ReleasePreparation(unittest.TestCase):
    def test_native_refusal_is_placed_with_backend_limitations(self):
        self.assertEqual(limitations.section_for("D-831", {"D-831": {"kind": "native-refusal"}}), "backend")

    def test_pending_release_work_is_separate_from_accepted_limitations(self):
        defects = {
            "D-847": {"release": "v0.2", "status": "open", "kind": "soundness", "summary": "Output can block."},
            "D-771": {"release": "v0.2", "status": "open", "kind": "soundness", "summary": "Cleanup trace needs review."},
            "D-848": {"release": "v0.2", "status": "fixed", "kind": "soundness"},
            "D-850": {"release": "v0.2", "status": "open", "kind": "other", "release_blocking": True, "summary": "Pending review."},
            "D-999": {"release": "v0.7", "status": "open", "kind": "soundness"},
            "D-821": {"release": "v0.2", "status": "open", "kind": "formatter-context", "summary": "Keep the entry."},
        }
        pending = limitations.pending_rows(defects)
        self.assertEqual({r[1] for r in pending}, {"D-771", "D-847", "D-850"})
        rows = limitations.extra_rows(defects, {}, {}, set())
        self.assertEqual({r[1] for r in rows}, {"D-821"})
        human, agent, unknown = limitations.pages(rows, pending)
        self.assertEqual(unknown, [])
        for page in (human, agent):
            before, after = page.split("## Release work still open", 1)
            pending_text, limitations_text = after.split("## Valid programs", 1)
            self.assertIn("| D-847 |", pending_text)
            self.assertNotIn("| D-847 |", limitations_text)
            self.assertIn("| D-821 |", limitations_text)
            self.assertIn("must be resolved", pending_text)

    def test_empty_pending_section_does_not_claim_an_unfinished_release(self):
        human, agent, _ = limitations.pages([])
        for page in (human, agent):
            self.assertNotIn("## Release work still open", page)
