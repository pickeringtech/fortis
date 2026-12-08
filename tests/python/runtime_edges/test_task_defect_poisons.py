"""X-952, D-1150: any task that stops on a defect releases the guards it held and poisons their mutexes, so a later
lock fails `concurrency.poisoned`, a detached task's as a handler's, on the interpreter and the VM (fortis-vm's
tests/task_defect_poisons.rs reads the same table); natively a defect in a detached task ends the process (10.8)."""
import unittest
from support import table_tests
from runtime_edges.context import checked_runtime


class TaskDefectPoisons(unittest.TestCase):
    pass


def check(test, data, expected):
    runtime = checked_runtime(data["source"], "poisons.ft")
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expected)


table_tests(TaskDefectPoisons, "runtime/task_defect_poisons.json", check)
