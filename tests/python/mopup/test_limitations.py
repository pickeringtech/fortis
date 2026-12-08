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
        for defect in ('D-51.5', 'D-54.6', 'D-285', 'D-640', 'D-59.3', 'D-58.3', 'D-184', 'D-864', 'D-1138'):
            with self.subTest(defect=defect):
                self.assertTrue(limitations.is_fixed(defect, defects, duplicates))
                self.assertNotIn(defect, {row[1] for row in limitations.ROWS})

class Limitations(unittest.TestCase):
    def test_checkpoint_gap_is_fixed_in_v07(self):
        defects, _entries, _duplicates = limitations.load()
        record = defects["D-863"]
        self.assertEqual((record["release"], record["status"]), ("v0.7", "fixed"))
        self.assertNotIn("D-863", {row[2] for row in limitations.RELEASE_LIMITS})
        self.assertTrue(record["fix"])
        self.assertTrue(all((support.ROOT / path).is_file() for path in record["fixtures"]))

    def test_pool_launch_gap_is_fixed_in_v07(self):
        defects, _entries, _duplicates = limitations.load()
        record = defects["D-886"]
        self.assertEqual((record["release"], record["status"]), ("v0.7", "fixed"))
        self.assertNotIn("D-886", {row[2] for row in limitations.RELEASE_LIMITS})
        self.assertTrue(record["fix"])
        self.assertTrue(all((support.ROOT / path).is_file() for path in record["fixtures"]))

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
        future = "v9.9"  # after every release in SCOPE, whichever release is current
        self.assertNotIn(future, limitations.SCOPE)
        defects = {"D-998": {"release": "v0.1", "status": "fixed", "kind": "other"}, "D-999": {"release": future, "status": "open", "kind": "other"}}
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
            "D-999": {"release": "v9.9", "status": "open", "kind": "soundness"},
            "D-821": {"release": "v0.2", "status": "open", "kind": "formatter-context", "summary": "Keep the entry."},
        }
        self.assertNotIn("v9.9", limitations.SCOPE)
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

    def test_pending_rows_print_the_workaround_and_what_remains(self):
        # D-1927: the record's workaround, with `remaining` beside it; the fallback only when it gives neither
        defects = {
            "D-1": {"release": "v0.9", "status": "open", "kind": "soundness", "summary": "One.", "workaround": "Write it so."},
            "D-2": {"release": "v0.9", "status": "open", "kind": "soundness", "summary": "Two.", "workaround": "Write it so.", "remaining": "the VM's half."},
            "D-3": {"release": "v0.9", "status": "open", "kind": "soundness", "summary": "Three.", "remaining": "the VM's half."},
            "D-4": {"release": "v0.9", "status": "open", "kind": "soundness", "summary": "Four."},
        }
        notes = {r[1]: r[3] for r in limitations.pending_rows(defects)}
        self.assertEqual(notes, {
            "D-1": "Write it so.",
            "D-2": "Write it so. Remaining: the VM's half.",
            "D-3": "Remaining: the VM's half.",
            "D-4": limitations.PENDING_FALLBACK,
        })
        human, _agent, _ = limitations.pages([], limitations.pending_rows(defects))
        self.assertIn(" | Write it so. Remaining: the VM's half. |", human)

    def test_empty_pending_section_does_not_claim_an_unfinished_release(self):
        human, agent, _ = limitations.pages([])
        for page in (human, agent):
            self.assertNotIn("## Release work still open", page)

class ReviewLimitations(unittest.TestCase):
    def test_codes_and_rules_survive_sanitising(self):
        text = 'A mistyped aspect argument is E-TYP-040, not E-TYP-150 (LANG-11-04).'
        self.assertEqual(limitations.sanitize(text), text)

    def test_defect_release_takes_precedence_over_old_triage(self):
        # a defect assigned to a release after the page's (v1.1 is beyond SCOPE, which ends at v1.0.1) is not listed,
        # whatever triage said
        defects = {'D-57.9': {'status': 'open', 'release': 'v1.1'}}
        entries = {'D-57.9': {'release': 'v0.6', 'summary': 'Old triage'}}
        self.assertEqual(limitations.extra_rows(defects, entries, {}, set()), [])

    def test_preserved_codes_get_their_specification_citation(self):
        self.assertIn('LR ', limitations.rule_citations('E-TYP-040 and LANG-04-03'))
        self.assertEqual(limitations.rule_citations('plain text'), '')


class RoundTwoLimitations(unittest.TestCase):
    def test_ambiguous_code_does_not_guess_a_section(self):
        self.assertEqual(limitations.rule_citations('E-NAM-001'), '')

    def test_pages_preserve_record_codes_and_rule_sections(self):
        defects, entries, dup = limitations.load()
        _, human, agent = limitations.assemble(defects, entries, dup)
        for page in (human, agent):
            rows = {line.split('|')[1].strip(): line for line in page.splitlines() if line.startswith('| D-')}
            self.assertNotIn('D-1138', rows)  # v0.7 implements the complete atomic API
            self.assertNotIn('D-1438', rows)  # fixed by streams K4 (with D-1610) and C
            self.assertNotIn('D-1843', rows)  # fixed by v1.0.1; D-2313 is the parsers' difference that stays open
            self.assertNotIn('LR 10.3', rows['D-2313'])
            self.assertIn('LR 3.2', rows['D-2313'])
            self.assertIn('E-SYN-002', rows['D-2313'])
            self.assertIn('E-TYP-040', rows['D-1016'])
            self.assertIn('E-TYP-150', rows['D-1335'])
        # D-1438's old row: an ambiguous code guesses no section, and the record's own specification is cited
        records = {'D-9998': {'summary': 'E-NAM-001 at a lambda parameter', 'specification': 'LR 8.2', 'workaround': 'w'}}
        line = limitations.table([('checker', 'D-9998', 'E-NAM-001 at a lambda parameter.', 'w')], records)[-1]
        self.assertNotIn('LR 10.3', line)
        self.assertIn('LR 8.2', line)

    def test_handwritten_tables_keep_all_record_codes(self):
        records = {'D-9999': {'summary': 'E-TYP-040 at LR 8.2; LANG-04-03', 'workaround': 'E-TYP-150', 'reproduction': 'E-SYN-000'}}
        rendered = '\n'.join(limitations.table([('checker', 'D-9999', 'Audited text.', 'Workaround.')], records))
        self.assertIn('E-TYP-040', rendered)
        self.assertIn('E-TYP-150', rendered)
        self.assertIn('E-SYN-000', rendered)
        self.assertIn('LR 8.2', rendered)
        self.assertIn('E-TYP-040', limitations.record_details('D-9999.1', records))
        with patch.object(limitations, 'load', return_value=(records, {}, {})), patch.object(limitations, 'CARRIED', [('D-9999', 'Carried.', 'Avoid.')]), patch.object(limitations, 'RELEASE_LIMITS', [('Later.', 'Avoid.', 'D-9999')]):
            self.assertIn('E-TYP-040', '\n'.join(limitations.carried_table()))
            self.assertIn('E-TYP-150', '\n'.join(limitations.release_table()))

    def test_only_generated_defect_rows_report_symptoms(self):
        import cite_check
        row = '| D-1438 | E-NAM-001 (LR 8.2) | Write the type on the binding. |'
        self.assertTrue(cite_check.diagnostic_symptoms('docs/agent/known-limitations.md', row))
        self.assertTrue(cite_check.diagnostic_symptoms('docs/guide/known-limitations.md', row))
        self.assertFalse(cite_check.diagnostic_symptoms('docs/guide/04-modules.md', row))
        self.assertFalse(cite_check.diagnostic_symptoms('docs/guide/known-limitations.md', 'A rule is E-NAM-001.'))

    def test_every_code_in_a_record_is_preserved(self):
        import json
        defects, entries, dup = limitations.load()
        _, human, agent = limitations.assemble(defects, entries, dup)
        for page in (human, agent):
            rows = {line.split('|')[1].strip(): line for line in page.splitlines() if line.startswith('| D-')}
            for eid, row in rows.items():
                if eid in defects:
                    with self.subTest(defect=eid):
                        self.assertLessEqual(set(limitations.CODE.findall(json.dumps(defects[eid]))), set(limitations.CODE.findall(row)))


class VersionOneLimitations(unittest.TestCase):
    def test_the_pages_describe_v1_and_carry_every_earlier_release(self):
        self.assertEqual(limitations.RELEASE, "v1.0.1")
        self.assertTrue({"v0.9.0", "v1.0", "v1.0.0", "v1.0.1"} <= set(limitations.SCOPE))

    def test_named_native_refusals_sit_with_the_backend_refusals(self):
        # checked programs the interpreter and the VM run and native code refuses by name (Q5; X-1235, X-1260)
        defects = {eid: {'status': 'open', 'release': 'v1.0', 'kind': 'implementation'} for eid in ('D-1596', 'D-1608', 'D-1851', 'D-1852')}
        for eid in defects:
            with self.subTest(defect=eid):
                self.assertIn(eid, limitations.LOUD)
                self.assertEqual(limitations.section_for(eid, defects), 'backend')
