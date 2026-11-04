"""X-760: named contract modifiers preserve execution timing and outcomes."""
import unittest
from support import table_tests, read_cases
from runtime_edges.context import checked_runtime
from runtime_edges.test_contract_lambdas import check
class ContractFunctions(unittest.TestCase):
    def test_checked_modifiers_belong_to_each_runtime(self):
        source = read_cases('runtime/contract_functions.json')[0]['input']['source']
        sync = source.replace('contract Later { async }', 'contract Later { recovers }').replace('await pending', 'pending')
        first = checked_runtime(source, 'same.ft')
        second = checked_runtime(sync, 'same.ft')
        self.assertEqual(first.run_main([]), 0)
        self.assertEqual(first.out, ['before', 'body', '3'])
        self.assertEqual(second.run_main([]), 0)
        self.assertEqual(second.out, ['body', 'before', '3'])
table_tests(ContractFunctions, 'runtime/contract_functions.json', check)
