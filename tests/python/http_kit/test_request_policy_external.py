"""The release's request path proof; Rust's CLI tests run the same harness for VM and native."""
import unittest
import support
import request_policy_check

class RequestPolicy(unittest.TestCase):
    def test_interpreter(self):
        self.assertEqual(request_policy_check.judge('interpreter')['status'],'PASS')
