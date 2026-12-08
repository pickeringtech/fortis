"""D-1871 (LR 15; X-1274): past the reporter's 1,000-record bound a defect's record and the report of a failure escaping
`main` are never dropped. Each is written when it happens and is not counted; the record held at the bound, or the
overflow record with its final count, is still written when the run ends. Any other record past the bound counts as
dropped, a `report` statement's included (PROG-NFR-13). fortis-vm's tests/live_host.rs and fortisc's
tests/observation_bound.rs hold the VM and native code to the same lines."""
import json
import unittest
from unittest.mock import patch

import support  # noqa: F401

EVENT = {"kind": "observation-event", "schema": "S", "fields": {}, "rule": "LANG-13-01"}
DEFECT = {"kind": "defect", "class": "contract_violation", "task": "main", "rule": "LANG-10-06"}


def failure(reported_by):
    return {"kind": "runtime-failure", "code": "late", "message": "", "payload": {}, "origin": {}, "cause": [], "annotations": [],
            "reported_by": reported_by, "rule": "LANG-10-07"}


def written(events, final):
    from interpreter.eval import Interpreter
    it = Interpreter("func main() {\n}\n", "bound.ft")
    it.json_out = True
    lines = []
    with patch("interpreter.eval.output.write", side_effect=lambda stream, text: lines.append(json.loads(text))):
        for _ in range(events):
            it.emit(dict(EVENT))
        for rec in final:
            it.emit(rec)
        it.flush_records()
    return it, lines


class ObservationBound(unittest.TestCase):
    def test_a_defect_past_the_bound_is_written_and_not_counted(self):
        it, lines = written(1199, [dict(DEFECT)])
        self.assertEqual(len(lines), 1001)
        self.assertEqual(lines[999], DEFECT)
        self.assertEqual(lines[1000], {"kind": "buffer-overflow", "bound": 1000, "dropped": 200, "rule": "PROG-NFR-13"})
        self.assertEqual(it.reports[-1], DEFECT)

    def test_main_s_failure_past_the_bound_is_written_and_not_counted(self):
        _, lines = written(1199, [failure("main")])
        self.assertEqual([r["kind"] for r in lines[-2:]], ["runtime-failure", "buffer-overflow"])
        self.assertEqual(lines[-2]["reported_by"], "main")
        self.assertEqual(lines[-1]["dropped"], 200)

    def test_a_reported_failure_past_the_bound_still_counts(self):
        _, lines = written(1199, [failure("report")])
        self.assertEqual(len(lines), 1000)
        self.assertEqual(lines[-1]["dropped"], 201)

    def test_the_record_held_at_the_bound_follows_a_defect_written_past_it(self):
        _, lines = written(1000, [dict(DEFECT)])
        self.assertEqual(len(lines), 1001)
        self.assertEqual(lines[999], DEFECT)
        self.assertEqual(lines[1000], EVENT)

    def test_never_dropped_names_only_the_records_that_end_a_run(self):
        from interpreter import records
        self.assertTrue(records.never_dropped(DEFECT))
        self.assertTrue(records.never_dropped(failure("main")))
        for rec in (failure("report"), failure("cleanup"), EVENT, {"kind": "log"}):
            self.assertFalse(records.never_dropped(rec), rec)

    def test_a_nested_kind_is_not_the_record_s(self):
        # D-2091 (X-1322): only the record's own top-level kind passes the bound; native code reads the same fields
        # (fortis-native records.rs `never_dropped`, before formatting)
        log = {"kind": "log", "level": "info", "message": "late", "function": "main", "fields": {"kind": "defect"},
               "rule": "LANG-13-04"}
        _, lines = written(1199, [log, dict(log, fields={"kind": "runtime-failure", "reported_by": "main"})])
        self.assertEqual(len(lines), 1000)
        self.assertEqual(lines[-1]["dropped"], 202)


if __name__ == "__main__":
    unittest.main()
