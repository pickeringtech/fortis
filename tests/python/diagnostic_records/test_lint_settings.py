"""Project lint validation and flag precedence, shared with Rust (X-825, X-826)."""
import tempfile
import unittest
from pathlib import Path
from support import table_tests
import project, resolve, parser
from support import ROOT
from checker import check as checker
from checker import api

def check(test, data, expect):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / 'project.yaml'
        path.write_text('name: shop\nversion: 1.0.0\n' + data['manifest'], encoding='utf-8', newline='')
        for file, source in data.get('files', {}).items():
            target = Path(directory) / file
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(source, encoding='utf-8', newline='')
        try:
            manifest = project.read_manifest(str(path))
            opts, _ = api.options(data.get('flags', []))
            opts = opts.with_project(project.lint_settings(manifest))
        except project.ManifestError as error:
            record = resolve.manifest_record(error, str(path))
            test.assertEqual(record['code'], expect['code'])
            test.assertIn('lint', record['message'])
        else:
            if 'files' in data:
                rec = parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf'))
                ps = resolve.PackageSet(directory, directory, rec)
                options, _ = api.options(data.get('flags', []))
                records = checker.check_package(ps, options)
                test.assertEqual(sorted([[r['code'], r['severity']] for r in records]), sorted(expect['diagnostics']), records)
            else:
                test.assertEqual([opts.strict, opts.local], expect['settings'])

class LintSettings(unittest.TestCase):
    pass
table_tests(LintSettings, 'names/lint_settings.json', check)
