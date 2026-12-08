"""The fixed v0.4 scrypt format, shared with the Rust runtime."""
import unittest
from unittest.mock import patch
from support import table_tests
from interpreter import passwords


def check(test, data, expect):
    test.assertEqual(passwords.matches(data['hash'], data['password']), expect)


class Passwords(unittest.TestCase):
    def test_random_salt(self):
        a, b = passwords.hash_password('p'), passwords.hash_password('p')
        self.assertNotEqual(a, b)
        self.assertTrue(passwords.matches(a, 'p'))

    def test_malformed_never_derives(self):
        with patch.object(passwords, 'derive', side_effect=AssertionError('must not derive')):
            for value in ('', '$scrypt$ln=99,r=8,p=1$a$b', '$scrypt$ln=17,r=8,p=1$a$b'):
                self.assertFalse(passwords.matches(value, 'p'))

    def test_dummy_does_work_and_always_refuses(self):
        with patch.object(passwords, 'derive', return_value=b'x' * 32) as derive:
            self.assertFalse(passwords.dummy_match('p'))
            derive.assert_called_once_with('p', bytes(16))


table_tests(Passwords, 'security/passwords.json', check)
