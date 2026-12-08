"""A `fortis` command's process settles what it builds before its program runs, and nothing after (interpreter/heap.py;
D-2239): settling is off unless the command enables it, it is off once the program starts, the program's own values are
collected as before (a finalizer of cyclic garbage runs at a collection), and a command's results are unchanged."""
import gc
import os
import subprocess
import sys
import textwrap
import unittest

from support import ROOT
from interpreter import heap

DRIVER = textwrap.dedent("""
    import gc, json, sys, importlib.machinery, importlib.util
    root = sys.argv[1]
    loader = importlib.machinery.SourceFileLoader("fortis_command", root + "/bin/fortis")
    spec = importlib.util.spec_from_loader("fortis_command", loader)
    fortis = importlib.util.module_from_spec(spec)
    loader.exec_module(fortis)
    from interpreter import eval as evaluation
    from interpreter import heap
    seen = {}
    run_main = evaluation.Interpreter.run_main

    def observed(self, args):
        seen["settling while the program runs"] = heap.enabled()
        seen["frozen before the program"] = gc.get_freeze_count()
        class Cycle:
            def __del__(self):
                seen["a cyclic finalizer ran"] = True
        c = Cycle(); c.me = c; del c
        heap.settle()
        gc.collect()
        seen["frozen while the program runs"] = gc.get_freeze_count()
        return run_main(self, args)
    evaluation.Interpreter.run_main = observed
    code = fortis.main(sys.argv[2:])
    sys.stdout.flush()
    print(json.dumps(seen), file=sys.stderr)
    sys.exit(code)
""")


class Heap(unittest.TestCase):
    def tearDown(self):
        heap.disable()

    def test_settling_is_off_unless_enabled_and_once_disabled(self):
        before = gc.get_freeze_count()
        heap.settle()
        self.assertEqual(gc.get_freeze_count(), before)
        self.assertFalse(heap.enabled())
        heap.enable()
        heap.disable()
        heap.settle()
        self.assertEqual(gc.get_freeze_count(), before)

    def test_a_run_settles_before_its_program_and_never_while_it_runs(self):
        program = ROOT / "examples" / "01_hello.ft"
        r = subprocess.run([sys.executable, "-I", "-c", DRIVER, str(ROOT), "run", str(program)], capture_output=True,
                           text=True, encoding="utf-8", timeout=300, cwd=ROOT)
        self.assertEqual(r.returncode, 0, r.stderr[-2000:])
        import json
        seen = json.loads(r.stderr.strip().splitlines()[-1])
        self.assertFalse(seen["settling while the program runs"])
        self.assertGreater(seen["frozen before the program"], 0)
        self.assertEqual(seen["frozen while the program runs"], seen["frozen before the program"])
        self.assertTrue(seen.get("a cyclic finalizer ran"))
        plain = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "run", str(program)],
                               capture_output=True, text=True, encoding="utf-8", timeout=300, cwd=ROOT)
        self.assertEqual(r.stdout, plain.stdout)

    def test_a_tool_settles_first_builds_only_before_any_interpreter(self):
        code = textwrap.dedent("""
            import gc, sys
            sys.path.insert(0, sys.argv[1]); sys.path.insert(0, sys.argv[1] + '/conformance/tools')
            import names, parser
            from interpreter import heap
            rec = parser.load_grammar(sys.argv[1] + '/reference/grammar/fortis.ebnf')
            class Cycle:
                def __del__(self):
                    print('finalized', flush=True)
            c = Cycle(); c.me = c; del c                     # garbage before the first build: collected, finalized
            names.Library(rec)
            first = gc.get_freeze_count()
            names.Library(rec)                               # not a first build
            again = gc.get_freeze_count()
            heap.interpreter_made()
            heap.settle_first('another structure')          # after an interpreter: nothing
            print(first > 0, again == first, gc.get_freeze_count() == first, heap.enabled())
        """)
        r = subprocess.run([sys.executable, "-I", "-c", code, str(ROOT)], capture_output=True, text=True,
                           encoding="utf-8", timeout=300)
        self.assertEqual(r.stdout.split(), ["finalized", "True", "True", "True", "False"], r.stderr[-2000:])


if __name__ == "__main__":
    unittest.main()
