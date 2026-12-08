"""The reader's theme holds over the whole site: the docs and the landing page offer the same choice and keep it under one key."""
import re
import unittest

from support import ROOT

TOOL = (ROOT / "conformance" / "tools" / "site.py").read_text(encoding="utf-8")
THEME = (ROOT / "docs" / "site" / "theme.js").read_text(encoding="utf-8")


class Theme(unittest.TestCase):
    def test_every_offline_page_loads_it_before_it_is_drawn_and_offers_the_choice(self):
        # every page of the offline site has the one head and the one header
        shell = TOOL[TOOL.index("class Shell:"):TOOL.index("SHELL = Shell()")]
        self.assertRegex(shell, r'<script src="\{root\}/\{assets\["theme\.js"\]\}"></script>')
        self.assertIn("{self.early(root, assets)}{sheets}", shell)                  # the script, and then the style sheets
        self.assertIn('<select id="theme" aria-label="Colour theme"><option value="system">System</option><option value="light">Light</option>', shell)
        self.assertEqual(TOOL.count("<!doctype html>"), 1)

    @unittest.skipUnless((ROOT / "website" / "src" / "site.js").exists(), "the website is not in this checkout")
    def test_the_websites_pages_keep_it_under_the_same_key(self):
        key = re.search(r'KEY = "([\w-]+)"', THEME).group(1)
        build = (ROOT / "website" / "build.py").read_text(encoding="utf-8")
        early = re.search(r"^EARLY = \((.*?)\)\n\n", build, re.S | re.M).group(1)
        self.assertIn(f"localStorage.getItem('{key}')", early)
        head = build[build.index("def site_head("):build.index("def site_header(")]
        self.assertLess(head.index("EARLY"), head.index('<link rel="stylesheet"'))          # before the page is drawn
        self.assertIn(f"localStorage.setItem('{key}', value)", (ROOT / "website" / "src" / "site.js").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
