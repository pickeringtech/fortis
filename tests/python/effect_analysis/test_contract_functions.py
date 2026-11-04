"""X-760: named signatures retain their contracts' runtime modifiers."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class ContractFunctions(unittest.TestCase):
    pass
table_tests(ContractFunctions, 'effects/contract_functions.json', check)
