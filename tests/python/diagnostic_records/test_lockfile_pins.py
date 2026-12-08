"""D-2039 (X-1297): a lockfile's pins verify the build, not the text, and stop no reading; a lockfile whose text cannot
be read stops every one. `package_lock.is_pin` tells them apart (tests/cases/names/lockfile_pins.json, shared with
fortis-names/tests/lockfile_pins.rs)."""
from pathlib import Path
import tempfile
import unittest
from support import table_tests
import package_lock


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        directory = Path(folder)
        (directory / 'src').mkdir()
        (directory / 'project.yaml').write_text('name: app\nversion: 1\n', encoding='utf-8', newline='')
        (directory / 'fortis.lock').write_bytes(data['lock'].encode('utf-8'))
        records = package_lock.load_records(directory, directory.parent, 'packages', False)
    test.assertEqual([[r['code'], r['line'], package_lock.is_pin(r)] for r in records], expect)


class LockfilePins(unittest.TestCase):
    def test_a_differing_digest_is_a_pin(self):
        self.assertTrue(package_lock.is_pin({'code': 'E-NAM-021', 'message': 'the digest of the compiler differs from the lockfile: found a, pinned b'}))


table_tests(LockfilePins, 'names/lockfile_pins.json', check)
