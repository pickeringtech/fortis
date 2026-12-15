# The Fortis website

The static site served at https://fortis.picktech.co.uk. Only `website/dist/` is published (the Forge server pulls
the orphan branch `website`, which holds the site alone); everything in dist is generated, so it is gitignored and
never edited by hand.

## Build

    python3 -I website/build.py

Writes `website/dist/`: the home page, `/examples/` with a page for each program, `/why/`, `/versions/` and `/start/`
(their programs extracted from the documentation and the showcase at build time), the documentation site under `/docs/` (both modes and
search, from `conformance/tools/site.py`, which needs `compiler/target/release/fortisc`), the raw Markdown of
every documentation page beside its HTML, `/llms.txt`, `/llms-full.txt`, `/index.md`, `/examples.json` and one
Markdown file per example, `/robots.txt`, `/sitemap.xml` and `/manifest.webmanifest`.

A documentation page's address comes from `address` in `site.py`, through the build's `page_url`: `/docs/` is the front page,
`/docs/guide/tour.html` a chapter, `/docs/agent/…` the agent mode and `/docs/reference/language.html` the Language Reference.
Until v1.0.1 it was the repository's path (`/docs/docs/guide/tour.html`): each of those still has a small page that sends its
reader on, to the same heading (without a script, to the top of the page), and the Markdown beside it.

The site publishes user-facing documentation only: the repository README, the human guide, the agent mode with
the `fortis-code` skill, the three specifications and the v0.0.1 release notes (also rendered to HTML). The
maintainers' planning documents (the Delivery Programme, the decision register, the delivery plan and the review
records) and `AGENTS.md` are never published. A link from a published page to an excluded document is
rewritten in the generated HTML and Markdown to the closest published page or, where none corresponds, to plain
text keeping the words; the sources in `docs/` are never edited, and every rewrite is printed in the build log
and kept in `build/website-rewrites.json`. In `llms.txt` the release ladder is summarised inline from the
delivery plan's table, never linked.

The example programs are never copied: each is extracted from a source the project already checks and runs, and its
SHA-256 must equal the one in `src/notes.json`. When a source program changes the build fails, says the notes need
reviewing, and ships nothing stale: review the notes, update the hash, and build again. What an example prints comes
from its source too.

The landing page highlights code as the documentation does: the same highlighter (`conformance/tools/highlight.py`), at
build time, and the same colours, which the build takes from `docs/site/style.css`. Neither has a copy to keep in step.

## Add an example

Add one entry to `src/notes.json`. Its page, the gallery, every index, `/examples.json`, `/index.md`, `/llms.txt` and the example's
Markdown file all come from it. An entry goes after the others of its `group`, wherever it stands in the file.

| Key | What it holds |
|---|---|
| `id` | the example's address, `/examples/ID/`; never change one that is published |
| `group` | the heading it stands under in the index; a new one makes a new heading |
| `title`, `why` | what it shows, in a few words, and one or two sentences on why that matters |
| `file`, `source`, `sha256` | the name shown, where the program is, and its hash (the failing build prints the right one) |
| `chapter` | the guide's page and heading that teach it, `docs/guide/PAGE.md#HEADING` |
| `notes` | three to seven, each with `title`, `text` and the `lines` it is about, and `file` when that is not the first one |
| `breathe` | the lines with an empty line's room above them, where a new thought starts; the source stays as it is |
| `files` | optional: more files of the same program, each with `file`, `source`, `sha256` and `breathe` |
| `output_from`, `command` | optional, for a showcase package: the file that pins its output, and the command that prints it |
| `exchange` | optional, for a service: requests and answers, and the test that makes them (`held_by`), which the build reads |

A `source` is `docs/guide/PAGE.md#N`, the Nth `fortis` block of a page, whose `output` block is then its output, or a
`.ft` file or `project.yaml` under `examples/showcase/`. An accepted program is shown without its markers and whole-line
comments; line numbers count what is shown. A rejected one is shown whole, with the checker's own words.

## Add a version to the timeline

Add one entry to `src/versions.json`: the version, its theme, what it says, `points`, and `after`, the program it is shown
by (a `source` as above, or a block of a release's notes, with its `sha256` and the ranges of `lines` to show). With
`before`, the build works out which lines are new and which went, and which words of a line changed. Without one, `lit`
names the new lines. `breathe` lists the lines that have an empty line's room above them: read the program as its author
would, and give a new thought room. The source and its line numbers stay as they are. The texts that say how many versions there are (`src/index.html`, `src/versions.html`) are held to the
file by a test.

## Check

    python3 -I website/build.py --check

Builds into a temporary directory and verifies it: every `href` and `src` of every generated HTML page resolves,
every link in `llms.txt` and within the landing page resolves, every example program matches its source and its hash,
the JSON-LD and the manifest parse, and dist holds no excluded path: a planning or internal document, or any
documentation path that is not a published page, fails the check. This is the merge gate's `website` step.

## Publish

    website/publish.sh

Builds, then commits `website/dist` to the orphan branch `website` (index.html at its root) through a temporary
git worktree and pushes. Idempotent: when the built site is unchanged it makes no commit. Never force-pushes,
except that the first push creates the branch.

## Serve it with Fortis

`server/` is a Fortis program that serves the site from one executable, with `/health`, `/ready` and `/metrics` beside
it (X-1366). Nothing deploys it yet. Build the site, copy it into the package and build the program:

    python3 -I website/build.py
    rm -rf website/server/public && cp -R website/dist website/server/public
    bin/fortis test website/server
    bin/fortis build website/server --out build/bin/website

The folder is copied because the build refuses a link. The executable holds the whole site, about 28 MB, and needs no
other file: copy it to a machine and start it. Publishing a change is building and starting a new one.

    APP__ADDRESS=127.0.0.1 APP__PORT=8080 build/bin/website

It listens on `127.0.0.1:8080` unless it is told otherwise (`APP__ADDRESS`, `APP__PORT`, or `--address=` and `--port=`),
speaks plain HTTP, and stops on SIGTERM once the answers in flight are sent. In front of it, the proxy that has the
certificate should compress, which the program does not, and keep `/metrics` to itself.

## Sources

- `src/site.css`, `src/site.js`: what every page has, the documentation's too: colours, typefaces, header, menu, footer,
  buttons, the theme and copying. `site_head`, `site_header` and `site_footer` in `build.py` put them on a page.
- `src/field.js`: the points beside the home page's sentence on what AI cannot do: a brain, documents and a name being signed.
- `src/pages.css`, `src/pages.js`: the website's own pages. Everything that moves is in one block of `pages.css` or behind
  one question in `pages.js`: does the reader want movement? A page is whole without its script.
- `src/index.html`, `examples.html`, `why.html`, `versions.html`, `start.html`: each page's words. The build fills in the marks
  in double braces (`filled` in `build.py`, `Marks` in `site_pages.py`): a line, an excerpt, a whole program, a refused one with
  what the checker says about it, one record for its two readers, a version's change.
- `src/notes.json`, `src/versions.json`: the examples and the versions, as above. `mean` also has the labels of the first
  screen's line (`reading`).
- `assets/`: the logos and the derived icons (favicon, apple-touch-icon, manifest icons), made with Pillow.
