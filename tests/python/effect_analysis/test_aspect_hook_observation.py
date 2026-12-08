import support
import unittest
from support import table_tests
from mopup.test_checker import check

class Hooks(unittest.TestCase): pass
table_tests(Hooks, "effects/aspect_hook_observation.json", check)
