"""D-1182, D-2330 (LR 4.4, 9.2): a factory-only class, one with a field that is not exported and an exported
associated function that makes it, is constructed only in its own module: elsewhere its constructor is E-NAM-004,
and the record's correction writes its factory (`Client.create(…)`, `Sqlite.open(…)`, `Ticket.issue(…)`) with the
arguments as written. The kits' handles are declared so, and a program's classes can be (the package
conformance/packages/bad.d2330_factory_only). The guide, the agent documentation and the starters never construct
one of the kits'. Shared with compiler/crates/fortis-types/tests/factory_classes.rs."""
import re
import unittest
import support
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source
from diagnostics_check import apply_edits

# the library's factory-only classes: `Postgres` once the PostgreSQL kit declares its `open` and its private field (X-1407)
KIT_MADE = ("Sqlite", "Postgres", "Client", "Tls", "RunningServer", "Application", "PublicProblem", "Routes", "Authenticator",
            "Shared", "Weak", "Mutex", "MutexGuard", "AtomicInt", "AtomicBool", "File", "Secret", "Sessions", "Router",
            "HttpStatus", "LenientSet", "Mailer", "Outbox")


def check(test, data, expect):
    records = check_source(LIB, data["source"], "factory.ft")
    test.assertEqual(sorted(r["code"] for r in records), sorted(expect["codes"]), records)
    corrections = [r["correction"] for r in records if r.get("correction")]
    if expect["replacement"] is None:
        test.assertEqual(corrections, [], records)
        return
    test.assertEqual(len(corrections), 1, records)
    test.assertEqual(corrections[0]["edits"][0]["replacement"], expect["replacement"])
    fixed = apply_edits(data["source"], corrections[0]["edits"])
    after = check_source(LIB, fixed, "factory.ft")
    # every correction is checked once applied, so none can leave a program that does not check (the reviews of 10
    # December)
    test.assertEqual(sorted(r["code"] for r in after), sorted(expect["after"]), (fixed, after))


def code_lines(path):
    """Each line of Fortis code in `path`, with its number: every line of a module, and of a page each line of a
    `fortis` block that is not a refused example (`// reject`). The prose may name the refused form."""
    lines = path.read_text(encoding="utf-8").split("\n")
    if path.suffix == ".ft":
        yield from enumerate(lines, 1)
        return
    block = None
    for n, line in enumerate(lines, 1):
        if block is None:
            block = [] if line.strip() == "```fortis" else None
        elif line.strip() == "```":
            if not (block and block[0][1].strip().startswith("// reject")):
                yield from block
            block = None
        else:
            block.append((n, line))


class FactoryClasses(unittest.TestCase):
    def test_the_guide_the_agent_documentation_and_the_starters_open_them(self):
        construction = re.compile(r"\b(" + "|".join(KIT_MADE) + r")\s*\(")
        found = []
        for folder in ("docs/guide", "docs/agent", "reference/templates"):
            for path in sorted((support.ROOT / folder).rglob("*")):
                if path.is_file() and path.suffix in (".md", ".ft"):
                    found += [f"{path.relative_to(support.ROOT).as_posix()}:{n}: {line.strip()}"
                              for n, line in code_lines(path) if construction.search(line)]
        self.assertEqual(found, [])

    def test_the_scan_finds_a_construction_in_code_only(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as folder:
            page = Path(folder) / "page.md"
            page.write_text("`Sqlite()` is refused.\n\n```fortis\n// accept\nlet db = Sqlite()\n```\n\n"
                            "```fortis\n// reject: E-NAM-004\nlet db = Sqlite()\n```\n", encoding="utf-8", newline="")
            self.assertEqual([n for n, _ in code_lines(page)], [4, 5])


table_tests(FactoryClasses, "names/factory_classes.json", check)
