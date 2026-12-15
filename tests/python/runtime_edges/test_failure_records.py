"""LR 10.3 and 10.6 (D-57.1, D-57.3, D-57.10): a runtime failure's record names where the failure first appeared in
the program, cites LANG-10-07, and its text shows that place and the failure's annotations."""
import unittest
from support import table_tests
from runtime_edges.context import checked_runtime
from interpreter import records
from interpreter.values import Failure


def failures(source):
    runtime = checked_runtime(source, 'origin.ft')
    runtime.run_main([])
    return [r for r in runtime.reports if r['kind'] == 'runtime-failure']


class FailureText(unittest.TestCase):
    pass


table_tests(FailureText, 'runtime/failure_text.json', lambda t, r, e: t.assertEqual(records.render(r), e))


class FailureOrigin(unittest.TestCase):
    def test_a_declared_error_is_placed_at_its_constructor(self):
        [r] = failures('error Bad {\n  code: "o.bad"\n}\n\ntry func half(n: Int) Int {\n  if n > 1 {\n'
                       '    fail Bad()\n  }\n  return n\n}\n\ntry func main() {\n  let v = half(4) or fail\n  discard v\n}\n')
        self.assertEqual(r['origin'], {'file': 'origin.ft', 'function': 'half', 'line': 7, 'module': 'main'})
        self.assertEqual(r['rule'], 'LANG-10-07')

    def test_a_library_failure_is_placed_at_the_program_expression_that_received_it(self):
        # the conversion's failure is made by the runtime library; its origin is the program's `as` expression,
        # not the function that reports it (`main`)
        [r] = failures('try func read(s: StringView) Int {\n  let n = s as Int or fail\n  return n\n}\n\n'
                       'try func main() {\n  let v = read("x") or fail\n  discard v\n}\n')
        self.assertEqual(r['code'], 'conversion.parse')
        self.assertEqual(r['origin'], {'file': 'origin.ft', 'function': 'read', 'line': 2, 'module': 'main'})

    def test_a_checked_region_failure_is_placed_at_its_region(self):
        # the checked operation's failure first appears as the region's value in `scaled`, where the VM and native
        # code place it too, not at the call in `main` that receives it (10.3, 6.4; D-2515)
        for kind, big in (("Int", "9000000000000000000"), ("Int32", "2000000000")):
            with self.subTest(kind=kind):
                [r] = failures(f'try func scaled(a: {kind}, b: {kind}) {kind} {{\n  return a * b or fail\n}}\n\n'
                               f'recovers func main() {{\n  let v = scaled({big}, 3) catch e {{\n    report e\n    recover 0\n  }}\n'
                               '  discard v\n}\n')
                self.assertEqual(r['code'], 'numeric.overflow')
                self.assertEqual(r['origin'], {'file': 'origin.ft', 'function': 'scaled', 'line': 2, 'module': 'main'})

    def test_a_placed_failure_keeps_its_place_through_annotate(self):
        [r] = failures('error Bad {\n  code: "o.bad"\n}\n\ntry func make() Int {\n  fail Bad()\n}\n\nfunc main() {\n'
                       '  let v = make() catch e {\n    report annotate(move e, "while making")\n    recover 0\n  }\n'
                       '  discard v\n}\n')
        self.assertEqual((r['origin']['function'], r['origin']['line']), ('make', 6))
        self.assertEqual(r['annotations'], ['while making'])
        self.assertEqual(records.render(r), 'failure o.bad in make at origin.ft:6\n  note: while making')

    def test_an_unplaced_failure_names_its_reporter_with_no_line(self):
        runtime = checked_runtime('func main() {}\n', 'origin.ft')
        runtime.emit_report(Failure('o.loose', {}), 'main')
        [r] = runtime.reports
        self.assertEqual(r['origin'], {'file': 'origin.ft', 'function': 'main', 'line': 0, 'module': ''})
        self.assertEqual(records.render(r), 'failure o.loose in main')

    def test_stamping_places_a_failure_once(self):
        runtime = checked_runtime('func main() {}\n', 'origin.ft')
        f = Failure('o.bad', {}, origin='inner', module='main', line=3)
        self.assertIs(runtime.stamped(f, runtime.module, runtime.globals), f)
        self.assertEqual((f.origin, f.line), ('inner', 3))


if __name__ == '__main__':
    unittest.main()
