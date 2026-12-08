"""The documentation's addresses: `/docs/guide/tour.html`, never `/docs/docs/`, and every address it had before sends its reader on
(D-2351, X-1362)."""
import importlib.util
import posixpath
import re
import subprocess
import unittest

from support import ROOT

_spec = importlib.util.spec_from_file_location("fortis_docsite_addresses", ROOT / "conformance" / "tools" / "site.py")
docsite = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(docsite)


class Addresses(unittest.TestCase):
    def test_a_files_address(self):
        for path, want in (("docs/guide/tour.html", "guide/tour.html"), ("docs/guide/README.html", "guide/index.html"), ("docs/agent/README.html", "agent/index.html"),
                           ("docs/agent/README.md", "agent/README.md"), ("docs/Fortis_Language_Reference.html", "reference/language.html"),
                           ("docs/Fortis_Platform_Specification.md", "reference/platform.md"), ("docs/Fortis_Specification.html", "reference/specification.html"),
                           ("docs/releases/v1.0.1.html", "releases/v1.0.1.html"), ("README.html", "README.html"), ("library/fortis/host.ft", "library/fortis/host.ft")):
            with self.subTest(path=path):
                self.assertEqual(docsite.address(path), want)

    def test_no_two_pages_have_one_address(self):
        addresses = [docsite.address(p[:-3] + ".html") for p in docsite.pages()]
        self.assertEqual(len(set(addresses)), len(addresses))
        self.assertEqual([a for a in addresses if a.startswith("docs/")], [])

    def test_a_link_leads_to_the_address(self):
        linker = docsite.Linker(docsite.pages(), docsite.CODE_INDEX)
        for page, target, want in (("docs/guide/06-types.md", "../Fortis_Language_Reference.md#a", "../reference/language.html#a"), ("docs/guide/06-types.md", "README.md", "index.html"),
                                   ("README.md", "docs/guide/", "guide/index.html"), ("docs/Fortis_Language_Reference.md", "guide/tour.md", "../guide/tour.html")):
            with self.subTest(page=page, target=target):
                self.assertEqual(linker.href(page, target), want)

    def test_nothing_names_an_old_address(self):
        files = subprocess.run(["git", "ls-files", "README.md", "docker", "website", "docs/guide", "docs/agent", "docs/releases", "skills", "editors", ".github"], cwd=ROOT,
                               capture_output=True, text=True, encoding="utf-8", timeout=60).stdout.split("\n")
        for name in files:
            if name.endswith((".md", ".html", ".yml", ".json", ".js", ".css", ".sh", "Dockerfile")) and (ROOT / name).is_file():
                with self.subTest(name=name):
                    self.assertNotIn("picktech.co.uk/docs/docs", (ROOT / name).read_text(encoding="utf-8"))


@unittest.skipUnless((ROOT / "website" / "build.py").exists(), "the website is not in this checkout")
class Published(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("addresses_site", ROOT / "website" / "build.py")
        cls.site = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.site)

    def test_a_pages_address_on_the_website(self):
        for page, want in (("docs/guide/README.md", "/docs/guide/"), ("docs/guide/tour.md", "/docs/guide/tour.html"), ("docs/Fortis_Language_Reference.md", "/docs/reference/language.html")):
            self.assertEqual(self.site.page_url(page), want)
        self.assertEqual(self.site.page_url("docs/guide/README.md", markdown=True), "/docs/guide/README.md")

    def test_every_old_address_sends_its_reader_on_to_the_same_heading(self):
        moved = self.site.moved_pages()
        self.assertEqual(set(moved), {p[:-3] + ".html" for p in self.site.rendered_pages() if p.startswith("docs/")})
        self.assertEqual(moved["docs/guide/README.html"], "guide/index.html")
        for old, new in moved.items():
            page = self.site.moved_html(old, new)
            target = re.search(r'location\.replace\("([^"]+)" \+ location\.search \+ location\.hash\)', page).group(1)
            self.assertEqual(posixpath.normpath(posixpath.join(posixpath.dirname(old), target)) + ("/index.html" if target.endswith("/") else ""), new)
            self.assertIn(f'<noscript><meta http-equiv="refresh" content="0; url={target}"></noscript>', page)
            self.assertIn(f'<a href="{target}">', page)
        self.assertIn('<link rel="canonical" href="https://fortis.picktech.co.uk/docs/guide/">', self.site.moved_html("docs/guide/README.html", "guide/index.html"))

    def test_published_markdown_links_to_published_markdown(self):
        text = "[LR](../Fortis_Language_Reference.md#a), [tour](tour.md), `f[Int](x.y)` and [`file`](../../LICENSE)"
        self.assertEqual(self.site.rewrite_markdown_links("docs/guide/README.md", text), "[LR](../reference/language.md#a), [tour](tour.md), `f[Int](x.y)` and [`file`](../LICENSE)")
        self.assertEqual(self.site.rewrite_markdown_links("docs/guide/README.md", text, lambda path: path), text)


if __name__ == "__main__":
    unittest.main()
