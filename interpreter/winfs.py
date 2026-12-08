"""Opens that follow no link on Windows (D-1783, D-1791; X-1233): the interpreter's counterpart of fortis-runtime's
`windows_walk`, for the FileSystem capability (intrinsics.py) and the reference SQLite adapter (data.py).

Python's `dir_fd` and `O_NOFOLLOW` are POSIX only, so a resolved path is walked by name from its volume's root, and
every directory on the way stays open until the operation ends. Each is opened as itself (FILE_FLAG_OPEN_REPARSE_POINT,
with FILE_FLAG_BACKUP_SEMANTICS so that a directory opens), for listing, and shared without FILE_SHARE_DELETE, so while
it is held no other process can rename it, remove it or put a link in its place. A reparse point that names another
entry (a name surrogate: a symbolic link, a junction, a mount point) is refused as leaving the root; any other (a cloud
file's placeholder, a deduplicated or compressed file) is the file or directory it is, served by its filter (D-2108).
The last name is opened as itself too, never followed. NTFS gives a reparse point only to an
empty directory, so a held directory that holds the next held one cannot become a junction; the last one can. After
the last open every held directory is therefore checked again, through its handle and at its path, and a file being
written is truncated only after that. A junction made and removed again between the open and that check is not seen
(D-1793). Every path is used in its verbatim form (`\\\\?\\C:\\...`), so no name is read as a device such as `nul`.

The calls are Python's own: `_winapi.CreateFile` (the binding subprocess and multiprocessing use), `msvcrt` to give
the handle a descriptor, `os.fstat` and `os.lstat` for attributes. The walk takes them as a `host`, so it is
unit-tested on any host against a model of a volume (tests/python/property_testing/test_windows_walk.py).
"""
import ntpath
import os

# CreateFileW's arguments and the attributes a handle reports (winnt.h, fileapi.h)
GENERIC_READ = 0x80000000
GENERIC_WRITE = 0x40000000
FILE_READ_ATTRIBUTES = 0x80
FILE_SHARE_READ = 0x1
FILE_SHARE_WRITE = 0x2
FILE_SHARE_DELETE = 0x4
CREATE_NEW = 1
OPEN_EXISTING = 3
OPEN_ALWAYS = 4
FILE_FLAG_BACKUP_SEMANTICS = 0x02000000
FILE_FLAG_OPEN_REPARSE_POINT = 0x00200000
FILE_ATTRIBUTE_DIRECTORY = 0x10
FILE_ATTRIBUTE_DEVICE = 0x40
FILE_ATTRIBUTE_REPARSE_POINT = 0x400

# A held directory: listed, so its share mode binds other opens; shared for reading and writing, never for deletion,
# so it cannot be renamed or removed; opened as itself even when it is a reparse point, and as a directory.
HOLD = (GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
# The last name: opened as itself, and shared as Python's own opens share a file, never for deletion, so while it is
# open no other process can rename it, remove it or put a link in its place (D-2106, D-2108).
LAST_SHARE = FILE_SHARE_READ | FILE_SHARE_WRITE
# The bit of a reparse tag that says the reparse point names another entry (IsReparseTagNameSurrogate).
NAME_SURROGATE = 0x20000000


def judged(attributes: int, name_surrogate: bool) -> int:
    """The attributes the walk judges an entry by (D-2108): a reparse point that names another entry, a name surrogate
    (a symbolic link, a junction, a mount point), keeps FILE_ATTRIBUTE_REPARSE_POINT and leaves the root; any other (a
    cloud file's placeholder, a deduplicated or compressed file) is the entry itself, served by its file-system filter,
    and is judged as the plain file or directory it is. fortis-runtime's `windows_walk::judged` is the same."""
    return attributes if name_surrogate else attributes & ~FILE_ATTRIBUTE_REPARSE_POINT

OUTSIDE, NOT_FOUND, NOT_A_FILE = "fs.outside_root", "fs.not_found", "fs.not_a_file"


class Refused(Exception):
    """A confined open's refusal, carrying the operation's failure code."""
    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


def supported() -> bool:
    """Whether this host has the calls (Windows)."""
    try:
        import _winapi  # noqa: F401
        import msvcrt  # noqa: F401
    except ImportError:
        return False
    return True


def _volume(rest: str) -> bool:
    """Whether the text after a `\\\\?\\` or `\\\\.\\` prefix names a volume's file system: a drive (`C:`) or a share
    (`UNC\\server\\share`). Every other name there is a device (a pipe, a physical drive, `GLOBALROOT`), which has no
    file system to confine a path to."""
    head = rest.split("\\", 1)[0]
    return (len(head) == 2 and head[0].isascii() and head[0].isalpha() and head[1] == ":") or \
        (head.upper() == "UNC" and len([n for n in rest.split("\\")[1:3] if n]) == 2)


def verbatim(path: str) -> str:
    """An absolute Windows path in its verbatim form: `\\\\?\\C:\\a`, or `\\\\?\\UNC\\server\\share\\a` for a share. A
    device-namespace path (`\\\\.\\C:\\a`, `\\\\.\\UNC\\server\\share\\a`) is the same volume's, never a share named `.`,
    and a verbatim or device path to anything but a drive or a share leaves the root (D-2105)."""
    path = path.replace("/", "\\")
    for prefix in ("\\\\?\\", "\\\\.\\"):
        if path.startswith(prefix):
            if not _volume(path[len(prefix):]):
                raise Refused(OUTSIDE)
            return "\\\\?\\" + path[len(prefix):]
    if path.startswith("\\\\"):
        return "\\\\?\\UNC\\" + path[2:]
    return "\\\\?\\" + path


def split(path: str):
    """(the root of the volume an absolute, resolved path is on, the names below it), both verbatim. Anything else (no
    drive, no root, `.` or `..`) leaves the root."""
    drive, _ = ntpath.splitdrive(path)
    if not drive or not ntpath.isabs(path):
        raise Refused(OUTSIDE)
    drive, rest = ntpath.splitdrive(verbatim(path))
    if not drive or not rest.startswith("\\"):
        raise Refused(OUTSIDE)
    names = [n for n in rest.split("\\") if n]
    if any(n in (".", "..") for n in names):
        raise Refused(OUTSIDE)
    return drive + "\\", names


def step(attributes: int) -> None:
    """A step of the walk: a directory, and no reparse point."""
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT:
        raise Refused(OUTSIDE)
    if not attributes & FILE_ATTRIBUTE_DIRECTORY:
        raise Refused(NOT_FOUND)


def last(attributes: int, not_a_file: str = NOT_A_FILE) -> None:
    """The last name, opened: no reparse point, and a file, not a directory or a device."""
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT:
        raise Refused(OUTSIDE)
    if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE):
        raise Refused(not_a_file)


def unopened(entry, directory: str) -> str:
    """Why an open failed, from what is at its path (None: nothing): a reparse point leaves the root; a directory is
    `directory`'s failure; anything else is not found."""
    if entry is not None and entry & FILE_ATTRIBUTE_REPARSE_POINT:
        return OUTSIDE
    if entry is not None and entry & FILE_ATTRIBUTE_DIRECTORY:
        return directory
    return NOT_FOUND


class Win32:
    """Windows's calls, through Python's own bindings (no ctypes)."""

    def __init__(self):
        import _winapi
        import msvcrt
        self._winapi, self._msvcrt = _winapi, msvcrt
        self.paths = {}

    def _open(self, path, access, share, disposition, flags) -> int:
        w = self._winapi
        handle = w.CreateFile(path, access, share, w.NULL, disposition, flags, w.NULL)
        try:
            fd = self._msvcrt.open_osfhandle(handle, os.O_NOINHERIT)
        except BaseException:
            w.CloseHandle(handle)
            raise
        self.paths[fd] = path
        return fd

    def open(self, path, access, share, disposition, flags) -> int:
        """The entry, opened. The last name (no FILE_FLAG_BACKUP_SEMANTICS), opened as itself, is opened again by path
        through its filter when it is a reparse point that names no other entry (a placeholder, a deduplicated file),
        whose own data is not the file's; the first handle, unshared for deletion, keeps the path naming it (D-2108)."""
        fd = self._open(path, access, share, disposition, flags)
        if flags & FILE_FLAG_BACKUP_SEMANTICS or not os.fstat(fd).st_file_attributes & FILE_ATTRIBUTE_REPARSE_POINT \
                or self._surrogate(path):
            return fd
        try:
            return self._open(path, access, share, OPEN_EXISTING, flags & ~FILE_FLAG_OPEN_REPARSE_POINT)
        finally:
            self.close(fd)

    @staticmethod
    def _surrogate(path) -> bool:
        """Whether the entry at `path` (os.lstat opens a reparse point as itself) is a name surrogate."""
        return bool(os.lstat(path).st_reparse_tag & NAME_SURROGATE)

    def attributes(self, fd) -> int:
        """The handle's attributes, as `judged` reads them. os.fstat gives no reparse tag, so it is read at the path
        the handle was opened by, which names that entry while it is held or open unshared for deletion."""
        attributes = os.fstat(fd).st_file_attributes
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT:
            return judged(attributes, self._surrogate(self.paths[fd]))
        return attributes

    def entry(self, path):
        """The attributes of the entry at `path` itself, as `judged` reads them, or None."""
        try:
            st = os.lstat(path)
        except OSError:
            return None
        return judged(st.st_file_attributes, bool(st.st_reparse_tag & NAME_SURROGATE))

    def mkdir(self, path) -> None:
        os.mkdir(path)

    def truncate(self, fd) -> None:
        os.ftruncate(fd, 0)

    def close(self, fd) -> None:
        self.paths.pop(fd, None)
        os.close(fd)


class Walk:
    """The directories from a volume's root through `names`, each held (HOLD) until `close`."""

    def __init__(self, host, volume: str, names=()):
        self.host, self.held = host, []
        try:
            self._hold(volume)
            for name in names:
                self.enter(name)
        except BaseException:
            self.close()
            raise

    def below(self, name: str) -> str:
        return ntpath.join(self.held[-1][0], name)

    def _hold(self, path: str) -> None:
        try:
            fd = self.host.open(path, *HOLD)
        except OSError:
            raise Refused(unopened(self.host.entry(path), NOT_FOUND)) from None
        self.held.append((path, fd))                # released by close, whatever the check finds
        try:
            attributes = self.host.attributes(fd)
        except OSError:
            raise Refused(NOT_FOUND) from None
        step(attributes)

    def enter(self, name: str) -> None:
        """The directory `name` below the last held one, held; a reparse point there leaves the root."""
        self._hold(self.below(name))

    def make(self, name: str) -> None:
        """An entry already there is entered, which refuses a reparse point; a missing one is made by path and entered,
        and every held directory is checked again, since that one call follows a junction made meanwhile above it."""
        path = self.below(name)
        if self.host.entry(path) is None:
            try:
                self.host.mkdir(path)
            except FileExistsError:
                pass
            except OSError:
                raise Refused(NOT_FOUND) from None
        self._hold(path)
        self.recheck()

    def recheck(self) -> None:
        """Every held directory is still a directory and no reparse point, through its handle and at its path."""
        for path, fd in self.held:
            try:
                held = self.host.attributes(fd)
            except OSError:
                raise Refused(OUTSIDE) from None
            named = self.host.entry(path)
            if named is None:
                raise Refused(OUTSIDE)
            try:
                step(held)
                step(named)
            except Refused:
                raise Refused(OUTSIDE) from None

    def close(self) -> None:
        for _, fd in reversed(self.held):
            self.host.close(fd)
        self.held = []



def _host(host):
    return Win32() if host is None else host


def open_read(resolved: str, not_a_file: str = NOT_A_FILE, host=None) -> int:
    """A descriptor for the file at the resolved path, opened as itself for reading."""
    host = _host(host)
    volume, names = split(resolved)
    if not names:
        raise Refused(not_a_file)
    walk = Walk(host, volume, names[:-1])
    try:
        path = walk.below(names[-1])
        try:
            fd = host.open(path, GENERIC_READ, LAST_SHARE, OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT)
        except OSError:
            raise Refused(unopened(host.entry(path), not_a_file)) from None
        try:
            last(host.attributes(fd), not_a_file)
            walk.recheck()
        except BaseException:
            host.close(fd)
            raise
        return fd
    finally:
        walk.close()


def open_write(resolved: str, host=None) -> int:
    """A descriptor for the file at the resolved path, opened as itself for writing, made when missing, and truncated
    only once every check has passed, so a file the checks refuse keeps its contents."""
    host = _host(host)
    volume, names = split(resolved)
    if not names:
        raise Refused(NOT_FOUND)
    walk = Walk(host, volume, names[:-1])
    try:
        path = walk.below(names[-1])
        try:
            fd = host.open(path, GENERIC_WRITE | FILE_READ_ATTRIBUTES, LAST_SHARE, OPEN_ALWAYS, FILE_FLAG_OPEN_REPARSE_POINT)
        except OSError:
            raise Refused(unopened(host.entry(path), NOT_FOUND)) from None
        try:
            last(host.attributes(fd), NOT_FOUND)
            walk.recheck()
            host.truncate(fd)
        except BaseException:
            host.close(fd)
            raise
        return fd
    finally:
        walk.close()


def make(root: str, resolved: str, host=None) -> None:
    """The directories of the resolved path below the canonical root, each made if missing and then entered."""
    host = _host(host)
    root_volume, root_names = split(root)
    volume, names = split(resolved)
    same = ntpath.normcase(root_volume) == ntpath.normcase(volume) and \
        [ntpath.normcase(n) for n in names[:len(root_names)]] == [ntpath.normcase(n) for n in root_names]
    if not same:
        raise Refused(OUTSIDE)
    walk = Walk(host, volume, names[:len(root_names)])
    try:
        for name in names[len(root_names):]:
            walk.make(name)
        walk.recheck()
    finally:
        walk.close()


def hold_directory(resolved: str, host=None) -> Walk:
    """The directory at the resolved path and every directory above it, held until the walk's `close`, so that its
    path names it while it is listed (Database.migrate's directory, D-1785)."""
    volume, names = split(resolved)
    return Walk(_host(host), volume, names)


def create_new(path: str, host=None) -> None:
    """The file at `path` made empty when nothing is there, without following a link on the way (data.create_file's
    Windows form). An entry already there is left as it is: the adapter's regular-file check refuses a planted link."""
    host = _host(host)
    volume, names = split(path)
    if not names:
        raise Refused(NOT_FOUND)
    walk = Walk(host, volume, names[:-1])
    try:
        try:
            fd = host.open(walk.below(names[-1]), GENERIC_WRITE | FILE_READ_ATTRIBUTES, LAST_SHARE, CREATE_NEW,
                           FILE_FLAG_OPEN_REPARSE_POINT)
        except FileExistsError:
            return
        except OSError:
            raise Refused(NOT_FOUND) from None
        try:
            walk.recheck()
        finally:
            host.close(fd)
    finally:
        walk.close()
