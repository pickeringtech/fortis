"""X-1298: the lockfile's text is read by the one table of what a line, a blank and a character are (characters.py):
a control character, and a key or a package written twice, are refused with a record at their line
(tests/cases/names/lockfile_text.json, shared with fortis-names/tests/lockfile_text.rs)."""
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
    test.assertEqual([[r['code'], r['line'], r['message']] for r in records], expect)


class LockfileText(unittest.TestCase):
    pass


table_tests(LockfileText, 'names/lockfile_text.json', check)
