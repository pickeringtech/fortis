"""D-1410: regenerating the delivery plan's chunks from docs/delivery/tools/chunks.py writes the committed files."""
import importlib.util
import json
import os
import shutil
import tempfile
import unittest

import support

DELIVERY = support.ROOT / "docs/delivery"
if not (DELIVERY / "tools/chunks.py").exists():
    raise unittest.SkipTest("the maintainers' delivery plan is absent from the public tree")


class Regenerated(unittest.TestCase):
    def test_chunks_regenerate_unchanged(self):
        scratch = support.ROOT / "build" / "tests"
        os.makedirs(scratch, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch) as tmp:
            copy = os.path.join(tmp, "delivery")
            os.makedirs(os.path.join(copy, "tools"))
            shutil.copy2(DELIVERY / "tools/chunks.py", os.path.join(copy, "tools", "chunks.py"))
            shutil.copy2(DELIVERY / "status.json", os.path.join(copy, "status.json"))
            spec = importlib.util.spec_from_file_location("chunks_under_test", os.path.join(copy, "tools", "chunks.py"))
            chunks = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(chunks)
            chunks.main()
            names = sorted(os.listdir(os.path.join(copy, "chunks")))
            self.assertEqual(names, sorted(n for n in os.listdir(DELIVERY / "chunks") if n.endswith(".md")))
            for name in names + ["../kits.md", "../gates.json", "../subsets.json", "../groups.json"]:
                with self.subTest(file=name):
                    with open(os.path.join(copy, "chunks", name), encoding="utf-8") as fh:
                        self.assertEqual(fh.read(), (DELIVERY / "chunks" / name).read_text(encoding="utf-8"))
            with open(os.path.join(copy, "status.json"), encoding="utf-8") as fh:
                self.assertEqual(json.load(fh), json.loads((DELIVERY / "status.json").read_text(encoding="utf-8")))

    def test_del53_keeps_its_ownership(self):
        spec = importlib.util.spec_from_file_location("chunks_source", DELIVERY / "tools/chunks.py")
        chunks = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(chunks)
        del53 = next(c for c in chunks.C if c["id"] == "DEL-53")
        for item in ("LANG-16-01", "E-SYN-010", "E-SYN-013", "E-EMB-001", "E-EMB-004"):
            self.assertIn(item, del53["completes"])


if __name__ == "__main__":
    unittest.main()
