"""Reference behaviour for stream NL's fixtures (v1.0 review round 1, X-1323): function values at a generic boundary
and elements lent to read parameters. Native code must print what the interpreter prints here; the shapes it refuses
by name (D-2100, D-2101) and the one it cannot build yet (D-2102) still run on the reference backend."""
import re
import unittest
from support import ROOT
from runtime_edges.context import checked_runtime


class NativeX1323(unittest.TestCase):
    def run_case(self, name, known=False):
        path = ROOT / 'conformance' / ('known-defects' if known else 'programs') / (name + '.ft')
        runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
        self.assertEqual(runtime.run_main([]), 0)
        return runtime

    def expected(self, name, known=False):
        path = ROOT / 'conformance' / ('known-defects' if known else 'programs') / (name + '.ft')
        return re.search(r'^// execute: (.*)$', path.read_text(encoding='utf-8'), re.M).group(1).split('|')

    def test_function_values_cross_a_generic_boundary_in_their_own_form(self):
        # D-2097: a generic result over `String` called through `noalloc`; D-2099: containers of function values;
        # D-2098: elements lent to read parameters and called
        for name in ('exec_x1323_noalloc_generic_text', 'exec_x1323_function_containers', 'exec_x1323_element_loans'):
            self.assertEqual(self.run_case(name).out, self.expected(name), name)

    def test_refused_shapes_run_on_the_reference_backend(self):
        self.assertEqual(self.run_case('d2100_nested_function_generic_method', known=True).out, ['5'])
        self.assertEqual(self.run_case('d2101_noalloc_generic_field_text', known=True).out, ['1'])
        self.assertEqual(self.run_case('d2102_let_function_element_native', known=True).out, ['4'])
        for name in ('d2100_nested_function_generic_method', 'd2101_noalloc_generic_field_text', 'd2102_let_function_element_native'):
            self.assertEqual(self.run_case(name, known=True).out, self.expected(name, known=True), name)


if __name__ == '__main__':
    unittest.main()
