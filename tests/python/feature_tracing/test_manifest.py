"""v0.9 R11 (X-1207): the shape of feature tracing's `specs` and `features`, checked by the reference manifest reader
(tests/cases/names/manifest_tracing.json, shared with fortis-names/tests/manifest_tracing.rs)."""
from pathlib import Path
import tempfile
import unittest
from support import table_tests
import project


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / 'project.yaml'
        path.write_text(data['manifest'], encoding='utf-8', newline='')
        if expect['error'] is not None:
            with test.assertRaises(project.ManifestError) as raised:
                project.read_manifest(str(path))
            test.assertIn(expect['error'], str(raised.exception))
            return
        manifest = project.read_manifest(str(path))
    settings = project.trace_settings(manifest)
    test.assertEqual(settings['specs'], expect['specs'])
    test.assertEqual(settings['features'], expect['features'])


class ManifestTracing(unittest.TestCase):
    pass


table_tests(ManifestTracing, 'names/manifest_tracing.json', check)
