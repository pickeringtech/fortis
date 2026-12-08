"""D-1500: declared lambda results survive task-return checking."""
import unittest
from support import table_tests
from mopup.test_checker import check
class TaskLambdaResults(unittest.TestCase):
    pass
table_tests(TaskLambdaResults, "types/task_lambda_results.json", check)
