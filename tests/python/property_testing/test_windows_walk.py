"""D-1783, D-1791, X-1233: the interpreter's Windows opens (interpreter/winfs.py), run on every host against a model
of an NTFS volume, as fortis-runtime's `windows_walk_model` tests the Rust walk. In the model a junction in a directory
above the last name is followed and the last name is opened as itself (FILE_FLAG_OPEN_REPARSE_POINT); a held
directory cannot be renamed or removed (no FILE_SHARE_DELETE); a junction can be put only on an empty directory. A hook
runs before each call, as another process would."""
import support
import os
from pathlib import Path
import ssl
import unittest
from unittest.mock import patch

from interpreter import data, winfs
from interpreter import intrinsics as host

DIR, LINK = winfs.FILE_ATTRIBUTE_DIRECTORY, winfs.FILE_ATTRIBUTE_REPARSE_POINT


class Disk:
    def __init__(self, entries):
        # 'V:\\root\\sub' -> ('dir',) | ('file', text) | ('junction', target) | ('placeholder',), a directory that is a
        # reparse point naming no other entry, as a cloud file's placeholder is
        self.entries = dict(entries)
        self.held, self.log = [], []

    def below(self, d):
        return any(k.startswith(d + '\\') for k in self.entries)

    def rename(self, old, new):
        """Another process renames an entry: refused while a handle without FILE_SHARE_DELETE holds it."""
        if old in self.held or self.below(old) or old not in self.entries:
            return False
        self.entries[new] = self.entries.pop(old)
        return True

    def junction(self, d, target):
        """Another process makes an empty directory a junction; NTFS refuses one that is not empty."""
        if self.entries.get(d) != ('dir',) or self.below(d):
            return False
        self.entries[d] = ('junction', target)
        return True

    def resolve(self, path):
        assert path.startswith('\\\\?\\'), path        # every path the walk names is verbatim
        names = [n for n in path[4:].split('\\') if n]
        at = names[0]
        for name in names[1:-1]:
            at = f'{at}\\{name}'
            while True:
                kind = self.entries.get(at)
                if kind is None or kind[0] == 'file':
                    return None
                if kind[0] in ('dir', 'placeholder'):
                    break
                at = kind[1]
        return at if len(names) == 1 else f'{at}\\{names[-1]}'

    def attributes(self, key):
        kind = self.entries.get(key)
        # as Win32 reports them, through `judged`: only a name surrogate keeps the reparse attribute (D-2108)
        return None if kind is None else {'dir': DIR, 'file': 0x20, 'junction': winfs.judged(DIR | LINK, True),
                                          'placeholder': winfs.judged(DIR | LINK, False)}[kind[0]]


class Volume:
    """winfs's host calls over a Disk."""

    def __init__(self, entries, hook=None):
        self.disk, self.hook, self.handles, self.next = Disk(entries), hook, {}, 100

    def call(self, name):
        if self.hook:
            self.hook(self.disk, name)
        self.disk.log.append(name)

    def open(self, path, access, share, disposition, flags):
        self.call('open')
        key = self.disk.resolve(path)
        kind = None if key is None else self.disk.entries.get(key)
        hold = (access, share, disposition, flags) == winfs.HOLD
        if key is None or (kind is None and disposition == winfs.OPEN_EXISTING):
            raise FileNotFoundError(path)
        if kind is not None and disposition == winfs.CREATE_NEW:
            raise FileExistsError(path)
        if kind is not None and kind[0] != 'file' and not flags & winfs.FILE_FLAG_BACKUP_SEMANTICS:
            raise PermissionError(path)                  # a directory, a junction among them, opens only with it
        if kind is None:
            self.disk.entries[key] = ('file', '')
        self.next += 1
        self.handles[self.next] = key
        if hold:
            assert not share & winfs.FILE_SHARE_DELETE
            self.disk.held.append(key)
        return self.next

    def attributes(self, fd):
        self.call('attributes')
        found = self.disk.attributes(self.handles[fd])
        if found is None:
            raise FileNotFoundError(fd)
        return found

    def entry(self, path):
        self.call('entry')
        key = self.disk.resolve(path)
        return None if key is None else self.disk.attributes(key)

    def mkdir(self, path):
        self.call('mkdir')
        key = self.disk.resolve(path)
        if key is None:
            raise FileNotFoundError(path)
        if key in self.disk.entries:
            raise FileExistsError(path)
        self.disk.entries[key] = ('dir',)

    def truncate(self, fd):
        self.call('truncate')
        self.disk.entries[self.handles[fd]] = ('file', '')

    def close(self, fd):
        key = self.handles.pop(fd)
        if key in self.disk.held:
            self.disk.held.remove(key)


def volume(hook=None):
    """`V:\\root` holding `sub\\data` and an empty `empty`, and `V:\\outside` holding `data`."""
    return Volume({'V:': ('dir',), 'V:\\root': ('dir',), 'V:\\root\\sub': ('dir',), 'V:\\root\\sub\\data': ('file', 'inside'),
                   'V:\\root\\empty': ('dir',), 'V:\\outside': ('dir',), 'V:\\outside\\data': ('file', 'secret')}, hook)


def refused(call):
    try:
        call()
    except winfs.Refused as r:
        return r.code
    return None


def bounded(call):
    """The call on its own thread, so a search that never ends fails the test instead of hanging it."""
    import threading
    box = {}
    worker = threading.Thread(target=lambda: box.setdefault('value', call()), daemon=True)
    worker.start()
    worker.join(timeout=20)
    if worker.is_alive():
        raise AssertionError('the call did not end (D-2104)')
    return box.get('value')


class Walk(unittest.TestCase):
    def untouched(self, v):
        self.assertEqual(v.disk.entries['V:\\outside\\data'], ('file', 'secret'))
        self.assertEqual([k for k in v.disk.entries if k.startswith('V:\\outside\\')], ['V:\\outside\\data'],
                         'nothing was made outside the root')
        self.assertEqual(v.disk.held, [], 'every held directory is released')

    def test_plain_operations_stay_inside(self):
        v = volume()
        fd = winfs.open_read('V:\\root\\sub\\data', host=v)
        self.assertEqual(v.handles[fd], 'V:\\root\\sub\\data')
        fd = winfs.open_write('V:/root/sub/new', host=v)
        self.assertEqual(v.handles[fd], 'V:\\root\\sub\\new')
        winfs.make('V:\\root', 'V:\\root\\made\\deeper', host=v)
        self.assertEqual(v.disk.entries['V:\\root\\made\\deeper'], ('dir',))
        winfs.create_new('V:\\root\\sub\\db', host=v)
        self.assertEqual(v.disk.entries['V:\\root\\sub\\db'], ('file', ''))
        self.assertIsNone(refused(lambda: winfs.create_new('V:\\root\\sub\\data', host=v)), 'an existing file is left')
        self.assertEqual(v.disk.entries['V:\\root\\sub\\data'], ('file', 'inside'))
        self.assertEqual(refused(lambda: winfs.open_read('V:\\root\\sub\\missing', host=v)), winfs.NOT_FOUND)
        self.assertEqual(refused(lambda: winfs.open_read('V:\\root\\sub', host=v)), winfs.NOT_A_FILE)
        self.assertEqual(refused(lambda: winfs.open_read('V:\\root\\sub', 'fs.not_found', host=v)), winfs.NOT_FOUND)
        self.assertEqual(refused(lambda: winfs.open_write('V:\\root\\sub', host=v)), winfs.NOT_FOUND)
        self.assertEqual(refused(lambda: winfs.open_write('V:\\root\\sub\\data\\x', host=v)), winfs.NOT_FOUND)
        self.assertEqual(refused(lambda: winfs.open_write('V:\\root\\missing\\x', host=v)), winfs.NOT_FOUND)
        self.untouched(v)

    def test_a_junction_on_the_way_or_at_the_last_name_is_refused(self):
        v = volume()
        self.assertTrue(v.disk.junction('V:\\root\\empty', 'V:\\outside'))
        for call in (lambda: winfs.open_read('V:\\root\\empty\\data', host=v),
                     lambda: winfs.open_write('V:\\root\\empty\\data', host=v),
                     lambda: winfs.open_write('V:\\root\\empty', host=v),
                     lambda: winfs.open_read('V:\\root\\empty', host=v),
                     lambda: winfs.make('V:\\root', 'V:\\root\\empty\\new', host=v),
                     lambda: winfs.create_new('V:\\root\\empty\\db', host=v)):
            self.assertEqual(refused(call), winfs.OUTSIDE)
        self.untouched(v)

    def test_a_held_directory_cannot_be_swapped_for_a_link(self):
        swapped = []

        def hook(disk, call):
            if call == 'open' and 'V:\\root\\sub' in disk.held and not swapped:
                swapped.append(disk.rename('V:\\root\\sub', 'V:\\root\\sub.moved'))
        v = volume(hook)
        fd = winfs.open_write('V:\\root\\sub\\data', host=v)
        self.assertEqual(swapped, [False], 'the rename of a held directory is refused')
        self.assertEqual(v.handles[fd], 'V:\\root\\sub\\data')
        self.assertEqual(v.disk.entries['V:\\root\\sub\\data'], ('file', ''), 'the file inside is the one written')
        self.untouched(v)

    def test_a_junction_made_during_the_open_is_refused_before_anything_is_written(self):
        for op in (lambda v: winfs.open_read('V:\\root\\empty\\data', host=v),
                   lambda v: winfs.open_write('V:\\root\\empty\\data', host=v)):
            opens = []

            def hook(disk, call):
                if call == 'open':
                    opens.append(call)
                    if len(opens) == 4:          # the volume's root, root and empty are held: the last open
                        disk.junction('V:\\root\\empty', 'V:\\outside')
            v = volume(hook)
            self.assertEqual(refused(lambda: op(v)), winfs.OUTSIDE)
            self.assertNotIn('truncate', v.disk.log, 'nothing is truncated before the checks pass')
            self.untouched(v)

    def test_a_junction_made_while_a_subtree_is_made_is_refused(self):
        v = volume(lambda disk, call: call == 'mkdir' and disk.junction('V:\\root\\empty', 'V:\\outside'))
        self.assertEqual(refused(lambda: winfs.make('V:\\root', 'V:\\root\\empty\\new', host=v)), winfs.OUTSIDE)
        # the residual D-1784 names for macOS, here too: the one call made an empty directory outside
        self.assertEqual(v.disk.entries.get('V:\\outside\\new'), ('dir',))

    def test_a_junction_made_and_removed_around_the_open_is_the_recorded_residual(self):
        """D-1793, pinned so that it is not mistaken for more or less than it is: a junction made on an empty held
        directory just before the last open, and removed before the check after it, is not seen."""
        opens = []

        def hook(disk, call):
            if call == 'open':
                opens.append(call)
                if len(opens) == 4:
                    disk.junction('V:\\root\\empty', 'V:\\outside')
            elif call == 'attributes' and disk.entries['V:\\root\\empty'] != ('dir',):
                disk.entries['V:\\root\\empty'] = ('dir',)
        v = volume(hook)
        fd = winfs.open_read('V:\\root\\empty\\data', host=v)
        self.assertEqual(v.handles[fd], 'V:\\outside\\data')

    def test_a_placeholder_on_the_way_is_walked(self):
        """D-2108: a placeholder directory, on the way or above the root (a user's folder under OneDrive), is walked
        like the directory it is; a junction still leaves the root."""
        v = Volume({'V:': ('dir',), 'V:\\cloud': ('placeholder',), 'V:\\cloud\\root': ('dir',),
                    'V:\\cloud\\root\\synced': ('placeholder',), 'V:\\cloud\\root\\synced\\data': ('file', 'inside'),
                    'V:\\outside': ('dir',), 'V:\\cloud\\root\\link': ('junction', 'V:\\outside')})
        self.assertEqual(v.handles[winfs.open_read('V:\\cloud\\root\\synced\\data', host=v)], 'V:\\cloud\\root\\synced\\data')
        self.assertEqual(v.handles[winfs.open_write('V:\\cloud\\root\\synced\\new', host=v)], 'V:\\cloud\\root\\synced\\new')
        winfs.make('V:\\cloud\\root', 'V:\\cloud\\root\\synced\\made', host=v)
        self.assertEqual(v.disk.entries['V:\\cloud\\root\\synced\\made'], ('dir',))
        self.assertEqual(refused(lambda: winfs.open_write('V:\\cloud\\root\\link\\x', host=v)), winfs.OUTSIDE)
        self.assertEqual(v.disk.held, [])

    def test_a_migration_directory_is_held_while_it_is_listed(self):
        """D-1785: Database.migrate's directory and every directory above it are held, so none can be renamed or made
        a junction's place while it is listed; a junction on the way is refused; close releases them all."""
        v = volume()
        walk = winfs.hold_directory('V:\\root\\sub', host=v)
        self.assertEqual(v.disk.held, ['V:', 'V:\\root', 'V:\\root\\sub'])
        self.assertFalse(v.disk.rename('V:\\root\\sub', 'V:\\root\\sub.moved'))
        walk.close()
        self.assertEqual(v.disk.held, [])
        self.assertTrue(v.disk.junction('V:\\root\\empty', 'V:\\outside'))
        self.assertEqual(refused(lambda: winfs.hold_directory('V:\\root\\empty', host=v)), winfs.OUTSIDE)
        self.assertEqual(v.disk.held, [])

    def test_a_refused_walk_releases_what_it_held(self):
        v = volume()
        self.assertEqual(refused(lambda: winfs.open_read('V:\\root\\sub\\data\\deeper\\x', host=v)), winfs.NOT_FOUND)
        self.assertEqual(v.disk.held, [])
        self.assertEqual(v.handles, {})


class Paths(unittest.TestCase):
    def test_verbatim_paths(self):
        self.assertEqual(winfs.verbatim('C:\\a\\b'), '\\\\?\\C:\\a\\b')
        self.assertEqual(winfs.verbatim('C:/a/b'), '\\\\?\\C:\\a\\b')
        self.assertEqual(winfs.verbatim('\\\\server\\share\\a'), '\\\\?\\UNC\\server\\share\\a')
        self.assertEqual(winfs.verbatim('\\\\?\\C:\\a'), '\\\\?\\C:\\a')

    def test_a_device_path_is_its_volume_or_nothing(self):
        """D-2105: `\\\\.\\C:\\a` is the volume C:'s path in the device namespace, never a share named `.`; a device
        path to anything but a drive or a share has no file system to confine a path to. fortis-runtime's
        `volume_root` reads prefixes the same way."""
        for path, verbatim in (('\\\\.\\C:\\foo', '\\\\?\\C:\\foo'), ('//./C:/foo', '\\\\?\\C:\\foo'),
                               ('\\\\.\\UNC\\server\\share\\a', '\\\\?\\UNC\\server\\share\\a'),
                               ('\\\\?\\UNC\\server\\share\\a', '\\\\?\\UNC\\server\\share\\a')):
            self.assertEqual(winfs.verbatim(path), verbatim, path)
        self.assertEqual(winfs.split('\\\\.\\C:\\foo'), ('\\\\?\\C:\\', ['foo']))
        for path in ('\\\\.\\pipe\\x', '\\\\?\\pipe\\x', '\\\\.\\PhysicalDrive0', '\\\\?\\GLOBALROOT\\Device\\x',
                     '\\\\.\\UNC\\server', '\\\\.\\', '\\\\?\\Volume{0}\\x', '//./nul'):
            self.assertEqual(refused(lambda: winfs.verbatim(path)), winfs.OUTSIDE, path)
            self.assertEqual(refused(lambda: winfs.split(path)), winfs.OUTSIDE, path)

    def test_a_resolved_path_is_a_volume_root_and_names(self):
        self.assertEqual(winfs.split('C:\\a\\b'), ('\\\\?\\C:\\', ['a', 'b']))
        self.assertEqual(winfs.split('C:\\'), ('\\\\?\\C:\\', []))
        self.assertEqual(winfs.split('\\\\server\\share\\a'), ('\\\\?\\UNC\\server\\share\\', ['a']))
        self.assertEqual(winfs.split('\\\\?\\C:\\a\\nul'), ('\\\\?\\C:\\', ['a', 'nul']))
        for path in ('a\\b', '\\a', 'C:a', 'C:\\a\\..\\b', 'C:\\a\\.\\b', ''):
            self.assertEqual(refused(lambda: winfs.split(path)), winfs.OUTSIDE, path)

    def test_attributes_decide_each_step(self):
        self.assertIsNone(winfs.step(DIR))
        self.assertEqual(refused(lambda: winfs.step(DIR | LINK)), winfs.OUTSIDE)
        self.assertEqual(refused(lambda: winfs.step(0x20)), winfs.NOT_FOUND)
        self.assertIsNone(winfs.last(0x20))
        self.assertEqual(refused(lambda: winfs.last(0x20 | LINK)), winfs.OUTSIDE)
        self.assertEqual(refused(lambda: winfs.last(DIR)), winfs.NOT_A_FILE)
        self.assertEqual(refused(lambda: winfs.last(winfs.FILE_ATTRIBUTE_DEVICE, 'fs.not_found')), winfs.NOT_FOUND)
        self.assertEqual(winfs.unopened(None, winfs.NOT_A_FILE), winfs.NOT_FOUND)
        self.assertEqual(winfs.unopened(LINK, winfs.NOT_A_FILE), winfs.OUTSIDE)
        self.assertEqual(winfs.unopened(DIR, winfs.NOT_A_FILE), winfs.NOT_A_FILE)
        self.assertEqual(winfs.HOLD[1] & winfs.FILE_SHARE_DELETE, 0, 'a held directory is never shared for deletion')

    def test_a_path_is_names_below_the_root_on_each_hosts_forms(self):
        """D-2104: a path with a root, a drive or a share of its own is outside, by the host's own rules, before it
        is joined to the root (a join would put it in the root's place)."""
        import ntpath
        import posixpath
        for text in ('Z:missing', 'Z:', 'a:b', 'Z:\\a', 'Z:/a', '\\a', '/a', '\\\\server\\share\\a', '//server/share',
                     '\\\\.\\pipe\\x', '\\\\?\\C:\\a', '..', 'a\\..\\..', 'a/../../b'):
            self.assertIsNone(host._fs_relative(text, ntpath), text)
        for text, norm in (('a', 'a'), ('a/b', 'a\\b'), ('a\\b', 'a\\b'), ('a/../b', 'b'), ('.', '.'), ('ab:c', 'ab:c')):
            self.assertEqual(host._fs_relative(text, ntpath), norm, text)
        for text in ('/a', '..', '../a', 'a/../..'):
            self.assertIsNone(host._fs_relative(text, posixpath), text)
        # on POSIX these are names like any other
        for text in ('Z:missing', '\\a', '\\\\server\\share', 'a\\..\\..'):
            self.assertEqual(host._fs_relative(text, posixpath), text, text)

    def test_the_search_for_an_existing_ancestor_ends(self):
        """D-2104: the search for the longest existing prefix ends at a volume's root, even one that is not there
        (a missing drive, whose split makes no progress: `Z:` splits to `Z:`), instead of repeating forever."""
        import ntpath
        import posixpath
        nothing = lambda path: False
        for p, path in ((ntpath, 'Z:missing'), (ntpath, 'Z:\\a\\b'), (ntpath, '\\\\server\\share\\a'), (posixpath, '/a/b')):
            self.assertEqual(bounded(lambda: host._fs_existing(path, p, nothing)), (None, None), path)
        only_root = lambda path: path in ('C:\\root', 'C:\\')
        self.assertEqual(host._fs_existing('C:\\root\\a\\b', ntpath, only_root), ('C:\\root', ['b', 'a']))
        self.assertEqual(host._fs_existing('/r/a', posixpath, lambda path: path == '/r'), ('/r', ['a']))

    def test_only_a_name_surrogate_leaves_the_root(self):
        """D-2108, as fortis-runtime's test of the same name: winnt.h's symbolic-link (0xA000000C) and mount-point
        (0xA0000003) tags are name surrogates; a cloud placeholder (0x9000001A), a deduplicated file (0x80000013) and
        a WOF-compressed file (0x80000017) are not, and are judged as the file or directory they are."""
        surrogate = lambda tag: bool(tag & winfs.NAME_SURROGATE)
        for tag in (0xA000000C, 0xA0000003):
            self.assertEqual(refused(lambda: winfs.step(winfs.judged(DIR | LINK, surrogate(tag)))), winfs.OUTSIDE)
            self.assertEqual(refused(lambda: winfs.last(winfs.judged(0x20 | LINK, surrogate(tag)))), winfs.OUTSIDE)
        for tag in (0x9000001A, 0x80000013, 0x80000017):
            self.assertIsNone(winfs.step(winfs.judged(DIR | LINK, surrogate(tag))))
            self.assertIsNone(winfs.last(winfs.judged(0x20 | LINK, surrogate(tag))))
        self.assertEqual(winfs.LAST_SHARE & winfs.FILE_SHARE_DELETE, 0, 'an opened last name is never shared for deletion')

    def test_win32_reads_the_tag_and_opens_a_placeholder_through_its_filter(self):
        """D-2108: Win32's own calls, with os.fstat and os.lstat answering as Windows would. A placeholder file opened
        as itself is opened again, by path and through its filter, and the first handle closed; a link is not."""
        from types import SimpleNamespace
        entries = {'P': (0x20 | LINK, 0x9000001A), 'L': (0x20 | LINK, 0xA000000C), 'F': (0x20, 0), 'D': (DIR | LINK, 0x9000001A)}
        w = object.__new__(winfs.Win32)
        w.paths, calls, closed = {}, [], []

        def fake_open(path, access, share, disposition, flags):
            calls.append((path, flags))
            fd = 1000 + len(calls)
            w.paths[fd] = path
            return fd
        stat = lambda path: SimpleNamespace(st_file_attributes=entries[path][0], st_reparse_tag=entries[path][1])
        with patch.object(w, '_open', side_effect=fake_open), \
                patch.object(winfs.os, 'fstat', side_effect=lambda fd: stat(w.paths[fd])), \
                patch.object(winfs.os, 'lstat', side_effect=stat), \
                patch.object(winfs.os, 'close', side_effect=closed.append):
            last = winfs.FILE_FLAG_OPEN_REPARSE_POINT
            fd = w.open('P', winfs.GENERIC_READ, winfs.LAST_SHARE, winfs.OPEN_EXISTING, last)
            self.assertEqual(calls, [('P', last), ('P', 0)], 'opened again through its filter')
            self.assertEqual(closed, [1001])
            self.assertEqual(w.attributes(fd), 0x20)
            for name in ('L', 'F'):
                calls.clear()
                fd = w.open(name, winfs.GENERIC_READ, winfs.LAST_SHARE, winfs.OPEN_EXISTING, last)
                self.assertEqual(calls, [(name, last)], name)
            self.assertEqual(w.attributes(fd), 0x20)
            calls.clear()
            fd = w.open('D', *winfs.HOLD[:3], winfs.HOLD[3])
            self.assertEqual(len(calls), 1, 'a held directory is never opened again')
            self.assertEqual(w.attributes(fd), DIR)
            self.assertEqual(w.entry('L'), 0x20 | LINK)
            self.assertEqual(w.entry('P'), 0x20)

    def test_this_host_has_the_calls_only_on_windows(self):
        self.assertEqual(winfs.supported(), os.name == 'nt')


class Dispatch(unittest.TestCase):
    """On Windows the FileSystem opens and the SQLite adapter's creation are winfs's, with their failures' codes."""

    def test_filesystem_opens_go_through_winfs_on_windows(self):
        v = volume()
        with patch.object(host, '_fs_windows', return_value=True), patch.object(winfs, 'Win32', return_value=v):
            self.assertEqual(v.handles[host._fs_open_read('V:\\root\\sub\\data')], 'V:\\root\\sub\\data')
            self.assertEqual(v.handles[host._fs_open_write('V:\\root\\sub\\new')], 'V:\\root\\sub\\new')
            host._fs_make('V:\\root', 'V:\\root\\made')
            self.assertEqual(v.disk.entries['V:\\root\\made'], ('dir',))
            v.disk.junction('V:\\root\\empty', 'V:\\outside')
            with self.assertRaises(host._Refused) as caught:
                host._fs_open_write('V:\\root\\empty\\data')
            self.assertEqual(caught.exception.code, 'fs.outside_root')
            with self.assertRaises(host._Refused) as caught:
                host._fs_open_read('V:\\root\\sub', 'fs.not_found')
            self.assertEqual(caught.exception.code, 'fs.not_found')

    def test_the_adapter_creates_through_winfs_on_windows(self):
        v = volume()
        with patch.object(data, 'windows_host', return_value=True), patch.object(winfs, 'Win32', return_value=v):
            data.create_file('V:\\root\\sub\\db')
            self.assertEqual(v.disk.entries['V:\\root\\sub\\db'], ('file', ''))
            v.disk.junction('V:\\root\\empty', 'V:\\outside')
            with self.assertRaises(OSError):
                data.create_file('V:\\root\\empty\\db')
        Walk.untouched(self, v)

    def test_tls_reads_copies_of_the_checked_files(self):
        tls = support.ROOT / 'tests' / 'fixtures' / 'tls'
        pairs = ((tls / 'server.pem', tls / 'server.key'), (tls / 'server.pem', tls / 'untrusted.key'))
        for (certificate, key), loads in zip(pairs, (True, False)):
            fds = [os.open(certificate, os.O_RDONLY), os.open(key, os.O_RDONLY)]
            try:
                ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                if loads:
                    host._tls_load_copies(ctx, fds)
                else:
                    with self.assertRaises(ssl.SSLError):     # a key that is not the certificate's
                        host._tls_load_copies(ctx, fds)
            finally:
                for fd in fds:
                    os.close(fd)


if __name__ == '__main__':
    unittest.main()
