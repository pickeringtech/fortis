"""D-2387: both checkers took twice as long for each level of lambdas nested in one another, and of calls nested in the
arguments of a function that is not declared. The work is counted, not timed: the expressions and the lambdas typed in
one check, capture probes included, grow with the square of the depth, and a depth of 25 checks with the verdict of a
shallow one. fortis-types has the same rows (compiler/crates/fortis-types/tests/nested_lambdas.rs)."""
import unittest
from unittest import mock

import support  # noqa: F401
from mopup.test_checker import LIB
from checker.check import check_source
from checker import typer


def shapes(n):
    params = "".join(f"fn(a{i}: Int) => " for i in range(n))
    return [
        ("lambdas", "func main() {\n  let x = " + "fn() => " * n + "1\n}\n", []),
        ("callbacks", "func each(f: fn() Void) { f() }\nfunc main() {\n" + "  each(fn() {\n" * n + "  let y = 1\n"
         + "  })\n" * n + "}\n", []),
        ("undeclared calls", "func main() {\n  let x = " + "g(" * n + "1" + ")" * n + "\n}\n", ["E-NAM-001"]),
        ("undeclared calls of lambdas", "func main() {\n  let x = " + "g(fn() => " * n + "1" + ")" * n + "\n}\n", ["E-NAM-001"]),
        ("generic calls", "func apply[T](x: T, f: fn(T) T) T {\n  return f(x)\n}\nfunc main() {\n  let r = "
         + "apply(1, fn(x) => " * n + "1" + ")" * n + "\n}\n", []),
        ("lambdas with parameters", "func main() {\n  let x = " + params + "1\n}\n", []),
    ]


class NestedLambdas(unittest.TestCase):
    def test_nested_lambdas_and_unresolved_calls_check_in_work_square_in_their_depth(self):
        counts = {"expressions": 0, "lambdas": 0}
        infer, lambda_type = typer.Typer.infer, typer.Typer.lambda_type

        def counted_infer(self, *args, **kwargs):
            counts["expressions"] += 1
            return infer(self, *args, **kwargs)

        def counted_lambda(self, *args, **kwargs):
            counts["lambdas"] += 1
            return lambda_type(self, *args, **kwargs)

        with mock.patch.object(typer.Typer, "infer", counted_infer), mock.patch.object(typer.Typer, "lambda_type", counted_lambda):
            # depths in rising order, and the first failure ends the test, so the doubling fails at a small depth
            # before a deep one could take hours
            for n in (4, 6, 8, 12, 25):
                for shape, source, codes in shapes(n):
                    counts.update(expressions=0, lambdas=0)
                    records = check_source(LIB, source, "nest.ft")
                    where = f"{shape} at depth {n}"
                    self.assertEqual(sorted({r["code"] for r in records}), codes, f"{where}: {records}")
                    self.assertLessEqual(counts["lambdas"], 2 * n * (n + 3), f"{where}: lambdas typed")
                    self.assertLessEqual(counts["expressions"], 100 * n * n + 1000, f"{where}: expressions typed")


if __name__ == "__main__":
    unittest.main()
