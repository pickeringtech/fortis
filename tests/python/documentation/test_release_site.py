"""Release preparation stays visible and retains the older release pages."""
import support
import importlib.util
import json
import re
import tomllib
import unittest

spec = importlib.util.spec_from_file_location("release_site", support.ROOT / "website/build.py")
site = importlib.util.module_from_spec(spec)
spec.loader.exec_module(site)


class ReleaseSite(unittest.TestCase):
    def test_current_and_historical_release_pages_are_published(self):
        self.assertTrue({"docs/releases/v0.0.1.md", "docs/releases/v0.0.2.md",
                         "docs/releases/v0.1.0.md", "docs/releases/v0.2.0.md"} <= set(site.rendered_pages()))
        self.assertEqual(site.LINK_REWRITES["docs/delivery/status.md"], "docs/releases/v0.2.0.md")

    def test_landing_metadata_agrees_with_toolchain_and_marks_the_release(self):
        examples = site.load_examples(True)
        page = site.landing_html(examples)
        metadata = json.loads(re.search(r'<script type="application/ld\+json">(.*?)</script>', page, re.S)[1])
        version = tomllib.loads((support.ROOT / "compiler/Cargo.toml").read_text())["workspace"]["package"]["version"]
        self.assertEqual(metadata["version"], version)
        self.assertIn("Latest: Trust effects and test properly (v0.2.0)", page)
        self.assertNotIn("release checks are still pending", page)

    def test_agent_and_markdown_indexes_link_the_latest_release(self):
        for page in (site.llms_txt([]), site.index_md([])):
            self.assertIn("Latest: Trust effects and test properly (v0.2.0)", page)
            self.assertNotIn("v0.1.0 (latest)", page)
        self.assertIn("/docs/releases/v0.2.0.md", site.llms_txt([]))
