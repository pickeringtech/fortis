import support
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker import check
from checker import effects as fx

# D-1581: a lambda value's summary carries its body's effects, not the facts of what the body returns, so the two
# checkers' internal summaries agree (X-1257).
def summaries(test, data, expect):
    check.check_source(LIB, data["source"], "mopup.ft")
    test.assertEqual(fx.summaries_text(check.LAST_TYPER.summaries), expect)

class LambdaValueSummaries(unittest.TestCase): pass
table_tests(LambdaValueSummaries, "effects/lambda_value_summaries.json", summaries)
