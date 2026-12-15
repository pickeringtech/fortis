"""The files an application serves (the head's `files:`; Platform 2.3, 4.2; X-1366), the peer of
`fortis-runtime/src/files.rs`, step for step: reading the folder, once, before the program starts (`read`), and the fixed
table a request is looked up in (`Table`). A request names a path and never a file: nothing here opens a file for one.
The case table `tests/cases/http/files.json` drives every host."""
from __future__ import annotations

import contextlib
import hashlib
import os
import stat
from dataclasses import dataclass
from typing import Dict, List, Optional, Tuple

from interpreter import dispatch as d
from interpreter import jsonwire, web

LABEL = "files"                    # the route label of every file and redirect: never the path
MAX_FILES = 10_000
MAX_BYTES = 256 * 1024 * 1024
WELL_KNOWN = ".well-known"         # the one folder whose name may start with `.`, directly inside (RFC 8615)
INDEX = "index.html"
NOT_FOUND = "404.html"
A_PACKAGE = "it holds a project.yaml, so it is a package and its source would be published"
A_LINK = "it is a symbolic link, which is never followed: copy what it leads to"


class Fault(Exception):
    """Why a folder cannot be served: the path at fault, from beside project.yaml, and the reason."""

    def __init__(self, path: str, reason: str):
        super().__init__(f"{path}: {reason}")
        self.path, self.reason = path, reason

    def message(self, folder: str) -> str:
        """The message of the record that stops the run or the test (`E-APP-001`)."""
        return f'the folder of `files: "{folder}"` cannot be served: {self.path}: {self.reason} (Platform 4.2; X-1366)'


class _Held:
    """A folder held by its handle, each name in it opened from there through no link, as the confined `FileSystem` opens one
    (intrinsics' `_fs_enter` and `_fs_open_at`; D-1305, D-1785). Windows has no such handles: there interpreter/winfs.py
    holds the directory, which nobody can then rename, and opens each file by the walk that refuses a link (D-1783)."""

    def __init__(self, path: str, fd=None):
        from interpreter import intrinsics, winfs
        self.ix, self.path, self.windows = intrinsics, path, intrinsics._fs_windows()
        if self.windows:
            self.walk = winfs.hold_directory(path)
        else:
            self.fd = intrinsics._fs_walk(intrinsics._fs_names(path)) if fd is None else fd

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.walk.close() if self.windows else os.close(self.fd)

    def names(self) -> List[str]:
        if self.windows:
            return os.listdir(self.path)
        listing = os.open(".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=self.fd)
        try:
            return os.listdir(listing)
        finally:
            os.close(listing)

    def look(self, name: str):
        """What the entry is, itself and not what it leads to: ("link" | "folder" | "file" | "other")."""
        at = os.path.join(self.path, name)
        mode = (os.lstat(at) if self.windows else os.stat(name, dir_fd=self.fd, follow_symlinks=False)).st_mode
        if stat.S_ISLNK(mode) or self.windows and os.path.isjunction(at):     # Python calls a junction a directory
            return "link"
        return "folder" if stat.S_ISDIR(mode) else "file" if stat.S_ISREG(mode) else "other"

    def enter(self, name: str) -> "_Held":
        return _Held(os.path.join(self.path, name), None if self.windows else self.ix._fs_enter(self.fd, name))

    def open(self, name: str) -> int:
        return self.ix._fs_open_read(os.path.join(self.path, name)) if self.windows else self.ix._fs_open_at(self.fd, name)


@contextlib.contextmanager
def _naming(path: str):
    """A refusal of the confined open, as the fault it is here: a link that another process put in an entry's place after the
    look at it, or an entry that went away or cannot be read."""
    from interpreter import intrinsics, winfs
    try:
        yield
    except (intrinsics._Refused, winfs.Refused) as refused:
        raise Fault(path, A_LINK if refused.code == "fs.outside_root" else "it cannot be read") from None
    except OSError:
        raise Fault(path, "it cannot be read") from None


def read(base: str, folder: str, files: int = MAX_FILES, total: int = MAX_BYTES) -> Dict[str, bytes]:
    """Every file of the folder `folder` (names joined by `/`, as the head's schema accepts them) beside `base`'s
    manifest or file, by its path from there, with `/` and in NFC. Each name is looked at to say what is wrong with it, and
    then opened from the handle of the folder that holds it: what another process puts in its place meanwhile is refused
    and never read."""
    names = folder.split("/")
    with _naming(names[0]):
        held = _Held(os.path.realpath(base))
    with contextlib.ExitStack() as above:
        above.enter_context(held)
        shown = ""
        for name in names:
            shown = f"{shown}/{name}" if shown else name
            try:
                kind = held.look(name)
            except FileNotFoundError:
                raise Fault(shown, "there is no such folder") from None
            except OSError:
                raise Fault(shown, "it cannot be read") from None
            if kind != "folder":
                raise Fault(shown, A_LINK if kind == "link" else "it is not a folder")
            with _naming(shown):
                held = above.enter_context(held.enter(name))
                inside = held.names()
            _not_a_package(inside, shown)
        out: Dict[str, bytes] = {}
        _walk(held, shown, "", files, [total, total], out)
        return out


def _not_a_package(names: List[str], shown: str) -> None:
    """A folder that holds a `project.yaml` is a package, whose source is not for publishing, whether it is on the way to the
    served folder or inside it. The name counts in any letter case, on every host alike, since a file system may not tell
    them apart."""
    if any(n.isascii() and n.lower() == "project.yaml" for n in names):
        raise Fault(shown, A_PACKAGE)


def _walk(held: _Held, shown: str, inside: str, files: int, left: List[int], out: Dict[str, bytes]) -> None:
    with _naming(shown):
        names = sorted(held.names(), key=os.fsencode)
    _not_a_package(names, shown)
    seen = set()
    for name in names:
        here = f"{shown}/{os.fsencode(name).decode('utf-8', 'replace')}"
        try:
            name.encode("utf-8")
        except UnicodeEncodeError:
            raise Fault(here, "its name is not UTF-8") from None
        with _naming(here):
            kind = held.look(name)
        if name.startswith(".") and not (inside == "" and name == WELL_KNOWN and kind in ("folder", "link")):
            raise Fault(here, "its name starts with `.`, and such a file is never published: move it out of the folder")
        if kind == "link":
            raise Fault(here, A_LINK)
        # the router compares a request's segments in NFC (Platform 4.1), so the table's paths are in NFC
        segment = d.nfc(name)
        if segment in seen:
            raise Fault(here, "another name beside it has the same address")
        seen.add(segment)
        if kind == "folder":
            with _naming(here):
                below = held.enter(name)
            with below:
                _walk(below, here, f"{inside}{segment}/", files, left, out)
        elif kind == "file":
            if len(out) == files:
                raise Fault(here, f"the folder holds more than {files} files")
            with _naming(here), open(held.open(name), "rb") as f:
                # the size the open file says it has, before a byte is read: a sparse file may say terabytes
                content = f.read(left[0] + 1) if os.fstat(f.fileno()).st_size <= left[0] else None
            if content is None or len(content) > left[0]:
                raise Fault(here, f"the folder's files are more than {left[1]} bytes in all")
            left[0] -= len(content)
            out[f"{inside}{segment}"] = content
        else:
            raise Fault(here, "it is neither a regular file nor a folder")


TYPES = {
    "html": web.HTML, "css": "text/css; charset=utf-8", "js": "text/javascript; charset=utf-8", "mjs": "text/javascript; charset=utf-8",
    "json": "application/json; charset=utf-8", "map": "application/json; charset=utf-8", "txt": "text/plain; charset=utf-8",
    "md": "text/markdown; charset=utf-8", "xml": "application/xml; charset=utf-8", "svg": "image/svg+xml; charset=utf-8",
    "webmanifest": "application/manifest+json; charset=utf-8", "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg",
    "gif": "image/gif", "webp": "image/webp", "avif": "image/avif", "ico": "image/x-icon", "woff": "font/woff", "woff2": "font/woff2",
    "ttf": "font/ttf", "pdf": "application/pdf", "wasm": "application/wasm", "mp4": "video/mp4", "webm": "video/webm",
}

# The policy of a file a browser opens as a document: a page's (`web.HEADERS`) without its `default-src`, since a file
# may hold the inline script or style that a checked page cannot.
DOCUMENT = [("Content-Security-Policy", "base-uri 'none'; frame-ancestors 'none'; form-action 'self'"), ("Referrer-Policy", "same-origin")]


def content_type(path: str) -> str:
    """The `Content-Type` of a path, by its name's extension."""
    name = path.rsplit("/", 1)[-1]
    extension = name.rsplit(".", 1)[1] if "." in name else ""
    return TYPES.get(extension.lower() if extension.isascii() else "", "application/octet-stream")


@dataclass
class Found:
    """What the table has for a path that no route's template matches: `file` (its path), `redirect` (the `Location`),
    `method` (either, asked for by another method than GET and HEAD) or `missing`."""
    kind: str
    value: str = ""


@dataclass
class Reply:
    response: d.Response           # its body is the file's bytes, or a problem's text
    route: str
    failure: Optional[str]


class Table:
    """The files an application serves, by path."""

    def __init__(self, files: Dict[str, bytes]):
        self.files: Dict[str, Tuple[str, bytes]] = {p: (f'"{hashlib.sha256(c).hexdigest()}"', c) for p, c in files.items()}

    def find(self, routes: List[d.Route], method: str, target: str) -> Optional[Found]:
        """What the table has for a request; None when a route's template matches its path, for any method, or when the
        router refuses the path: the dispatcher answers those as it does without files."""
        path = target.split("#", 1)[0].partition("?")[0] or "/"
        # one `/` at the end names a folder; the rest is the router's path, decoded once, by its rule (Platform 4.1)
        if path == "//":
            return None
        folder = path.endswith("/")
        segments = d.normalise(path[:-1] if folder and path != "/" else path)
        if segments is None:
            return None
        if (not folder or not segments) and d.path_matches(routes, segments):
            return None
        key = "/".join(segments)
        index = f"{key}/{INDEX}" if key else INDEX
        if folder:
            found = Found("file", index) if index in self.files else None
        elif key in self.files:
            found = Found("file", key)
        else:
            found = Found("redirect", location(segments)) if index in self.files else None
        if found is None:
            return Found("missing")
        return found if method in ("GET", "HEAD") else Found("method")

    def reply(self, found: Found, headers: List[Tuple[str, str]], rid: str) -> Reply:
        """The response to a request `find` answered."""
        cache = ("Cache-Control", "no-cache")

        def finish(status, sent, body, route, failure=None):
            return Reply(d.Response(status, sent + [("X-Request-Id", rid)], body), route, failure)

        def file(path):
            kind = content_type(path)
            return [("Content-Type", kind), ("X-Content-Type-Options", "nosniff"), cache] + (DOCUMENT if kind.startswith((web.HTML, "image/svg")) else [])

        def problem(status, code, extra=()):
            return finish(status, [("Content-Type", d.PROBLEM), *extra], jsonwire.problem(status, code, rid, None), d.UNMATCHED, code)

        if found.kind == "file":
            etag, content = self.files[found.value]
            if unchanged(headers, etag):
                return finish(304, [("ETag", etag), cache], b"", LABEL)
            return finish(200, file(found.value) + [("ETag", etag)], content, LABEL)
        if found.kind == "redirect":
            return finish(308, [("Location", found.value), cache], b"", LABEL)
        if found.kind == "method":
            return problem(405, "http.method_not_allowed", [("Allow", "GET, HEAD")])
        if NOT_FOUND in self.files:
            return finish(404, file(NOT_FOUND), self.files[NOT_FOUND][1], d.UNMATCHED, "http.not_found")
        return problem(404, "http.not_found")


UNRESERVED = frozenset(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")


def location(segments: List[str]) -> str:
    """The address of a folder, written from its own names: it starts with one `/` and a name, every byte that is not
    unreserved (RFC 3986 2.3) percent-encoded, so it is always a path on the same host."""
    return "/" + "".join("".join(chr(b) if b in UNRESERVED else f"%{b:02X}" for b in s.encode("utf-8")) + "/" for s in segments)


def unchanged(headers: List[Tuple[str, str]], etag: str) -> bool:
    """Whether `If-None-Match` names the entity tag `etag` (RFC 9110 13.1.2): `*`, or a list whose tags are compared
    without regard to `W/`. Repeated fields are one list. A field that is not such a list matches nothing."""
    fields = [v for k, v in headers if k.lower() == "if-none-match"]
    if not fields:
        return False
    rest = ",".join(fields).strip(" \t")
    if rest == "*":
        return True
    matched = False
    while True:
        rest = rest.lstrip(" \t,")                  # an empty element is allowed (RFC 9110 5.6.1.2)
        if not rest:
            return matched
        tag = rest[2:] if rest.startswith("W/") else rest
        end = tag.find('"', 1)
        if not tag.startswith('"') or end < 0:
            return False
        tag, rest = tag[:end + 1], tag[end + 1:].lstrip(" \t")
        if any(c <= " " or c == "\x7f" for c in tag[1:-1]):
            return False
        matched = matched or tag == etag
        if rest and not rest.startswith(","):
            return False


def _heads(it):
    """Each head the program declares: (its module's tree, that module's file as a record names it, its path, the head, the
    directory its folder is in). That is the directory of the manifest of the package that declares it, or of the one file."""
    import resolve
    from checker import heads
    link = getattr(it, "link", None)
    if link is not None and link.package:
        for m in link.modules.values():
            for h, _ in heads.heads_of_tree(m.tree)[:1]:
                yield m.tree, resolve.rel(m.file), m.file, h, str(m.package.dir)
        return
    path = getattr(it, "source_path", None) or it.file
    for h, _ in heads.heads_of_tree(it.module)[:1]:
        yield it.module, path, path, h, os.path.dirname(os.path.abspath(path))


def of_program(it) -> Dict[int, Table]:
    """The table of each head of the program that names a folder, by its module's tree: read once, and served by that
    application alone. Raises `Fault`, with the entry it is at."""
    if getattr(it, "served_files", None) is None:
        tables = {}
        for tree, shown, path, head, directory in _heads(it):
            if head.files is not None:
                try:
                    tables[id(tree)] = Table(read(directory, head.files))
                except Fault as fault:
                    fault.at = (shown, path, head)
                    raise
        it.served_files = tables
    return it.served_files


def record(fault: Fault) -> dict:
    """The record of a folder that cannot be served (`E-APP-001`), at the entry as its file has it."""
    import diagnostics
    from checker import heads
    shown, path, head = fault.at
    with open(path, encoding="utf-8") as f:
        written = heads.heads_of_tree(heads._tree(f.read()))[0][0]
    line, column = written.entries["files"]
    return diagnostics.make("E-APP-001", fault.message(head.files), heads.RULE, shown, line, column,
                            {"application": written.name, "entry": "files", "candidates": []})
