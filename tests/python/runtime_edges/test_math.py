"""LR 6.5: the total maths contract, exercised independently of corpus printing."""
import support
import math
import unittest
from support import table_tests
from interpreter import numeric, intrinsics

class MathTests(unittest.TestCase):
    def test_module_alias_and_user_shadow(self):
        from runtime_edges.context import checked_runtime
        source = """import fortis.host { Console }
import fortis.numeric.math as math
pure func sin(x: Int) Int { return x }
func main(console: Console) {
  let f: pure fn(Float) Float = math.sin
  console.print("${f(0.0) == 0.0} ${sin(7)}")
}
"""
        runtime = checked_runtime(source, "math.ft")
        self.assertEqual(runtime.run_main([]), 0)
        self.assertEqual(runtime.out, ["true 7"])


def check(self, inp, expected):
    args = [float(x) for x in inp["args"]]
    for actual in (numeric.f64_math(inp["op"], *args), intrinsics.FUNCS[inp["op"]](None, args)):
        target = float(expected["value"])
        if math.isnan(target):
            self.assertEqual(numeric.f64_bits(actual), 0x7ff8000000000000)
        elif target == 0 or math.isinf(target):
            self.assertEqual(numeric.f64_bits(actual), numeric.f64_bits(target))
        else:
            self.assertLessEqual(abs(numeric.total_order(actual) - numeric.total_order(target)), expected["ulp"])

table_tests(MathTests, "runtime/math.json", check)
