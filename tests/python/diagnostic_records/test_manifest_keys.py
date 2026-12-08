"""v0.9 S0: `specs` and `features` are manifest keys, stored raw for feature tracing (X-349, X-1195); every other key
is still refused (tests/cases/names/manifest_keys.json, shared with fortis-names/tests/manifest_keys.rs)."""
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
    for key in ('specs', 'features'):
        test.assertEqual(manifest.get(key), expect[key], key)


class ManifestKeys(unittest.TestCase):
    pass


table_tests(ManifestKeys, 'names/manifest_keys.json', check)
