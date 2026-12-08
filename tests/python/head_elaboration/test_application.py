"""Platform 2.3: the `application` head's schema and elaboration (checker/heads.py; v0.3 R2, X-895), over the case
table fortis-di's `application` module runs too."""
import unittest

from support import table_tests
from checker import heads


def check(test, source, expect):
    e = heads.elaborate(source)
    test.assertEqual([[p["code"], p["line"], p["column"], p["fields"]["entry"]] for p in e.problems], expect["problems"])
    for p in e.problems:
        test.assertEqual(p["rule"], heads.RULE)
    lines = source.split("\n")
    if expect["class"] is None:
        test.assertEqual(e.text, source)
        test.assertIsNone(e.origins)
        return
    out = e.text.split("\n")
    # the five kit imports come first, then the module as written, then the class
    test.assertEqual(out[:5], [f"import fortis.host as {heads.HOST_ALIAS}", f"import fortis.runtime as {heads.RUNTIME_ALIAS}",
                               f"import fortis.security as {heads.SECURITY_ALIAS}",
                               f"import fortis.http.client as {heads.CLIENT_ALIAS}", f"import fortis.http.server as {heads.SERVER_ALIAS}"])
    test.assertEqual(out[5:5 + len(lines)], lines)
    test.assertEqual(out[5 + len(lines):], expect["class"])
    test.assertEqual(e.source_lines, len(lines) + 5)
    test.assertEqual(e.origins[5:5 + len(lines)], list(range(1, len(lines) + 1)))
    test.assertEqual(e.origins[5 + len(lines) + 1], expect["origins"]["class"])
    test.assertEqual(e.origins[5 + len(lines) + 2], expect["origins"]["run"])


class Application(unittest.TestCase):
    def test_p23_head_of_a_tree_matches_the_text(self):
        # the validator reads the head back from the parse tree as the elaboration read it from the text
        import lexer
        import parser as fparser
        import os
        rec = fparser.load_grammar(os.path.join(heads.ROOT, "reference", "grammar", "fortis.ebnf"))
        src = "application Shop {\n    state: Ledger\n    routes: [\n        Ledger.total,\n        about,\n    ]\n    readiness: [Ledger.ready]\n}\n"
        h, problems = heads.heads_of_tree(rec.parse(lexer.lex(src), "module"))[0]
        self.assertEqual(problems, [])
        self.assertEqual((h.name, h.state.text, [r.text for r in h.routes], [r.text for r in h.readiness]), ("Shop", "Ledger", ["Ledger.total", "about"], ["Ledger.ready"]))
        self.assertEqual([(r.line, r.col) for r in h.routes], [(4, 9), (5, 9)])


table_tests(Application, "heads/application.json", check)


def readiness(test,source,fields):
    import tempfile
    from pathlib import Path
    if isinstance(source, dict):
        with tempfile.TemporaryDirectory(prefix='fortis-ready-') as directory:
            root = Path(directory)
            for name, content in source['files'].items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(content, encoding="utf-8", newline="")
            main = root / 'src/main.ft'
            main.write_text(source['source'], encoding="utf-8", newline="")
            text, origins = heads.database_readiness(source['source'], str(main))
        source = source['source']
    else:
        text,origins=heads.database_readiness(source)
    if not fields:
        test.assertEqual(text,source);test.assertIsNone(origins)
    else:
        test.assertIn('=> '+' && '.join('self.'+f+'.reachable()' for f in fields),text)
        test.assertEqual(len(text.split('\n')),len(origins))
        test.assertEqual(heads.database_readiness(text),(text,None))


table_tests(Application,'heads/database_readiness.json',readiness)
