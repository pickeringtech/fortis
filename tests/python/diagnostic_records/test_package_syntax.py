"""D-1757 (X-1226), D-1767: a package module is judged as a lone file is, on both checkers, however it is reached:
its modifiers (E-SYN-014), operator families (E-SYN-004), interpolation holes, `;` (E-SYN-001) and parse failures, each
record with the file's fields and correction, one record per module in package and module order
(tests/cases/names/package_syntax.json, shared with fortis-names' tests/package_syntax.rs)."""
import os
from pathlib import Path
import tempfile
import unittest
from support import ROOT, table_tests
import parser
import project
import resolve

REC = parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf"))


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder) / 'shop'
        (root / 'src').mkdir(parents=True)
        (root / 'project.yaml').write_text(data['manifest'], encoding='utf-8', newline='')
        for name, text in data['files'].items():
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            (root / name).write_text(text, encoding='utf-8', newline='')
        # `projection: run` loads the package as `run` and `build` do, without its test syntax (D-1767)
        with project.with_test_modules(data.get('projection') != 'run'):
            records = [r for r in resolve.PackageSet(str(root), folder, REC).run() if r['code'].startswith('E-SYN')]
    got = [{"code": r['code'], "file": r['file'][r['file'].index('shop/') + 5:], "line": r['line'], "column": r['column'],
            "found": r['fields']['found_token'],
            "replacement": r['correction']['edits'][0]['replacement'] if r.get('correction') else None} for r in records]
    test.assertEqual(got, expect['records'])
    for r in records:
        for e in (r.get('correction') or {}).get('edits', []):
            test.assertEqual(e['file'], r['file'])


class PackageSyntax(unittest.TestCase):
    pass


table_tests(PackageSyntax, 'names/package_syntax.json', check)
