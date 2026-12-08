"""Release evidence must fail for lost writes, missing responses or a vacuous burst."""
import unittest
from unittest.mock import patch
import support
import data_service_check as data
import showcase_check as showcase


class DataServiceEvidence(unittest.TestCase):
    def test_snapshot_rejects_a_lost_update_and_an_extra_order(self):
        expected = {'stock': 26, 'count': 25}
        for got in ({'stock': 27, 'count': 25}, {'stock': 26, 'count': 26}):
            self.assertTrue(data.snapshot_problems(got, expected))
        self.assertEqual(data.snapshot_problems(expected, expected), [])

    def test_burst_requires_each_created_row_and_unique_ids(self):
        rows = [(201, {'id': n}) for n in range(1, 5)]
        self.assertEqual(data.burst_problems(rows, 4), [])
        for bad in (rows[:-1], rows[:-1] + [rows[0]], rows[:-1] + [(503, None)], rows[:-1] + [(201, {})]):
            self.assertTrue(data.burst_problems(bad, 4))

    def test_check_file_cannot_turn_off_concurrency_or_misstate_totals(self):
        spec = {'stock': 100, 'firstQuantity': 2, 'refusedQuantity': 100,
                'burst': 24, 'burstQuantity': 3, 'remainingStock': 26, 'orderCount': 25}
        self.assertEqual(data.spec_problems(spec), [])
        for change in ({'burst': 0}, {'remainingStock': 27}, {'orderCount': 24}, {'refusedQuantity': 1}):
            self.assertTrue(data.spec_problems(dict(spec, **change)))

    def test_showcase_runs_data_checks_on_every_backend_and_propagates_failure(self):
        with patch.object(showcase.docset, 'run', return_value=(0, '', '')), \
             patch.object(showcase.docset, 'run_tests', return_value=(True, '', '')), \
             patch.object(data, 'judge', side_effect=[[], ['lost update'], []]) as judge:
            row = showcase.judge_package(data.SERVICE)
        self.assertEqual([c.args[0] for c in judge.call_args_list], list(data.BACKENDS))
        self.assertFalse(row['ok'])
