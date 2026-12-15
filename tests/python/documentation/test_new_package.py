"""The packages `fortis new` starts (reference/templates, X-1367), as files: the one word the command changes is the package's
name wherever it stands, what they say to an agent is the same in each but for the layers a package can still add (X-1372), and
every address they give is a page of the website. `data` and `app` are layers: the files each adds to the starter below it,
or changes there.
compiler/crates/fortisc/tests/new_package.rs tests the command and conformance/tools/showcase_check.py what it writes;
test_container_images.py holds the Dockerfile to this release's images."""
import importlib.util
import re
import unittest

from support import ROOT

TEMPLATES = ROOT / "reference" / "templates"
SITE = "https://fortis.picktech.co.uk"


def files():
    return {p.relative_to(TEMPLATES).as_posix(): p.read_text(encoding="utf-8") for p in sorted(TEMPLATES.rglob("*")) if p.is_file()}


def human(text):
    """AGENTS.md without its generated part (X-1416): the lines from `BEGIN fortis agents` to `END fortis agents`, and the
    blank line before them."""
    return re.sub(r"\n<!-- BEGIN fortis agents v1[^\n]*-->\n.*?\n<!-- END fortis agents -->\n", "", text, flags=re.S)


class Templates(unittest.TestCase):
    def test_each_has_what_every_package_has(self):
        self.assertEqual(sorted(p.name for p in TEMPLATES.iterdir()), ["app", "cli", "data", "program", "web"])
        common = {".gitignore", "AGENTS.md", "README.md", "project.yaml", "src/main.ft", "src/errors.ft"}
        names = set(files())
        self.assertEqual({n for n in names if n.startswith("program/")}, {f"program/{n}" for n in common})
        self.assertEqual({n for n in names if n.startswith("cli/")}, {f"cli/{n}" for n in common | {"src/commands.ft"}})
        # a layer: the files it adds to the starter it is written over, and those it changes there
        self.assertEqual({n for n in names if n.startswith("data/")},
                         {f"data/{n}" for n in {"AGENTS.md", "README.md", "src/main.ft", "src/errors.ft", "src/notes.ft", "src/service.ft", "tests/service.ft", "migrations/0001_notes_by_text.sql"}})
        self.assertEqual({n for n in names if n.startswith("app/")},
                         {f"app/{n}" for n in {"AGENTS.md", "README.md", "src/main.ft", "src/pages.ft", "src/service.ft", "tests/service.ft"}})
        self.assertEqual({n for n in names if n.startswith("web/")}, {f"web/{n}" for n in common | {".dockerignore", "Dockerfile", "tests/service.ft"}})

    def test_the_word_the_command_changes_is_only_the_packages_name(self):
        for name, text in files().items():
            with self.subTest(name):
                # in AGENTS.md's generated part (X-1416), the package's name and its modules' (`starter.main`)
                rest = re.sub(r"^name: starter$|^# starter$|^import starter\.|--out build/starter`|`build/bin/starter`|\*\*starter\*\*|`starter\.", "", text, flags=re.M)
                self.assertNotIn("starter", rest.lower())
                if name.endswith("project.yaml"):
                    self.assertIn("\nname: starter\n", text)

    def test_an_agent_is_told_the_same_in_each(self):
        # the text outside each starter's generated part; the part says what each package is (X-1416)
        self.assertEqual(human(files()["program/AGENTS.md"]), human(files()["web/AGENTS.md"]))
        # a starter that grows says, last, which layers it can still add (X-1372), and its AGENTS.md is otherwise the same
        tail = "The language by rule, written for agents: <https://fortis.picktech.co.uk/docs/agent/README.md>.\n"
        for starter, layers in (("cli", ["--upgrade --data", "--upgrade --app"]), ("data", ["--upgrade --app"]), ("app", [])):
            with self.subTest(starter):
                text = human(files()[f"{starter}/AGENTS.md"])
                common, grow = text.split("## Grow it\n")
                self.assertEqual(common + tail, human(files()["program/AGENTS.md"]))
                self.assertEqual(re.findall(r"^\| `fortis new (--upgrade --\w+)` \|", grow, re.M), layers)
                # the person runs it, not the agent: it writes files (X-1371, PROG-SEC-02)
                self.assertIn("so do not run it yourself" if layers else "nothing more to add", " ".join(grow.split()))

    def test_a_secret_and_a_build_stay_out_of_git_and_of_the_image(self):
        self.assertEqual(files()["program/.gitignore"].split(), ["/build/"])
        self.assertEqual(files()["cli/.gitignore"].split(), ["/build/", ".env", "*.db"])
        self.assertEqual(files()["web/.gitignore"].split(), ["/build/", ".env"])
        self.assertLessEqual({"build", ".env", ".git"}, set(files()["web/.dockerignore"].split()))

    def test_each_ships_its_generated_part_last(self):
        # the part of the starter the template writes (a layer's: of the starter it completes), after the person's text
        for starter in ("program", "cli", "web", "data", "app"):
            with self.subTest(starter):
                text = files()[f"{starter}/AGENTS.md"]
                self.assertTrue(text.endswith("<!-- END fortis agents -->\n"))
                self.assertEqual(text.count("<!-- BEGIN fortis agents v1"), 1)
                self.assertIn("fortis agents --check .\n", text.split("<!-- BEGIN fortis agents v1", 1)[1])

    @unittest.skipUnless((ROOT / "website" / "build.py").exists(), "the website is not in this checkout")
    def test_every_address_is_a_page_of_the_website(self):
        spec = importlib.util.spec_from_file_location("new_package_site", ROOT / "website" / "build.py")
        site = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(site)
        pages = {SITE} | {SITE + site.page_url(p, markdown=markdown) for p in site.rendered_pages() for markdown in (False, True)}
        for name, text in files().items():
            with self.subTest(name):
                self.assertEqual([a for a in re.findall(re.escape(SITE) + r"[^\s)>`]*", text) if a not in pages], [])


if __name__ == "__main__":
    unittest.main()
