import support
import os
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from interpreter.values import Capability
from interpreter.intrinsics import _fs_resolve, PathVal

def check(self, data, expected):
    with TemporaryDirectory() as root, TemporaryDirectory() as outside:
        root = os.path.realpath(root)                      # a root is canonical (X-1238)
        r = Path(root)
        (r / 'sub').mkdir()
        (r / 'outside').symlink_to(outside, target_is_directory=True)
        (r / 'inside').symlink_to(r / 'sub', target_is_directory=True)
        (r / 'dangling').symlink_to(Path(outside) / 'missing', target_is_directory=True)
        (r / 'dangling_in').symlink_to(r / 'missing')    # its target would be inside the root (D-1303)
        _, err = _fs_resolve(Capability('fileSystem', state={'root':root}), PathVal(data['path']))
        self.assertEqual(err is None, expected['allowed'])
        if err is not None: self.assertEqual(err.code, 'fs.outside_root')

class Confinement(unittest.TestCase):
    @support.forall(lambda r: '/'.join(r.choice(['child', 'leaf', '..', '.']) for _ in range(r.randrange(1, 20))))
    def test_resolved_paths_are_confined_and_idempotent(self, path):
        with TemporaryDirectory() as root:
            root = os.path.realpath(root)
            cap = Capability('fileSystem', state={'root': root})
            resolved, err = _fs_resolve(cap, PathVal(path))
            if err is None:
                relative = Path(resolved).relative_to(Path(root).resolve()).as_posix()   # a Fortis path (D-2200)
                self.assertEqual(_fs_resolve(cap, PathVal(relative)), (resolved, None))

support.table_tests(Confinement, 'testing/confinement.json', check)
