"""project.yaml reader and package loader (Language Reference 4.1–4.3, 4.6).

The manifest is a small YAML subset: `key: value`, `key: [a, b]`, and one nested map
(`dependencies:` with `  name: "version"` lines). Values may be quoted."""
from __future__ import annotations

import os
from contextlib import contextmanager
from contextvars import ContextVar
import re
from typing import Dict, List, Optional

import elaboration
import lexer
import tree


MANIFEST_KEYS = {"schema", "name", "version", "exports", "dependencies", "entry", "root", "kits", "targets", "lint"}


_TEST_MODULES = ContextVar("fortis_test_modules", default=True)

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
        out.extend(os.path.join(base, f) for f in sorted(files) if f.endswith(".ft"))
    return sorted(out)


class ManifestError(Exception):
    pass


def _unquote(v: str) -> str:
    v = v.strip()
    if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'":
        return v[1:-1]
    return v


MAX_MANIFEST_BYTES = 1 << 20
MAX_MANIFEST_LINES = 10_000


def read_manifest(path: str) -> dict:
    try:
        with open(path, 'rb') as stream:
            raw = stream.read()
    except OSError as error:
        raise ManifestError(f"{path}: cannot read manifest") from error
    try:
        text = raw.decode('utf-8')
    except UnicodeDecodeError as error:
        raise ManifestError(f"{path}: manifest is not UTF-8") from error
    lines = text.split('\n')
    if lines[-1] == '':
        lines.pop()
    if len(raw) > MAX_MANIFEST_BYTES or len(lines) > MAX_MANIFEST_LINES:
        raise ManifestError(f"E-LIM-003: {path}: a manifest of {len(raw)} bytes and {len(lines)} lines exceeds the budget of {MAX_MANIFEST_BYTES} bytes and {MAX_MANIFEST_LINES} lines")
    out: Dict[str, object] = {}
    current: Optional[str] = None
    for raw in lines:
        line = raw.rstrip("\r")
        if not line.strip() or line.strip().startswith("#"):
            continue
        if line.startswith("  ") and current is not None:
            k, _, v = line.strip().partition(":")
            if current == "lint" and k.strip() in out[current]:
                raise ManifestError(f"{path}: duplicate lint key `{k.strip()}`")
            out[current][k.strip()] = v.strip() if current == "lint" else _unquote(v)        # type: ignore[index]
            continue
        current = None
        k, _, v = line.partition(":")
        k = k.strip()
        v = v.strip()
        if k == "lint" and k in out:
            raise ManifestError(f"{path}: duplicate lint section")
        if v == "":
            out[k] = {}
            current = k
        elif v.startswith("["):
            out[k] = [_unquote(x) for x in v.strip("[]").split(",") if x.strip()]
        else:
            out[k] = _unquote(v)
    for req in ("name", "version"):
        if req not in out:
            raise ManifestError(f"{path}: manifest lacks {req}")
    for k in out:
        if k not in MANIFEST_KEYS:
            raise ManifestError(f"{path}: `{k}` is not a key of fortis.project/v1; configuration cannot add or remove checks, contracts or predicates (PROG-FND-04)")
    try:
        lint_settings(out)
    except ValueError as error:
        raise ManifestError(f"{path}: {error}") from error
    out.setdefault("exports", [])
    out.setdefault("dependencies", {})
    return out


def lint_settings(manifest):
    """Validated package settings. Raw nested values preserve scalar/list distinctions."""
    lint = manifest.get("lint", {})
    if not isinstance(lint, dict):
        raise ValueError("lint must be a map")
    for key in lint:
        if key not in ("level", "enable"):
            raise ValueError(f"unknown lint key `{key}`")
    level = _unquote(lint.get("level", "baseline"))
    if level not in ("baseline", "strict"):
        raise ValueError("lint.level must be baseline or strict")
    enabled = lint.get("enable", "[]")
    if not (enabled.startswith("[") and enabled.endswith("]")):
        raise ValueError("lint.enable must be a list of lint names")
    values = [_unquote(x) for x in enabled[1:-1].split(",") if x.strip()]
    for value in values:
        if value != "no-local-mutation":
            raise ValueError(f"unknown lint name `{value}`")
    return level == "strict", "no-local-mutation" in values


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
        self.di_records: List[dict] = []        # the Dependency injection kit's findings (elaboration.report)
        self.origins: Optional[List[int]] = None
        self.source_lines = 0

    def parse(self, rec):
        src = open(self.file, encoding="utf-8").read()
        self.source_lines = len(src.split("\n"))
        if elaboration.uses_di(src):
            # read as the production frontend reads it: elaborated before the check (fortis-di `source`; D-90)
            src, self.di_records, self.origins = elaboration.elaborate(os.path.relpath(self.file, elaboration.ROOT))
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
        self.name: str = self.manifest["name"]            # type: ignore[assignment]
        self.version: str = self.manifest["version"]      # type: ignore[assignment]
        self.exports: List[str] = list(self.manifest["exports"])   # type: ignore[arg-type]
        self.entry: Optional[str] = self.manifest.get("entry")     # type: ignore[assignment]
        self.root: Optional[str] = self.manifest.get("root")       # type: ignore[assignment]
        self.dependencies: Dict[str, str] = dict(self.manifest["dependencies"])  # type: ignore[arg-type]
        self.modules: Dict[str, Module] = {}
        self.include_tests = _TEST_MODULES.get()
        self.test_paths = set()
        self.ignored = ignored_sources(directory) if self.include_tests else []
        src = os.path.join(directory, "src")
        tests = os.path.join(directory, "tests")
        if os.path.isdir(tests) and os.path.isdir(os.path.join(src, "tests")):
            raise ManifestError(f"E-NAM-011: {directory}/project.yaml: `tests/` and `src/tests/` cannot coexist: both use the package's tests module path")
        for source, prefix in ((src, ""), (tests, "tests.")):
            for base, dirs, files in os.walk(source):
                dirs.sort()
                for f in sorted(files):
                    if f.endswith(".ft"):
                        rel = prefix + os.path.relpath(os.path.join(base, f), source)[:-3].replace(os.sep, ".")
                        if prefix:
                            if rel in self.modules and not self.modules[rel].test_only:
                                raise ManifestError(f"E-NAM-011: {directory}/project.yaml: test-only module path {rel} also belongs to src/")
                            self.test_paths.add(rel)
                        if not prefix or self.include_tests:
                            self.modules[rel] = Module(self, rel, os.path.join(base, f))
        self.modules = dict(sorted(self.modules.items()))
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
