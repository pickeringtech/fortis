"""A release's downloads (install/archive.py, X-1368), without a build: what the archive holds, and its bytes. install/check.py
runs a real one, at a release."""
import gzip
import importlib.util
import io
import os
from pathlib import Path
import tarfile
import tempfile
import unittest

from support import ROOT

spec = importlib.util.spec_from_file_location("fortis_archive", ROOT / "install" / "archive.py")
archive = importlib.util.module_from_spec(spec)
spec.loader.exec_module(archive)


class Archive(unittest.TestCase):
    def test_the_image_and_the_archive_hold_the_same_folders(self):
        lines = (ROOT / "docker/fortis.Dockerfile.dockerignore").read_text(encoding="utf-8").splitlines()
        self.assertEqual(sorted(line[1:] for line in lines if line.startswith("!")), sorted(archive.CONTENT))
        for path in archive.CONTENT:
            self.assertTrue((ROOT / path).exists(), path)

    def test_fortis_doc_has_the_sites_stylesheets_and_scripts(self):
        # `fortis doc` copies them into a package's pages, so they work offline (X-1411)
        self.assertIn("docs/site", archive.CONTENT)
        for name in ("shell.css", "style.css", "site.js", "theme.js"):
            self.assertTrue((ROOT / "docs" / "site" / name).is_file(), name)

    def test_the_same_files_give_the_same_bytes_and_a_plain_tar(self):
        files = {"bin/fortis": (b"#!/bin/sh\n", 0o755), "lib/fortis/LICENSE": (b"MIT\n", 0o644), "lib/link": "fortis/LICENSE"}
        with tempfile.TemporaryDirectory() as tmp:
            made = []
            for name, given in (("a", files), ("b", dict(reversed(files.items())))):
                path = os.path.join(tmp, f"{name}.tar.gz")
                archive.pack(path, "fortis-1.0.2-linux-x86_64", given, 1796770800)
                made.append(Path(path).read_bytes())
                self.assertFalse(os.path.exists(path + ".part"))
        self.assertEqual(made[0], made[1])
        with tarfile.open(fileobj=io.BytesIO(gzip.decompress(made[0]))) as t:
            members = t.getmembers()
        top = "fortis-1.0.2-linux-x86_64"
        self.assertEqual([m.name for m in members], [top] + [f"{top}/{n}" for n in ("bin", "bin/fortis", "lib", "lib/fortis", "lib/fortis/LICENSE", "lib/link")])
        self.assertEqual({(m.uid, m.gid, m.uname, m.gname, m.mtime) for m in members}, {(0, 0, "", "", 1796770800)})
        self.assertEqual([m.mode for m in members if m.isfile()], [0o755, 0o644])


if __name__ == "__main__":
    unittest.main()
