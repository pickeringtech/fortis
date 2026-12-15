"""The regex engine against Python's re (LR 16.2; X-1405): conformance/tools/regex_oracle.py, with fewer seeded
strings than its own default, so the unit run stays quick. A disagreement fails the test with its first answers."""
import io
import unittest
from contextlib import redirect_stdout

import support  # noqa: F401  (the tools directory on the path)
import regex_oracle  # noqa: E402


class RegexOracle(unittest.TestCase):
    def test_engine_means_what_re_means(self):
        out = io.StringIO()
        with redirect_stdout(out):
            status = regex_oracle.main(["--strings", "40"])
        self.assertEqual(status, 0, out.getvalue())


if __name__ == "__main__":
    unittest.main()
