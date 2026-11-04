"""X-763: synchronous callback types permit blocking unless pure."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class CallbackBlocking(unittest.TestCase):
    pass
table_tests(CallbackBlocking, "effects/callback_blocking.json", check)
