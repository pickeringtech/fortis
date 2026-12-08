"""LR 8.4 and 11.3: a lambda writes `recovers` when it discharges a failure unreported (D-51.7), shared with Rust. A
lambda passed where a function type that is not `recovers` is expected gets no `recovers ` correction, which that
position would refuse (D-2012)."""
import unittest
from support import table_tests
from mopup.test_checker import check
from mopup.test_checker import check_source, LIB


def check_recovers(test, data, expect):
    check(test, data, expect)
    if expect.get("corrected") is False:
        records = check_source(LIB, data["source"], "mopup.ft")
        test.assertTrue(all(not r.get("correction") for r in records), records)


class LambdaRecovers(unittest.TestCase):
    pass

table_tests(LambdaRecovers, "effects/lambda_recovers.json", check_recovers)
