"""The parse-cache comparison reads every .ft file of the tree it runs in, in a git checkout and outside one (D-2270)."""
import unittest
from unittest import mock

from parsing import corpus_parses
import hygiene_check


class Sources(unittest.TestCase):
    def test_the_tracked_files_in_a_git_checkout(self):
        with mock.patch.object(hygiene_check, "git_files", return_value=["b.ft", "a.ft", "a.py"]), \
                mock.patch.object(hygiene_check, "walked_files", side_effect=AssertionError("walked a git checkout")):
            self.assertEqual(corpus_parses.tracked_sources(), ["a.ft", "b.ft"])

    def test_every_file_outside_build_output_in_an_exported_tree(self):
        here = corpus_parses.tracked_sources()
        with mock.patch.object(hygiene_check, "git_files", return_value=None):
            walked = corpus_parses.tracked_sources()
        self.assertGreater(len(here), 1000)
        self.assertLessEqual(set(here), set(walked))


if __name__ == "__main__":
    unittest.main()
