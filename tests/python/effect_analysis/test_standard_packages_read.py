"""The published compatibility set is read once per process and again when the file changes (checker/effects.py
`standard_packages`; D-2235): the checker asks for it at every generic type it judges."""
import os
import tempfile
import unittest
from unittest.mock import patch

import support  # noqa: F401
from checker import effects


class StandardPackages(unittest.TestCase):
    def test_the_set_is_the_files_and_each_caller_gets_its_own_list(self):
        first = effects.standard_packages()
        self.assertEqual(first, effects._read_standard_packages(effects.COMPATIBILITY))
        self.assertIn("fortis", first)
        first.append("changed by a caller")
        self.assertEqual(effects.standard_packages(), effects._read_standard_packages(effects.COMPATIBILITY))

    def test_the_file_is_read_once_until_it_changes(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "compatibility.yaml")
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("packages:\n  fortis: 1\n  fortis.http: 1\nother:\n  x: 1\n")
            self.assertEqual(effects.standard_packages(path), ["fortis", "fortis.http"])
            with patch.object(effects, "_read_standard_packages", side_effect=AssertionError("read again")):
                self.assertEqual(effects.standard_packages(path), ["fortis", "fortis.http"])
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("packages:\n  fortis: 1\n  fortis.data: 1\n  fortis.web: 1\n")
            self.assertEqual(effects.standard_packages(path), ["fortis", "fortis.data", "fortis.web"])
            os.remove(path)
            with self.assertRaises(FileNotFoundError):
                effects.standard_packages(path)


if __name__ == "__main__":
    unittest.main()
