"""X-752: contract modifiers keep lambda timing and outcomes."""
import unittest
from support import table_tests, read_cases
from runtime_edges.context import checked_runtime
def check(test, data, expect):
    runtime = checked_runtime(data['source'], 'contract_lambda.ft')
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect)
class ContractLambdas(unittest.TestCase):
    def test_checked_modifiers_belong_to_each_runtime(self):
        source = read_cases('runtime/contract_lambdas.json')[0]['input']['source']
        sync = source.replace('contract Later { async }', 'contract Later { recovers }').replace('await pending', 'pending').replace('async func main', 'recovers func main')
        first = checked_runtime(source, 'same.ft')
        second = checked_runtime(sync, 'same.ft')
        self.assertEqual(first.run_main([]), 0)
        self.assertEqual(first.out, ['before', 'body', '3'])
        self.assertEqual(second.run_main([]), 0)
        self.assertEqual(second.out, ['body', 'before', '3'])
table_tests(ContractLambdas, 'runtime/contract_lambdas.json', check)
