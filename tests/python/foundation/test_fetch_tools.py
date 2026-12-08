"""CI's shards take the toolchain from this run's build job (fetch_tools.py): into this checkout or another tree, all of
it or one folder, from any working directory."""
import contextlib
import importlib.util
import io
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock

from support import ROOT

SCRIPT = ROOT / ".github" / "scripts" / "fetch_tools.py"
if not SCRIPT.exists():
    raise unittest.SkipTest("the workflows' scripts are not in this checkout")
spec = importlib.util.spec_from_file_location("fetch_tools", SCRIPT)
fetch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetch)

FILES = ("compiler/target/release/fortisc", "compiler/target/release/examples/html_evidence", "compiler/target/debug/fortisc")


class Fetch(unittest.TestCase):
    def fetch(self, *args, build="completed success"):
        """Run the script with a stand-in `gh`: (exit status, the calls, the files that arrived, the output)."""
        calls = []
        with tempfile.TemporaryDirectory() as tmp:
            checkout, tree = Path(tmp, "checkout"), Path(tmp, "tree")
            checkout.mkdir()
            tree.mkdir()

            def gh(argv, timeout=60):
                calls.append(argv)
                if argv[0] == "api":
                    return 0, build if "/jobs" in argv[1] else ("1" if build.endswith("success") else "0")
                dest = argv[argv.index("--dir") + 1]
                os.makedirs(dest)
                with tarfile.open(os.path.join(dest, "tools.tar"), "w") as t:
                    for name in FILES:
                        info = tarfile.TarInfo(name)
                        info.mode = 0o755
                        t.addfile(info, io.BytesIO())
                return 0, ""
            argv = [a.replace("TREE", str(tree)) for a in args]
            out = io.StringIO()
            with mock.patch.object(fetch, "gh", gh), mock.patch.object(fetch, "ROOT", str(checkout)), mock.patch.object(fetch.time, "sleep"), \
                    mock.patch.dict(os.environ, GITHUB_REPOSITORY="o/r", GITHUB_RUN_ID="7"), contextlib.redirect_stdout(out):
                code = fetch.main(argv)
            where = tree if "--into" in args else checkout
            got = sorted(p.relative_to(where).as_posix() for p in where.glob("compiler/**/*") if p.is_file())
        return code, calls, got, out.getvalue()

    def test_the_download_names_the_repository(self):
        # run from the exported public tree, which is no git checkout, `gh run download` cannot find it out (D-2271)
        code, calls, got, _ = self.fetch("--into", "TREE")
        self.assertEqual((code, got), (0, sorted(FILES)))
        download = next(c for c in calls if c[:2] == ["run", "download"])
        self.assertEqual(download[2], "7")
        self.assertEqual(download[download.index("--repo") + 1], "o/r")

    def test_one_folder_alone(self):
        code, _, got, _ = self.fetch("--only", "compiler/target/release")
        self.assertEqual((code, got), (0, sorted(f for f in FILES if "/release/" in f)))
        code, _, got, out = self.fetch("--only", "compiler/target/other")
        self.assertEqual((code, got), (1, []))
        self.assertIn("holds nothing below compiler/target/other/", out)

    def test_a_build_that_failed_ends_the_wait(self):
        code, calls, got, out = self.fetch(build="completed failure")
        self.assertEqual((code, got), (1, []))
        self.assertIn("completed failure", out)
        self.assertFalse([c for c in calls if c[0] == "run"])


if __name__ == "__main__":
    unittest.main()
