"""project.yaml reader and package loader (Language Reference 4.1–4.3, 4.6).

The manifest is a small YAML subset: `key: value`, `key: [a, b]`, and one nested map
(`dependencies:` with `  name: "version"` lines). Values may be quoted."""
from __future__ import annotations

import os
import re
from pathlib import Path
import stat
from contextlib import contextmanager
from contextvars import ContextVar
from typing import Dict, List, Optional

import characters
import editions
import elaboration
import lexer
import tree


# `specs` and `features` are feature tracing's (v0.9 R11; X-349): read and stored raw here, judged by `fortis trace`.
# `edition` is the package's edition (LR 4.8; X-1244), judged below.
MANIFEST_KEYS = {"schema", "name", "version", "edition", "exports", "dependencies", "entry", "root", "kits", "targets", "lint", "architecture", "specs", "features"}


# LR 3.3's package name: lower-case segments joined by `.`, each a lower-case letter or `_` and then lower-case letters,
# digits and `_` (D-2035; fortis-names' `package_name`)
PACKAGE_NAME = re.compile(r"[a-z_][a-z0-9_]*(?:\.[a-z_][a-z0-9_]*)*")
NAME_GRAMMAR = "lower-case segments joined by `.`, each a lower-case letter or `_` and then lower-case letters, digits and `_`"
_TEST_MODULES = ContextVar("fortis_test_modules", default=True)
_MODEL_PACKAGES = ContextVar("fortis_model_packages", default=())


def model_packages():
    """The exact package graph whose modules are being elaborated."""
    return _MODEL_PACKAGES.get()


@contextmanager
def with_model_packages(packages):
    token = _MODEL_PACKAGES.set(tuple(packages))
    try:
        yield
    finally:
        _MODEL_PACKAGES.reset(token)


def test_modules_included():
    """Whether this command's projection keeps test-only modules and test bodies (`run` and `build` strip them)."""
    return _TEST_MODULES.get()


@contextmanager
def with_test_modules(enabled):
    """One command's package projection; nested checks restore the caller's mode."""
    token = _TEST_MODULES.set(enabled)
    try:
        yield
    finally:
        _TEST_MODULES.reset(token)


def test_modules_enabled():
    return _TEST_MODULES.get()


def program_tree(node):
    """Remove only test syntax, retaining source positions and ordinary declaration identity."""
    if tree.is_node(node):
        node[1][:] = [program_tree(c) for c in node[1]
                      if tree.name(c) not in ("testDecl", "propertyDecl", "examplesBlock")]
    return node


def ignored_sources(directory):
    """Source files belonging to this package but outside its two source roots."""
    out = []
    for base, dirs, files in os.walk(directory):
        dirs[:] = sorted(d for d in dirs if d != ".git"
                         and not (base == directory and d in ("src", "tests"))
                         and not os.path.isfile(os.path.join(base, d, "project.yaml")))
        out.extend(os.path.join(base, f) for f in sorted(files) if source_name(f))
    return sorted(out)


def source_name(name):
    """Whether a file name is a source file's: `NAME.ft`, with a name before the extension (LR 4.2)."""
    return len(name) > 3 and name.endswith(".ft")


def module_key(rel):
    """The module path of a package-relative file written with `/` (LR 4.2): `src/a/b.ft` is `a.b` and `tests/a/b.ft`
    is `tests.a.b`; None for any other file. fortis-names' `module_key` is this function, and with `layout` and
    `module_map` the one mapping from files to modules (X-1293; tests/cases/names/module_map.json)."""
    parts = rel.split("/")
    if len(parts) < 2 or parts[0] not in ("src", "tests"):
        return None
    *dirs, last = parts[1:]
    if not source_name(last) or any(d in ("", ".", "..") for d in dirs):
        return None
    return ("" if parts[0] == "src" else "tests.") + ".".join(dirs + [last[:-3]])


def below_directory_link(directory, rel):
    """Whether a package-relative path (`src/a/b.ft`) lies below a directory link under its root (`src/a` a link),
    which the walk (`layout`) does not enter; the root and the file themselves may be links, as the walk follows
    both (fortis-names' `below_directory_link`; X-1293, D-2022)."""
    parts = rel.split("/")
    at = os.path.join(directory, parts[0])
    for part in parts[1:-1]:
        at = os.path.join(at, part)
        if os.path.islink(at):
            return True
    return False


def module_of_file(file):
    """The package a `.ft` file is a module of, and its module path, as fortis-names' `module_of_file` finds them:
    (the nearest directory above it holding a `project.yaml`, the path `module_key` gives the file relative to it),
    unless the file lies below a directory link under the root, which the walk does not follow; None otherwise. The
    paths are lexical: nothing is resolved through a link (X-1293; D-2022)."""
    path = os.path.abspath(file)
    directory = os.path.dirname(path)
    while not os.path.isfile(os.path.join(directory, "project.yaml")):
        parent = os.path.dirname(directory)
        if parent == directory:
            return None
        directory = parent
    rel = os.path.relpath(path, directory).replace(os.sep, "/")
    key = module_key(rel)
    if key is None or below_directory_link(directory, rel):
        return None
    return directory, key


def outside_package(file):
    """The package a file lies in without being a module of it (LR 4.2), as fortis-names' `outside_package` finds it:
    (its name, the names of its dependencies other than the standard ones) for the nearest directory above the file
    that holds a `project.yaml`, when the file is outside its `src/` and `tests/`; None when the file is a module, lies
    in no package, or the manifest does not load (X-1293; D-1954)."""
    path = os.path.abspath(file)
    directory = os.path.dirname(path)
    while not os.path.isfile(os.path.join(directory, "project.yaml")):
        parent = os.path.dirname(directory)
        if parent == directory:
            return None
        directory = parent
    if module_of_file(path) is not None:
        return None
    try:
        manifest = read_manifest(os.path.join(directory, "project.yaml"))
    except ManifestError:
        return None
    return manifest["name"], [n for n in manifest.get("dependencies", {}) if not (n == "fortis" or n.startswith("fortis."))]


def outside_import(path, package):
    """The package of `outside_package`'s that an import path names: the longest prefix that is one of them."""
    for i in range(len(path), 0, -1):
        prefix = ".".join(path[:i])
        if prefix == package[0] or prefix in package[1]:
            return prefix
    return None


def layout(directory):
    """A package's source layout on disk, as fortis-names' `Layout::read` walks it: ({package-relative path written
    with `/`: the path to read it at} for each source file under `src/` and `tests/`, whether `src/tests/` is a
    directory, whether `tests/` is). The walk follows no directory link below the roots and does not enter a nested
    package (a directory holding a `project.yaml`; LR 4.2)."""
    files = {}
    for root in ("src", "tests"):
        stack = [(os.path.join(directory, root), root)]
        while stack:
            base, rel = stack.pop()
            if os.path.isfile(os.path.join(base, "project.yaml")):
                continue
            try:
                entries = list(os.scandir(base))
            except OSError:
                continue
            for entry in entries:
                here = f"{rel}/{entry.name}"
                path = os.path.join(base, entry.name)
                if os.path.isdir(path):
                    if not entry.is_symlink():
                        stack.append((path, here))
                elif module_key(here) is not None:
                    files[here] = path
    return files, os.path.isdir(os.path.join(directory, "src", "tests")), os.path.isdir(os.path.join(directory, "tests"))


def module_map(directory, files, src_tests, tests):
    """The modules of a layout: [(module path, file, test-only)] in module path order, or the refusal, `E-NAM-011` at
    the manifest (LR 4.2): `tests/` beside `src/tests/`, or a module path two files give (a test-only path an ordinary
    file also gives, or two files of one root such as `src/a.b.ft` and `src/a/b.ft`), naming both. Of several
    collisions, the first module path's is reported (fortis-names' `Layout::modules`)."""
    if tests and src_tests:
        raise ManifestError(f"E-NAM-011: {directory}/project.yaml: `tests/` and `src/tests/` cannot coexist: both use the package's tests module path")
    by_key = {}
    for rel in sorted(files):
        by_key.setdefault(module_key(rel), []).append(rel)
    out = []
    for key in sorted(by_key):
        rels = by_key[key]
        if len(rels) > 1:
            src = next((r for r in rels if not r.startswith("tests/")), None)
            test = next((r for r in rels if r.startswith("tests/")), None)
            message = (f"test-only module path {key} also belongs to src/: {test} and {src}" if src and test else
                       f"module path {key} is given by two files, {rels[0]} and {rels[1]}; a module path names one file")
            raise ManifestError(f"E-NAM-011: {directory}/project.yaml: {message}")
        out.append((key, files[rels[0]], rels[0].startswith("tests/")))
    return out


class ManifestError(Exception):
    pass


class SettingError(ValueError):
    """A refusal of `lint`, `specs` or `features`, with the section and the entry (a lint key, a feature's name) whose
    line it concerns (X-1298), as fortis-names' `lint_settings_at` and `trace_settings_at` give it."""
    def __init__(self, message, section, entry=None):
        super().__init__(message)
        self.section, self.entry = section, entry


def absolute_path(path):
    """Absolute I/O path: retain parent components for the OS to resolve after links."""
    return str(Path.cwd() / path)


def resolve_parents(path):
    """A path made absolute, with `.` collapsed and each `..` collapsed as the operating system resolves it:
    lexically when no symbolic link comes before it, so the spelling is kept, and through the links when one does, so
    `alias/link/..` with `alias/link` a link to `real/sub` is `real` (D-2119; X-1108, X-1275). A path that does not
    resolve collapses lexically. fortis-names' `resolve_parents`; tests/cases/names/search_dir.json."""
    drive, rest = os.path.splitdrive(absolute_path(path))
    out, linked = drive + os.sep, False
    for part in rest.split(os.sep):
        if part in ("", "."):
            continue
        if part == "..":
            if linked:
                try:
                    out, linked = os.path.realpath(out, strict=True), False
                except OSError:
                    pass
            out = os.path.dirname(out)
        else:
            out = os.path.join(out, part)
            linked = linked or os.path.islink(out)
    return out


def search_dir(directory):
    """The directory a package's dependencies are found in (LR 4.1): the one that holds the package directory, the
    parent of `resolve_parents`'s path, so `.`, `..` and an absolute spelling of one package search one directory on
    every command (X-1275), and a `..` after a link searches beside the package the operating system resolves
    (D-2119). The command has refused a spelling whose `..` follows a link elsewhere (D-1484). fortis-names'
    `search_dir` (D-2024, D-2030)."""
    return os.path.dirname(resolve_parents(directory))


def open_regular(path):
    """A package's file, opened for reading, and only a regular one (a link to one included): a pipe that another process puts in
    its place after the walk has looked at it is opened without waiting for its other end, seen here and refused, so no
    command hangs on it. fortis-names' `open_regular`."""
    flags = os.O_RDONLY | getattr(os, 'O_BINARY', 0) | getattr(os, 'O_NONBLOCK', 0) | getattr(os, 'O_NOCTTY', 0)
    stream = open(path, 'rb', opener=lambda name, _: os.open(name, flags))
    if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
        stream.close()
        raise OSError(f"{path}: not a regular file")
    return stream


def package_files(directory):
    """Validate the walked tree before excluding digest outputs; never hide a failed read. A refusal names the entry. A file of
    `src/` or `tests/` is read whole; of any other, whose size nothing bounds (a site's video, a sparse file), the first
    part (X-1366)."""
    directory = os.fspath(directory)
    out, stack = [], [(directory, True)]

    def named(path):
        return os.fsencode(os.path.relpath(path, directory)).decode('utf-8', 'replace').replace(os.sep, '/')

    def unreadable(path):
        return ManifestError(f"{directory}/project.yaml: cannot read package entry{'' if path == directory else ' ' + named(path)}")

    while stack:
        base, included = stack.pop()
        at = base
        try:
            entries = sorted(os.scandir(base), key=lambda entry: entry.name)
            for entry in entries:
                name = entry.name
                at = os.path.join(base, name)
                try:
                    name.encode('utf-8')
                except UnicodeError as error:
                    raise ManifestError(f"{directory}/project.yaml: package file names must be UTF-8: {named(at)}") from error
                if base == directory and name == 'fortis.lock':
                    continue  # Lock readability is E-NAM-020, judged by the lock reader.
                metadata = entry.stat()
                is_dir = stat.S_ISDIR(metadata.st_mode)
                keep = included and not (base == directory and (name == 'fortis.lock' or
                                        (is_dir and name in ('.git', 'build', 'target'))))
                if is_dir:
                    if not entry.is_symlink() or (base == directory and name in ('src', 'tests')):
                        stack.append((entry.path, keep))
                elif keep:
                    if not stat.S_ISREG(metadata.st_mode):
                        raise unreadable(at)
                    # Validate readability before module parsing, including a root with no dependencies.
                    source = os.path.relpath(at, directory).split(os.sep)[0] in ('src', 'tests')
                    with open_regular(entry.path) as stream:
                        while stream.read(65536) and source:
                            pass
                    out.append(entry.path)
        except FileNotFoundError as error:
            if base == directory and not os.path.lexists(base):
                continue
            raise unreadable(at) from error
        except OSError as error:
            raise unreadable(at) from error
    return sorted(out)


def without_comment(line: str) -> str:
    """A manifest line without its comment (LR 4.1; X-1328): a `#` outside quotes that begins the line's text or
    follows a blank (characters.py's table) starts a comment running to the line's end, as in YAML, so a value never
    holds one (`edition: 1  # may be left out` states edition 1). A quote, `"` or `'`, runs to the next of the same
    character. fortis-names' `without_comment`."""
    quote = None
    for i, c in enumerate(line):
        if quote is not None:
            if c == quote:
                quote = None
        elif c in "\"'":
            quote = c
        elif c == "#" and (i == 0 or characters.blank(line[i - 1])):
            return line[:i]
    return line


def quote_problem(v: str):
    """Why a value written quoted is malformed, or None (LR 4.1; X-1337): a value that opens a quote, `"` or `'`, ends
    at the next of the same character, and only blanks and a comment may follow it on its line, so `"1.0.0"#v` and
    `"1.0.0` are refused rather than read with their quotes. fortis-names' `quote_problem`."""
    v = characters.trim(v)
    if v[:1] in ('"', "'"):
        end = v.find(v[0], 1)
        if end == -1:
            return "has no closing quote"
        if end != len(v) - 1:
            return "has text after its closing quote"
    return None


def _quoted_value(path, number, key, v):
    """A one-value key's or an entry's value, unquoted; a malformed quote is refused at its line (X-1337)."""
    problem = quote_problem(v)
    if problem is not None:
        raise ManifestError(f"{path}:{number}: the value of `{key}` {problem}; a quoted value ends at its closing quote, and only blanks and a comment follow it")
    return _unquote(v)


def _unquote(v: str) -> str:
    v = characters.trim(v)
    if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'":
        return v[1:-1]
    return v


MAX_MANIFEST_BYTES = 1 << 20
MAX_MANIFEST_LINES = 10_000


def architecture_parts(raw, opening):
    """Split one balanced flow map or list, keeping quoted commas inside items."""
    stack, quote, escaped, start, parts, closed = [], None, False, 1, [], False
    for i, c in enumerate(raw):
        if quote:
            if escaped:
                escaped = False
            elif c == '\\' and quote == '"':
                escaped = True
            elif c == quote:
                quote = None
            continue
        if c == '#' and (i == 0 or characters.blank(raw[i - 1])):
            break
        if closed:
            if not characters.blank(c):
                raise ValueError('malformed architecture block')
            continue
        if c in ('"', "'"):
            quote = c
        elif c in '[{':
            if not stack and (i != 0 or c != opening):
                raise ValueError('malformed architecture block')
            stack.append(c)
        elif c in ']}':
            if not stack or stack.pop() != {']': '[', '}': '{'}[c]:
                raise ValueError('malformed architecture block')
            if not stack:
                parts.append(raw[start:i])
                closed = True
        elif c == ',' and len(stack) == 1:
            parts.append(raw[start:i])
            start = i + 1
    if quote or stack or not closed:
        raise ValueError('malformed architecture block')
    return [characters.trim(part) for part in parts if characters.trim(part)]


def architecture_pairs(raw):
    """Scan one flow map completely before judging duplicate keys (LR 4.7)."""
    pairs = []
    for part in architecture_parts(raw, '{'):
        key, colon, value = part.partition(':')
        if not colon or not characters.trim(key) or not characters.trim(value):
            raise ValueError('malformed architecture block')
        pairs.append((_unquote(key), characters.trim(value)))
    return pairs


# Each key's shape (LR 4.1; X-1229, D-1766). `lint`, `specs`, `features` and `edition` are judged by their own readers
# below, and `architecture` by the architecture checker (E-ARC-004, LR 4.7). fortis-names' `MANIFEST_SHAPES` is this table.
MANIFEST_SHAPES = {"schema": "value", "name": "value", "version": "value", "entry": "value", "root": "value",
                   "exports": "list", "kits": "list", "targets": "list", "dependencies": "section"}


def _written_kind(value):
    """How a value is written on its line: nothing (a section follows), a flow list, a flow map, or one value."""
    if value == "":
        return "section"
    return "list" if value.startswith("[") else "map" if value.startswith("{") else "value"


def manifest_shape(written, entries):
    """The first key, in manifest order, written in a shape its key does not have, as (message, line), or None. A
    one-value key is one value on its line; a list is `[...]` on its line; `dependencies` is a section whose every line
    is `NAME: VERSION` (tests/cases/names/manifest_keys.json, shared with fortis-names' `manifest_shape`)."""
    for key, (value, line) in written.items():
        want = MANIFEST_SHAPES.get(key)
        kind = _written_kind(value)
        if want == "value" and kind != "value":
            return f"`{key}` must be one value, written `{key}: VALUE`", line
        if want == "list" and (kind != "list" or not value.endswith("]")):
            return f"`{key}` must be a list, written `{key}: [NAME, ...]`", line
        if want == "section":
            if kind != "section":
                return f"`{key}` must be a section, one `NAME: VERSION` line per dependency", line
            for name, version, at in entries[key]:
                if not name or _written_kind(version) != "value":
                    return f"dependency `{name}` must be written `NAME: VERSION`, with one version", at
    return None


def read_manifest(path: str) -> dict:
    try:
        if not stat.S_ISREG(os.stat(path).st_mode):
            raise ManifestError(f"{path}: cannot read package entry")
        with open(path, 'rb') as stream:
            raw = stream.read()
    except OSError as error:
        raise ManifestError(f"{path}: cannot read manifest") from error
    try:
        text = raw.decode('utf-8')
    except UnicodeDecodeError as error:
        raise ManifestError(f"{path}: manifest is not UTF-8") from error
    # what a line, a blank and a character are: characters.py, fortis-syntax's table too (X-1298)
    lines = characters.lines(text)
    if len(raw) > MAX_MANIFEST_BYTES or len(lines) > MAX_MANIFEST_LINES:
        raise ManifestError(f"E-LIM-003: {path}: a manifest of {len(raw)} bytes and {len(lines)} lines exceeds the budget of {MAX_MANIFEST_BYTES} bytes and {MAX_MANIFEST_LINES} lines")
    # a manifest holds no control character and no line separator: the first is refused at its line, so that no reader
    # keeps, drops or splits at what another reads otherwise (LR 4.1; X-1298)
    refused = characters.first_refused(text)
    if refused is not None:
        line, column, c = refused
        raise ManifestError(f"{path}:{line}: {characters.refused_message(column, c)}; a manifest holds none")
    out: Dict[str, object] = {}
    written: Dict[str, tuple] = {}             # each key's value as written and its line, for its shape (X-1229)
    entries: Dict[str, list] = {}              # each section's lines: (key, value as written, line)
    current: Optional[str] = None
    for number, line in enumerate(lines, 1):
        # a comment, a whole line or the end of one, is no part of the manifest's text (X-1328)
        line = without_comment(line)
        if not characters.trim(line):
            continue
        if line.startswith("  ") and current is not None:
            k, _, v = characters.trim(line).partition(":")
            k = _unquote(k) if current == "architecture" else characters.trim(k)
            # a section names each of its keys once, however the key is quoted: a repeat is refused before
            # compatibility and resolution, never read first-wins or last-wins (LR 4.1; X-1207, X-1229, D-1765)
            if any(_unquote(key) == _unquote(k) for key, _, _ in entries[current]):
                raise ManifestError(f"{path}:{number}: duplicate {current} key `{k}`")
            entries[current].append((k, characters.trim(v), number))
            # a feature's flow line is kept as written, for `fortis trace` to judge (X-1195)
            out[current][k] = characters.trim(v) if current in ("lint", "architecture", "features") else _quoted_value(path, number, k, v)        # type: ignore[index]
            continue
        current = None
        k, _, v = line.partition(":")
        k = characters.trim(k)
        v = characters.trim(v)
        # a manifest names each top-level key once: a repeat is refused, never read first-wins or last-wins (LR 4.1;
        # X-1225, D-1753), as fortis-names' read_manifest refuses it, at the repeated line (D-1910)
        if k in out:
            raise ManifestError(f"{path}:{number}: duplicate {k} section" if k in ("lint", "architecture") else f"{path}:{number}: {editions.stated_twice()}" if k == "edition"
                              else f"{path}:{number}: duplicate key `{k}`; a manifest names each key once")
        if k == "architecture" and _unquote(v).startswith('{'):
            try:
                pairs = architecture_pairs(_unquote(v))
            except ValueError:
                pairs = []  # the architecture checker reports malformed flow as E-ARC-004
            seen = set()
            for key, _ in pairs:
                if key in seen:
                    raise ManifestError(f"{path}:{number}: duplicate architecture key `{key}`")
                seen.add(key)
        written[k] = (v, number)
        if v == "":
            out[k] = {}
            entries[k] = []
            current = k
        elif v.startswith("["):
            out[k] = [_quoted_value(path, number, k, x) for x in v.strip("[]").split(",") if characters.trim(x)]
        else:
            out[k] = _quoted_value(path, number, k, v)
    for req in ("name", "version"):
        if req not in out:
            raise ManifestError(f"{path}: manifest lacks {req}")
    for k in out:
        if k not in MANIFEST_KEYS:
            raise ManifestError(f"{path}: `{k}` is not a key of fortis.project/v1; configuration cannot add or remove checks, contracts or predicates (PROG-FND-04)")
    shape = manifest_shape(written, entries)
    if shape is not None:
        raise ManifestError(f"{path}:{shape[1]}: {shape[0]}")
    # a package's name is one every import can write and every reader can see (LR 3.3, 4.1; D-2035)
    if not PACKAGE_NAME.fullmatch(out["name"]):        # type: ignore[arg-type]
        raise ManifestError(f"{path}:{written['name'][1]}: package name {characters.quote(out['name'])} is not {NAME_GRAMMAR}")  # type: ignore[arg-type]
    try:
        lint_settings(out)
        trace_settings(out)
    except SettingError as error:
        # a refusal of `lint`, `specs` or `features` names the line it concerns: the entry's, else the key's (LR 4.1;
        # X-1298)
        at = next((n for k, _, n in entries.get(error.section, []) if error.entry is not None and (k == error.entry or _unquote(k) == error.entry)), None)
        line = at if at is not None else written.get(error.section, ("", 1))[1]
        raise ManifestError(f"{path}:{line}: {error}") from error
    if "edition" in out:
        # an edition this toolchain does not know is refused before checking (4.8, X-1244), at the key's line, quoting
        # the value as written (D-2084)
        try:
            editions.parse(out["edition"])
        except ValueError as error:
            value, line = written["edition"]
            raise ManifestError(f"{path}:{line}: {editions.refusal(value)}") from error
    out.setdefault("exports", [])
    out.setdefault("dependencies", {})
    return out


def lint_settings(manifest):
    """Validated package settings. Raw nested values preserve scalar/list distinctions."""
    lint = manifest.get("lint", {})
    if not isinstance(lint, dict):
        raise SettingError("lint must be a map", "lint")
    for key in lint:
        if key not in ("level", "enable"):
            raise SettingError(f"unknown lint key `{key}`", "lint", key)
    level = _unquote(lint.get("level", "baseline"))
    if level not in ("baseline", "strict"):
        raise SettingError("lint.level must be baseline or strict", "lint", "level")
    enabled = lint.get("enable", "[]")
    if not (enabled.startswith("[") and enabled.endswith("]")):
        raise SettingError("lint.enable must be a list of lint names", "lint", "enable")
    values = [_unquote(x) for x in enabled[1:-1].split(",") if characters.trim(x)]
    for value in values:
        if value != "no-local-mutation":
            raise SettingError(f"unknown lint name `{value}`", "lint", "enable")
    return level == "strict", "no-local-mutation" in values


def _package_relative(path):
    """A path the manifest names for tracing: relative, inside the package, never empty."""
    return bool(path) and not path.startswith("/") and "\\" not in path and ".." not in path.split("/")


def _module_path(path):
    """A module path or prefix: dot-separated names, each a letter or `_` then letters, digits and `_`."""
    return all(re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", s) for s in path.split("."))


def trace_settings(manifest):
    """The shape of `specs` and `features` (LR 4.1; X-1207), as fortis-names' `trace_settings` checks it:
    {"specs": [DIR, ...], "features": [{"name", "spec", "modules"}, ...]}, or ValueError. `specs:` is a directory or
    a list of directories; `features:` is a section with one flow line per feature, read by the architecture
    block's flow reader. The paths must stay inside the package (tests/cases/names/manifest_tracing.json)."""
    out = {"specs": [], "features": []}
    specs = manifest.get("specs")
    if isinstance(specs, str):
        out["specs"] = [specs]
    elif isinstance(specs, list):
        out["specs"] = list(specs)
    elif specs is not None:
        raise SettingError("`specs` must be a directory or a list of directories", "specs")
    bad = next((s for s in out["specs"] if not _package_relative(s)), None)
    if bad is not None:
        raise SettingError(f"`specs` entry `{bad}` must be a relative path inside the package", "specs")
    features = manifest.get("features")
    if features is None:
        return out
    if not isinstance(features, dict):
        raise SettingError("`features` must be a section with one line per feature", "features")
    for name, raw in features.items():
        try:
            out["features"].append(_feature(name, raw))
        except ValueError as error:
            raise SettingError(str(error), "features", name) from None
    return out


def _feature(name, raw):
    """One feature's line, judged: {"name", "spec", "modules"}, or ValueError (fortis-names' `feature`)."""
    if not re.fullmatch(r"[a-z][a-z0-9_-]*", name):
        raise ValueError(f"feature name `{name}` must start with a lower-case letter and hold only lower-case letters, digits, `-` and `_`")
    malformed = f"malformed feature `{name}`: write `{name}: {{ spec: FILE.md, modules: [MODULE, ...] }}`"
    try:
        pairs = architecture_pairs(raw)
    except ValueError:
        raise ValueError(malformed) from None
    found = {}
    for key, value in pairs:
        if key not in ("spec", "modules"):
            raise ValueError(f"feature `{name}`: `{key}` is not a key of a feature, which has `spec` and `modules`")
        if key in found:
            raise ValueError(f"feature `{name}`: duplicate key `{key}`")
        found[key] = value
    if "spec" not in found:
        raise ValueError(f"feature `{name}` lacks `spec`")
    if "modules" not in found:
        raise ValueError(f"feature `{name}` lacks `modules`")
    spec = _unquote(found["spec"])
    if not _package_relative(spec) or not spec.endswith(".md"):
        raise ValueError(f"feature `{name}`: spec `{spec}` must be a Markdown file (`.md`) inside the package")
    try:
        modules = [_unquote(m) for m in architecture_parts(found["modules"], "[")]
    except ValueError:
        raise ValueError(malformed) from None
    if not modules:
        raise ValueError(f"feature `{name}` names no modules")
    for i, m in enumerate(modules):
        if not _module_path(m):
            raise ValueError(f"feature `{name}`: `{m}` is not a module path")
        if m in modules[:i]:
            raise ValueError(f"feature `{name}` names module `{m}` twice")
    return {"name": name, "spec": spec, "modules": modules}


class Module:
    def __init__(self, package: "Package", path: str, file: str):
        self.package = package
        self.path = path            # dotted module path within the package
        self.file = file
        self.test_only = os.path.commonpath([os.path.abspath(file), os.path.abspath(os.path.join(package.dir, "tests"))]) == os.path.abspath(os.path.join(package.dir, "tests"))
        self.tree = None
        self.decls: List[dict] = []
        self.imports: List[dict] = []
        self.error: Optional[str] = None
        self.source: Optional[str] = None
        self.di_records: List[dict] = []        # the Dependency injection kit's findings (elaboration.report)
        self.origins: Optional[List[int]] = None
        self.source_lines = 0

    def parse(self, rec):
        src = open(self.file, encoding="utf-8", newline="").read()
        # read as the production frontend reads it: the kits' heads elaborated before the check (fortis-di `source`;
        # D-90; the `application` head, Platform 2.3)
        src, self.di_records, self.origins, self.source_lines = elaboration.read(os.path.abspath(self.file), src)
        self.source = src       # the text parsed, which the file judgement reads again (resolve.module_syntax_records)
        try:
            self.tree = rec.parse(lexer.lex(src), "module")
        except Exception as e:      # LexError / ParseFailure
            self.error = str(e)
            return
        if not self.package.include_tests:
            program_tree(self.tree)
        self.decls = tree.declarations(self.tree)
        self.imports = tree.imports(self.tree)


class Package:
    def __init__(self, directory: str):
        self.dir = directory
        self.manifest = read_manifest(os.path.join(directory, "project.yaml"))
        self.lint = lint_settings(self.manifest)
        # the package's edition (4.8): a manifest without `edition` is edition 1 (X-1244)
        self.edition: int = editions.parse(self.manifest["edition"]) if "edition" in self.manifest else 1
        self.name: str = self.manifest["name"]            # type: ignore[assignment]
        self.version: str = self.manifest["version"]      # type: ignore[assignment]
        self.exports: List[str] = list(self.manifest["exports"])   # type: ignore[arg-type]
        self.entry: Optional[str] = self.manifest.get("entry")     # type: ignore[assignment]
        self.root: Optional[str] = self.manifest.get("root")       # type: ignore[assignment]
        self.dependencies: Dict[str, str] = dict(self.manifest["dependencies"])  # type: ignore[arg-type]
        self.modules: Dict[str, Module] = {}
        package_files(directory)  # Refuse unsupported names even without a lockfile.
        self.include_tests = _TEST_MODULES.get()
        self.test_paths = set()
        self.ignored = ignored_sources(directory) if self.include_tests else []
        for key, file, test in module_map(directory, *layout(directory)):
            if test:
                self.test_paths.add(key)
            if not test or self.include_tests:
                self.modules[key] = Module(self, key, file)
        if self.entry and self.is_test_path(self.entry):
            raise ManifestError(f"{directory}/project.yaml: entry module {self.entry} is test-only; the entry must be under src/")

    def is_test_path(self, path):
        # Production does not need the test tree to exist. A real src/tests module retains its identity.
        return path in self.test_paths or (not self.include_tests and path.startswith("tests.")
                and path not in self.modules and not os.path.isdir(os.path.join(self.dir, "src", "tests")))

    @property
    def identity(self) -> str:
        return f"{self.name}@{self.version}"

    def parse_all(self, rec):
        for m in self.modules.values():
            m.parse(rec)


def find_package_dir(search: str, name: str, version: Optional[str]) -> Optional[str]:
    if version is not None:
        cand = os.path.join(search, f"{name}@{version}")
        if os.path.isdir(cand):
            return cand
    cand = os.path.join(search, name)
    if os.path.isdir(cand):
        return cand
    return None
