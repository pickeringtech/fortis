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
                         "docs/releases/v0.1.0.md", "docs/releases/v0.2.0.md", "docs/releases/v0.3.0.md",
                         "docs/releases/v0.3.1.md", "docs/releases/v0.9.0.md",
                         "docs/releases/v1.0.0.md", "docs/releases/v1.0.1.md", "docs/releases/v1.1.0.md"} <= set(site.rendered_pages()))
        self.assertEqual(site.LINK_REWRITES["docs/delivery/status.md"], "docs/releases/v1.1.0.md")

    def test_landing_metadata_agrees_with_toolchain_and_marks_the_release(self):
        examples = site.load_examples(True)
        page = site.landing_html(examples)
        metadata = json.loads(re.search(r'<script type="application/ld\+json">(.*?)</script>', page, re.S)[1])
        version = tomllib.loads((support.ROOT / "compiler/Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
        self.assertEqual(metadata["version"], version)
        self.assertIn("Latest: Build the whole service (v1.1.0)", page)
        self.assertNotIn("Latest: Build a web service", page)
        self.assertNotIn("release checks are still pending", page)

    def test_agent_and_markdown_indexes_link_the_latest_release(self):
        for page in (site.llms_txt([]), site.index_md([])):
            self.assertIn("Latest: Build the whole service (v1.1.0)", page)
            self.assertNotIn("v0.3.0 (latest)", page)
        self.assertIn("/docs/releases/v1.1.0.md", site.llms_txt([]))
        self.assertIn("/docs/releases/v1.0.0.md", site.llms_txt([]))
        self.assertIn("/docs/releases/v0.3.0.md", site.llms_txt([]))

    def test_unpublished_releases_are_available_beside_the_latest(self):
        # v0.3 to v0.9 were captured, not published; v1.0.0's notes summarise and link each one
        for v in ("v0.3.1", "v0.4.0", "v0.5.0", "v0.6.0", "v0.7.0", "v0.8.0", "v0.9.0"):
            self.assertIn(f"docs/releases/{v}.md", site.EXTRA_RENDER)
        self.assertIn("v0.3.1", site.DESCRIPTIONS["docs/releases/v0.3.1.md"])

    def test_the_markdown_index_states_the_stability_promise_in_the_references_words(self):
        reference = (support.ROOT / "docs/Fortis_Language_Reference.md").read_text(encoding="utf-8")
        # LR 4.8 cites its sections bare, and ends the last sentence with its register row
        words = " ".join(site.STABILITY.replace("(LR 12.7)", "(12.7)").replace("(LR 15)", "(15)").replace("(LR 9.9)", "(9.9)").split()).removesuffix(".")
        self.assertIn(words, " ".join(reference.split()))
        self.assertIn(site.STABILITY, site.index_md([]))
