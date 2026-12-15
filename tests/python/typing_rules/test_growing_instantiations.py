"""LR 6.10 (X-134): the instantiation-depth budget bounds a type that holds itself at an ever larger argument, by a
list, an optional or a refined list, in its drops and its derived operations, and never a written type however deep it
nests (D-2562, D-3051). Every walk of a type's parts at its type arguments takes the same budget: an error's payload,
a derived default, a request's parameter, a set's key, a constant's display and a callable's parameter (D-3110). Each
case is capped, so a walk that grows without end fails here rather than at the unit step's deadline. The shared table
runs on both checkers (compiler/crates/fortis-types/tests/growing_instantiations.rs)."""
import signal
import threading
import unittest
from support import table_tests
from mopup.test_checker import check

CAP = 60     # seconds; a case checks in well under one


def capped(test, data, expect):
    """`check`, stopped with a failure past CAP seconds where the platform has an alarm (POSIX, the main thread)."""
    if not hasattr(signal, "SIGALRM") or threading.current_thread() is not threading.main_thread():
        return check(test, data, expect)

    def stop(signum, frame):
        raise TimeoutError(f"the check ran past {CAP} s: a walk of a type's parts grows without end (D-3110)")
    old = signal.signal(signal.SIGALRM, stop)
    signal.alarm(CAP)
    try:
        check(test, data, expect)
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, old)


class GrowingInstantiations(unittest.TestCase):
    pass


table_tests(GrowingInstantiations, "types/growing_instantiations.json", capped)


if __name__ == "__main__":
    unittest.main()
