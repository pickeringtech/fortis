"""D-901: the release workflow's shard count leaves every shard well inside its 60-minute job."""
import re
import subprocess
import sys
import unittest

import support
from support import ROOT

LIMIT = 2400      # planned seconds; the job's limit is 3,600 and the plan has been seen to run low


class ReleasePlan(unittest.TestCase):
    def workflow(self):
        return (ROOT / ".github/workflows/release.yml").read_text()

    def test_matrix_covers_every_planned_shard(self):
        text = self.workflow()
        shards = int(re.search(r"^  SHARDS: (\d+)$", text, re.M).group(1))
        py = int(re.search(r"^  PY_SHARDS: (\d+)$", text, re.M).group(1))
        matrix = [int(n) for m in re.findall(r"shard: \[([\d, ]+)\]", text) for n in m.split(",")]
        self.assertEqual(sorted(matrix), list(range(1, shards + 1)))
        self.assertEqual(py, 1)

    def test_every_shard_is_planned_with_margin(self):
        shards = int(re.search(r"^  SHARDS: (\d+)$", self.workflow(), re.M).group(1))
        out = subprocess.run([sys.executable, "-I", "conformance/tools/gate.py", "--tier", "full", "--thorough",
                              "--plan-shards", str(shards), "--py-shards", "1"], cwd=ROOT, capture_output=True, text=True).stdout
        times = [int(t) for t in re.findall(r"^shard \d+/\d+ \(about (\d+) s", out, re.M)]
        self.assertEqual(len(times), shards, out)
        self.assertLess(max(times), LIMIT, out)


if __name__ == "__main__":
    unittest.main()
