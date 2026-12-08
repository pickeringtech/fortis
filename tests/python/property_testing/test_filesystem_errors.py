"""D-1299 to D-1301: OS failures stay inside the host contract."""
import support
import errno
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch, Mock
from interpreter import intrinsics as host
from interpreter.executor import DefectSignal
from interpreter.values import Capability, Failure
from interpreter.test_capabilities import Supplied


class FileSystemErrors(unittest.TestCase):
    def setUp(self):
        self.folder = TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.root = Path(os.path.realpath(self.folder.name))   # a root is canonical (X-1238)
        self.path = host.PathVal('probe')
        self.cap = Capability('fileSystem', state={'root': str(self.root)})
        (self.root / 'probe').write_text('keep', encoding='utf-8', newline='')

    def test_host_refusals_are_not_found(self):
        for error in (errno.EACCES, errno.EROFS, errno.EIO):
            for function, args in ((host.fs_read_text, [self.path]), (host.fs_read_all, [self.path]),
                                   (host.fs_write_all, [self.path, 'x']), (host.fs_open, [self.path]),
                                   (host.fs_create, [self.path])):
                with self.subTest(error=error, function=function.__name__), patch('builtins.open', side_effect=OSError(error, 'refused')):
                    result = function(None, self.cap, args)
                    self.assertIsInstance(result, Failure)
                    self.assertEqual(result.code, 'fs.not_found')

    # Windows removes no name a handle holds open: the interpreter's opens there share no deletion, so the path keeps
    # naming the file it opened (interpreter/winfs.py, D-2108), and the removal is refused (WinError 32; D-2216)
    @unittest.skipIf(os.name == 'nt', 'POSIX removes a name while a handle holds the file open')
    def test_open_keeps_a_handle_when_name_is_removed(self):
        reader = host.fs_open(None, self.cap, [self.path])
        (self.root / 'probe').unlink()
        try:
            self.assertEqual(host.file_read_all(None, reader, []).data, b'keep')
            self.assertEqual(host.file_read_all(None, reader, []).data, b'')
        finally:
            host.file_close(None, reader, [])
        self.assertEqual(host.file_read_all(None, reader, []).code, 'fs.closed')
        host.file_close(None, reader, [])

    def test_handle_errors_are_defects(self):
        for function, mode, args in ((host.file_read_all, 'r', []),
                                    (host.file_write_all, 'w', [host.BytesVal(b'x')])):
            handle = Mock()
            handle.read.side_effect = OSError(errno.EIO, 'refused')
            handle.write.side_effect = OSError(errno.EIO, 'refused')
            value = host.FileVal(handle, mode)
            with self.subTest(mode=mode), self.assertRaises(DefectSignal):
                function(None, value, args)

    def test_subtree_creation_failure_refuses_every_path(self):
        with patch('os.mkdir', side_effect=PermissionError('refused')):   # each directory is made by handle (D-1305)
            sub = host.fs_subtree(None, self.cap, [host.PathVal('sub')])
        self.assertEqual(host.fs_read_text(None, sub, [self.path]).code, 'fs.outside_root')

    def test_failed_allocation_is_cached_and_has_no_fallback(self):
        it = SimpleNamespace()
        with patch.dict(os.environ, {'TMPDIR': str(self.root / 'missing'), 'FORTIS_DEV_ROOT': ''}):
            self.assertIsNone(host._dev_root(it))
            (self.root / 'missing').mkdir()
            self.assertIsNone(host._dev_root(it))
        self.assertEqual(list((self.root / 'missing').iterdir()), [])

    def test_test_folder_allocation_failure_supplies_no_root(self):
        with patch.dict(os.environ, {'TMPDIR': str(self.root / 'missing')}):
            with Supplied([('files', 'FileSystem')], 42) as supplied:
                result = host.fs_read_text(None, supplied.values['files'], [self.path])
                self.assertEqual(result.code, 'fs.outside_root')
        self.assertFalse((self.root / 'missing').exists())

    def test_invalid_explicit_roots_are_not_created(self):
        (self.root / 'dangling').symlink_to(self.root / 'absent')
        for name in ('missing', 'probe', 'dangling'):
            with self.subTest(name=name), patch.dict(os.environ, {'FORTIS_DEV_ROOT': str(self.root / name)}):
                self.assertIsNone(host._dev_root(SimpleNamespace()))
        self.assertFalse((self.root / 'missing').exists())
        self.assertFalse((self.root / 'absent').exists())

    def test_empty_explicit_root_allocates_privately_under_tmpdir(self):
        with patch.dict(os.environ, {'TMPDIR': str(self.root), 'FORTIS_DEV_ROOT': ''}):
            directory = Path(host._dev_root(SimpleNamespace()))
        self.assertEqual(directory.parent, self.root)
        self.assertTrue(directory.name.startswith('fortis-dev-'))
        self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
