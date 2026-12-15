"""The examples of E-TEL-008 to E-TEL-011 in docs/guide/errors-kits.md (Platform 6.8; X-1412), run: each refused rules
file gives the records its comment names, against the v0.5 shop's definition, and each corrected one gives none."""
import json
import os
import re
import tempfile
import unittest

from support import ROOT
from docset_check import fences
from telemetry import querycheck as Q

SHOP = json.loads((ROOT / "tests" / "cases" / "telemetry" / "kit" / "shop" / "shop.telemetry.json").read_text(encoding="utf-8"))
PAGE = (ROOT / "docs" / "guide" / "errors-kits.md").read_text(encoding="utf-8")


def codes_of(text):
    with tempfile.TemporaryDirectory() as root:
        path = os.path.join(root, "shop-alerts.yml")
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(text)
        records, _ = Q.check(SHOP, [path])
    return [r["code"] for r in records]


class Examples(unittest.TestCase):
    def test_each_refused_file_gives_its_codes_and_each_corrected_one_none(self):
        seen = []
        for block in fences(PAGE):
            if block["lang"] != "yaml" or not block["lines"]:
                continue
            first, text = block["lines"][0], "\n".join(block["lines"][1:]) + "\n"
            first = first.replace("# illustrative, ", "# ", 1)   # docset: a yaml block that is no manifest starts `# illustrative`
            m = re.match(r"# refused: (E-TEL-0\d\d)( twice)? at", first)
            if m:
                seen.append(m.group(1))
                self.assertEqual(codes_of(text), [m.group(1)] * (2 if m.group(2) else 1), first)
            elif first == "# the corrected rule":
                self.assertEqual(codes_of(text), [], text)
                seen.append("corrected")
        self.assertEqual(seen, ["E-TEL-008", "corrected", "E-TEL-009", "corrected", "E-TEL-010", "corrected", "E-TEL-011", "corrected"])


if __name__ == "__main__":
    unittest.main()
