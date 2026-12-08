"""The README's map of the repository ("What is where", D-2322): it names every top-level folder of the public tree once,
and nothing else, and every top-level folder has a README of its own."""
import support

import re
import unittest

import hygiene_check as hygiene

MAP = "## What is where"


def folders():
    """The checkout's top-level folders, less the dotted ones: (public, internal). A public checkout has no internal
    one."""
    files = hygiene.git_files()
    files = hygiene.walked_files() if files is None else files
    internal = hygiene.internal_set() or (lambda path: False)
    public = {p.split("/")[0] for p in files if "/" in p and not internal(p)}
    every = {p.split("/")[0] for p in files if "/" in p}
    return {f for f in public if f[0] != "."}, {f for f in every - public if f[0] != "."}


def mapped(text):
    """The folders the map's table gives, in its order."""
    section = text.split(MAP + "\n", 1)[1].split("\n## ", 1)[0]
    return re.findall(r"^\| \[([\w-]+)/\]\(\1\) \| ", section, re.M)


class FolderMap(unittest.TestCase):
    def test_the_map_names_every_public_folder_once(self):
        public, _ = folders()
        names = mapped((support.ROOT / "README.md").read_text(encoding="utf-8"))
        self.assertEqual(sorted(names), sorted(public))

    def test_every_folder_has_a_readme(self):
        public, internal = folders()
        self.assertEqual([f for f in sorted(public | internal) if not (support.ROOT / f / "README.md").is_file()], [])

    def test_contributing_links_the_map(self):
        self.assertIn("(README.md#what-is-where)", (support.ROOT / "CONTRIBUTING.md").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
