"""D-1755 (LR 10.3, 13; X-1227): a record's text lists its named fields in declaration order on every runner: a
failure's payload in the order its error declares them, however the call orders its arguments, and a log's fields in
the order its statement writes them. fortis-vm's tests/text_order.rs runs the same program on the VM."""
import contextlib
import io
import unittest
import support  # noqa: F401  (puts the repository on the path)
from runtime_edges.context import checked_runtime
from interpreter import records

SOURCE = ('error Bad {\n  code: "l.bad"\n  payload { zeta: Int, alpha: String, mid: Int }\n}\n\ntry func main() {\n'
          '  log.info("step", zeta: 2, alpha: "a", mid: 1)\n  log.warn("again", mid: 1, alpha: "a,zeta=9", zeta: 2)\n'
          '  let v = 3\n  if v > 2 {\n    fail Bad(alpha: "x,mid=1", mid: 4, zeta: v)\n  }\n}\n')


class TextOrder(unittest.TestCase):
    def test_payload_in_declaration_order_and_log_fields_as_written(self):
        runtime = checked_runtime(SOURCE, "order.ft")
        runtime.flush_records = lambda: None
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(runtime.run_main([]), 1)
        shown = [records.render(r) for r in runtime.reports if r["kind"] in ("log", "runtime-failure")]
        self.assertEqual(shown, [
            "info: step (zeta: 2, alpha: a, mid: 1)",
            "warn: again (mid: 1, alpha: a,zeta=9, zeta: 2)",
            "failure l.bad in main at order.ft:11 (zeta: 3, alpha: x,mid=1, mid: 4)",
        ])

    def test_positional_and_named_arguments_give_one_order(self):
        source = SOURCE.replace('fail Bad(alpha: "x,mid=1", mid: 4, zeta: v)', 'fail Bad(v, mid: 4, alpha: "x,mid=1")')
        runtime = checked_runtime(source, "order.ft")
        runtime.flush_records = lambda: None
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(runtime.run_main([]), 1)
        failure = next(r for r in runtime.reports if r["kind"] == "runtime-failure")
        self.assertEqual(list(failure["payload"]), ["zeta", "alpha", "mid"])
