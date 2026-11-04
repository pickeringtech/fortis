"""R8: authority construction, traits and explicit paths (X-803, X-804)."""
import support
import unittest
from support import table_tests
from effect_analysis.test_core import check

class AuthorityPaths(unittest.TestCase):
    pass

table_tests(AuthorityPaths, 'effects/authority_paths.json', check)
