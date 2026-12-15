"""Reference behaviour for stream N4's native lowering fixtures (v0.7 review round 3), and the known-defects headers."""
import json
import re
import unittest
from support import ROOT
from runtime_edges.context import checked_runtime

CANCELLED = ('launch work#1 on blocking|launch bad#2|suspend main|start work#1|checkpoint work#1|start bad#2|'
             'complete bad#2|resume main|join bad#2|loans-end|cancel work#1|suspend main|resume work#1|'
             'cancelled work#1|loans-end|defer|loans-end|defer|loans-end|defer|loans-end|defer|complete work#1|'
             'resume main|join work#1')


class NativeRoundThree(unittest.TestCase):
    def run_case(self, name, known=False):
        path = ROOT / 'conformance' / ('known-defects' if known else 'programs') / (name + '.ft')
        runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
        self.assertEqual(runtime.run_main([]), 0)
        return runtime

    def test_pool_work_cancels_a_checkpoint_reached_through_a_function_value(self):
        # D-1611, D-1615, D-1616: captured, handed on, nested, generic, from a method, through an identity, wrapped
        for name in ('task_cancel_captured_closure', 'task_cancel_captured_apply', 'task_cancel_captured_nested',
                     'task_cancel_captured_generic', 'task_cancel_captured_method', 'task_cancel_captured_identity',
                     'task_cancel_compose_wrapper'):
            rt = self.run_case(name)
            self.assertEqual(rt.out, ['-1 4'], name)
            self.assertEqual('|'.join(rt.trace), CANCELLED, name)
        self.assertEqual(self.run_case('task_cancel_shared_wrapper').out, ['5 -1 4'])

    def test_refused_shapes_run_on_the_reference_backend(self):
        # the shapes native code refuses by name still run here (D-1599, D-1596, D-1608, D-1851)
        self.assertEqual(self.run_case('d1599_interface_callback_checkpoint', known=True).out, ['recovered -1 cleaned 1'])
        self.assertEqual(self.run_case('d1596_tuple_loan_argument', known=True).out, ['3'])
        self.assertEqual(self.run_case('d1608_closure_payload_native', known=True).out, ['7'])
        self.assertEqual(self.run_case('d1851_pool_closure_from_field', known=True).out, ['-1 4'])
        # D-360 and D-2305, named refusals since 1.1.0 (X-1156)
        self.assertEqual(self.run_case('d360_native_aggregate_loans', known=True).out, ['record a', 'pair o p', 'show a', 'end'])
        self.assertEqual(self.run_case('d2305_class_field_function_list_native', known=True).out, ['6'])
        # D-2301, D-2379, D-2582, D-1582 and D-2356, named refusals since 1.1.0 (X-1156)
        self.assertEqual(self.run_case('d2301_generic_codec_bound_native', known=True).out, ['{"item":5}'])
        self.assertEqual(self.run_case('d2379_returned_trivial_loan_native', known=True).out, ['2', '1'])
        self.assertEqual(self.run_case('d2582_task_in_sync_function_native', known=True).out, ['1 running'])
        self.assertEqual(self.run_case('d1582_borrowed_future_task_result', known=True).out, ['end'])
        self.assertEqual(self.run_case('d2356_data_type_name_native', known=True).out, ['x true'])
        # D-2650, D-3053, D-3071 and D-3151, named refusals since 1.1.0 (X-1428)
        self.assertEqual(self.run_case('d2650_closure_class_associated_native', known=True).out, ['x 3|y 2'])
        self.assertEqual(self.run_case('d3053_tuple_view_native', known=True).out, ['4 2 202'])
        self.assertEqual(self.run_case('d3071_view_slice_returned_natively', known=True).out, ['h'])
        self.assertEqual(self.run_case('d3151_alias_coalesce_owned_native', known=True).out, ['b b'])

    def test_a_map_keyed_by_a_map_stops_at_its_first_hash_here(self):
        # D-1654: no backend hashes a map; this one runs until it hashes one, then stops with a dynamic check, where
        # native code refuses the program by name (X-1428)
        from interpreter.values import FortisError
        path = ROOT / 'conformance' / 'known-defects' / 'd1654_map_key_native.ft'
        runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
        with self.assertRaisesRegex(FortisError, 'is not Hashable'):
            runtime.run_main([])
        self.assertEqual(runtime.out, ['0 0'])

    def test_returned_futures_and_closures(self):
        # D-1617, D-1852, D-1607, D-1608's declaration
        self.assertEqual(self.run_case('task_returned_branch_future').out, ['1 2'])
        self.assertEqual(self.run_case('task_returned_branch_join').out, ['1 1 2 2 1'])
        self.assertEqual(self.run_case('task_returned_branch_variants').out, ['1 2 3 2 3 2'])
        self.assertEqual(self.run_case('task_future_chosen_by_expression').out[:2], ['1 2 7', '1 2 5'])
        self.assertEqual(self.run_case('task_future_chosen_operands').out, ['1 2 5 5 3 8 5 2', '2'])
        self.assertEqual(self.run_case('exec_generic_closure_result').out, ['7'])
        self.assertEqual(self.run_case('exec_enum_closure_payload_declared').out, ['end'])


class ReviewNeighbours(unittest.TestCase):
    """The outside review's follow-up: every program beside a named native refusal (conformance/known-defects/review)
    is one the checkers accept and the reference backend runs, so native code's refusal of it is a refusal of a valid
    program, named, and never rustc's."""

    def test_each_runs_on_the_reference_backend(self):
        folder = ROOT / 'conformance' / 'known-defects' / 'review'
        programs = sorted(folder.glob('*.ft'))
        self.assertGreaterEqual(len(programs), 19)
        for path in programs:
            with self.subTest(path.name):
                runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
                self.assertEqual(runtime.run_main([]), 0)
                self.assertTrue(runtime.out, path.name)


class KnownDefectHeaders(unittest.TestCase):
    """D-1837: a known-defects program's header names its defect first; once that defect is fixed, it says so."""

    # docs/delivery is the maintainers' planning set, which the public tree leaves out (D-2184)
    @unittest.skipUnless((ROOT / 'docs' / 'delivery' / 'defects.json').exists(), "no defect records in this checkout")
    def test_a_fixed_defect_is_described_as_fixed(self):
        defects = {d['id']: d for d in json.loads((ROOT / 'docs' / 'delivery' / 'defects.json').read_text(encoding='utf-8'))['defects']}
        stale = []
        for path in sorted((ROOT / 'conformance' / 'known-defects').glob('*.ft')):
            head = [line for line in path.read_text(encoding='utf-8').splitlines() if line.startswith('//')]
            first = next((line for line in head if re.match(r'// D-\d+', line)), None)
            if first is None:
                continue
            ident = re.match(r'// (D-\d+)', first).group(1)
            said = ' '.join(head)
            if defects.get(ident, {}).get('status') == 'fixed' and 'fixed' not in said and 'do not reproduce' not in said:
                stale.append(f'{path.name}: {ident} is fixed')
        self.assertEqual(stale, [])


if __name__ == '__main__':
    unittest.main()
