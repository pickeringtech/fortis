"""LR 10.8 (D-1918, D-1976; X-1285, X-1299): every backend counts a task's live activations, `main`'s or a test body's
included, and the 2,001st is the stack_exhaustion defect, whatever the shape of the code. The interpreter counts them
itself; its evaluator recurses Python frames in proportion to how deep the code it runs nests, so it raises Python's
recursion limit for the deepest tree it evaluates (its modules', the library's and each interpolation hole's), and the
count, not the limit, ends a deep recursion. It once stopped near 300 activations, and later at 1,998 for a call
nested four deep in an expression."""
import contextlib
import io
import sys
import unittest
from runtime_edges.context import checked_runtime
from interpreter import eval as evaluation
from interpreter.executor import DefectSignal

CHAIN = ('try func depth(n: Int) Int {\n  if n == 0 {\n    return 0\n  }\n  let d = depth(n - 1 or fail) or fail\n'
         '  return d + 1 or fail\n}\n\nclass Walker {\n  step: Int\n\n  func walk(self, n: Int) Int {\n    if n == 0 {\n'
         '      return 0\n    }\n    return Int.wrappingAdd(self.walk(Int.wrappingSub(n, self.step)), 1)\n  }\n}\n\n'
         'try func main() {\n  let d = depth(DEPTH) or fail\n  let w = Walker(step: 1)\n  log.info("deep", d: d, w: w.walk(DEPTH))\n}\n')

# a call nested deep inside an expression, the shape that once stopped at 1,998 (claude-probes deep_0_3.ft)
NESTED = ('func deep(n: Int) Int {\n  if n == 0 {\n    return 0\n  }\n  return ' + 'Int.wrappingAdd(' * 12
          + 'deep(Int.wrappingSub(n, 1))' + ', 0)' * 12 + '\n}\n\nfunc main() {\n  log.info("deep", d: deep(DEPTH))\n}\n')

# a cleanup's run is an activation: `main`, `hold` twice, the cleanup, then SIZE + 1 activations of `deep`
CLEANUP = ('func deep(n: Int) Int {\n  if n == 0 {\n    return 0\n  }\n  return Int.wrappingAdd(deep(Int.wrappingSub(n, 1)), 1)\n}\n\n'
           'class Crate {\n  n: Int\n\n  cleanup(editable self) {\n    self.n = deep(self.n)\n  }\n}\n\n'
           'func hold(n: Int) Int {\n  if n == 0 {\n    let c = Crate(n: SIZE)\n    return c.n\n  }\n'
           '  return Int.wrappingAdd(hold(Int.wrappingSub(n, 1)), 1)\n}\n\nfunc main() {\n  log.info("held", h: hold(1))\n}\n')

# a recursive call inside an interpolation hole nested in another
HOLES = ('func render(n: Int) String {\n  if n <= 0 {\n    return ""\n  }\n'
         '  return "(${"[${render(Int.wrappingSub(n, 1))}]"})"\n}\n\nfunc main() {\n  log.info("r", n: render(DEPTH).byteCount())\n}\n')


def run(source):
    runtime = checked_runtime(source, 'depth.ft')
    runtime.json_out = True
    with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
        try:
            code = runtime.run_main([])
        except DefectSignal as d:
            return f'defect:{d.kind}', runtime.reports
    return code, runtime.reports


class CallDepth(unittest.TestCase):
    def test_the_bound_is_the_vm_s_and_native_code_s(self):
        self.assertEqual(evaluation.CALL_DEPTH, 2000)

    def test_two_thousand_live_activations_run(self):
        # `main` and 1,999 activations of a `try` function, then of a method: exactly the bound
        code, reports = run(CHAIN.replace('DEPTH', '1998'))
        self.assertEqual(code, 0, reports)
        [log] = [r for r in reports if r['kind'] == 'log']
        self.assertEqual(log['fields'], {'d': '1998', 'w': '1998'})

    def test_the_two_thousand_and_first_is_the_defect(self):
        code, reports = run(CHAIN.replace('DEPTH', '1999'))
        self.assertEqual(code, 'defect:stack_exhaustion')
        self.assertEqual([r['class'] for r in reports if r['kind'] == 'defect'], ['stack_exhaustion'])

    def test_a_call_nested_deep_in_an_expression_reaches_the_bound(self):
        code, reports = run(NESTED.replace('DEPTH', '1998'))
        self.assertEqual(code, 0, reports)
        self.assertEqual(run(NESTED.replace('DEPTH', '1999'))[0], 'defect:stack_exhaustion')

    def test_coverage_reaches_the_bound_too(self):
        # coverage wraps each evaluation step; the wrappers are plain calls, so the bound holds under it (X-1299)
        from interpreter import coverage
        runtime = checked_runtime(NESTED.replace('DEPTH', '1998'), 'depth.ft')
        runtime.json_out = True
        coverage.attach(runtime)
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(runtime.run_main([]), 0)

    def test_a_cleanup_s_run_is_an_activation(self):
        self.assertEqual(run(CLEANUP.replace('SIZE', '1995'))[0], 0)
        self.assertEqual(run(CLEANUP.replace('SIZE', '1996'))[0], 'defect:stack_exhaustion')

    def test_a_hole_s_depth_adds_to_the_limit_when_it_is_reached(self):
        runtime = checked_runtime(HOLES.replace('DEPTH', '3'), 'depth.ft')
        runtime.json_out = True
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(runtime.run_main([]), 0)
        self.assertGreater(runtime.hole_nesting, 0)
        self.assertEqual(runtime.hole_levels, 2)
        self.assertGreaterEqual(sys.getrecursionlimit(), evaluation.recursion_limit(runtime.nesting + 2 * runtime.hole_nesting))
        self.assertEqual(run(HOLES.replace('DEPTH', '1998'))[0], 0)

    def test_the_count_belongs_to_the_task_and_ends_with_the_activation(self):
        runtime = checked_runtime('func main() {}\n', 'depth.ft')
        task = runtime.sched.current
        held = [runtime.enter_activation() for _ in range(evaluation.CALL_DEPTH)]
        self.assertEqual(task.activations, evaluation.CALL_DEPTH)
        with self.assertRaises(DefectSignal) as raised:
            runtime.enter_activation()
        self.assertEqual(raised.exception.kind, 'stack_exhaustion')
        for t in held:
            runtime.leave_activation(t)
        self.assertEqual(task.activations, 0)

    def test_the_limit_holds_the_bound_for_the_deepest_tree(self):
        self.assertEqual(evaluation.recursion_limit(0), evaluation.CALL_DEPTH * evaluation.ACTIVATION_FRAMES + evaluation.RESERVE_FRAMES)
        self.assertEqual(evaluation.recursion_limit(10) - evaluation.recursion_limit(9), evaluation.CALL_DEPTH * evaluation.LEVEL_FRAMES)
        runtime = checked_runtime(NESTED.replace('DEPTH', '1'), 'depth.ft')
        self.assertGreater(runtime.nesting, 100)
        self.assertGreaterEqual(sys.getrecursionlimit(), evaluation.recursion_limit(runtime.nesting))

    def test_a_tree_s_depth_is_its_longest_chain_of_nodes(self):
        leaf = ('expr', [])
        self.assertEqual(evaluation.tree_depth(leaf), 1)
        self.assertEqual(evaluation.tree_depth(('a', [('b', [leaf]), leaf])), 3)
        chain = leaf
        for _ in range(5000):                           # deeper than Python's default limit: walked without recursion
            chain = ('x', [chain])
        self.assertEqual(evaluation.tree_depth(chain), 5001)

    def test_an_interpreter_raises_the_limit_and_never_lowers_it(self):
        before = sys.getrecursionlimit()
        try:
            sys.setrecursionlimit(1000)
            evaluation.allow_call_depth(50)
            self.assertEqual(sys.getrecursionlimit(), evaluation.recursion_limit(50))
            sys.setrecursionlimit(evaluation.recursion_limit(50) + 5)
            evaluation.allow_call_depth(50)
            self.assertEqual(sys.getrecursionlimit(), evaluation.recursion_limit(50) + 5)
        finally:
            sys.setrecursionlimit(max(before, evaluation.RECURSION_LIMIT))


if __name__ == '__main__':
    unittest.main()
