"""Package set loading and import resolution (Language Reference 4.1–4.3, 4.6; DEL-05).

`resolve.py --root DIR [--search DIR]` loads the root package, its declared dependencies (pinned
by version, found as `<name>@<version>` or `<name>` under the search directory), parses every
module, and checks: the longest-declared-prefix import split and the prefix-ambiguity rule
(E-NAM-010); module existence, `exports:` across packages, root modules; braced members exist and
are exported; duplicate and colliding imports; the entry module's `main` signature (4.6).
Diagnostics are records of class "Names and modules"."""
from __future__ import annotations

import os
import re
import sys
from typing import Dict, List, Optional, Tuple

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import characters  # noqa: E402
import diagnostics  # noqa: E402
import editions     # noqa: E402
import elaboration  # noqa: E402
import error_codes  # noqa: E402
import escapes      # noqa: E402
import lexer        # noqa: E402
import parser       # noqa: E402
import project      # noqa: E402
import package_lock # noqa: E402
import reading      # noqa: E402
import tree         # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
CORE_MODULES = ["prelude", "text", "collections", "numeric", "time", "money", "host", "config", "security", "regex"]
KITS = os.path.join(ROOT, "reference", "library", "kits")
# 4.6's entry forms: `async` and `try` as needed, and `recovers` when the program discharges a failure it did not report
# (10.4, 11.3; D-111, the user's decision of 26 Oct 2026), in the grammar's modifier order
MAIN_FORMS = {"", "try", "async", "async try", "recovers", "try recovers", "async recovers", "async try recovers"}
# `run` stops at the first syntax error, before import checks: an unparsed module has no declarations, so judging
# its exports would report members it might have declared. A one-file check that then sees no record for its file
# must not succeed (D-51.8). Both CLIs and packages_check emit this record on project.yaml instead. A syntax error is
# any syntax record, one after a parse that succeeds included (E-SYN-004, E-SYN-014), so the module was checked no
# further, its names included (X-1298; fortis-names' `NOT_NAME_CHECKED` is this text).
NOT_NAME_CHECKED = "this module was not checked: another module of the package has a syntax error"
# 4.6's signature names these prelude types. A module-level declaration or import of the same spelling is not that type.
ENTRY_TYPES = ("List", "String", "Void")


def standard_modules() -> List[str]:
    """The standard package's modules, as an import names them after `fortis.`: the core modules, then the kits'
    signature modules of reference/library/kits (`http.server`, `runtime`), which a package imports as a one-module
    program does (D-1055). fortis-names' `standard_modules` gives the same list."""
    kits = sorted(f[len("fortis."):-len(".ft")] for f in os.listdir(KITS) if f.startswith("fortis.") and f.endswith(".ft")) if os.path.isdir(KITS) else []
    return CORE_MODULES + [k for k in kits if k not in CORE_MODULES]


def is_standard_module(path: List[str]) -> bool:
    """Whether `fortis.` and these segments name a module of the standard package (tests/cases/names/standard_modules.json)."""
    return ".".join(path) in standard_modules()


def rel(file):
    """Repository-relative records inside the checkout, absolute records outside it, as fortisc; written with `/`
    on every host, as a record's file is a portable path (D-2200)."""
    absolute = os.path.abspath(file)
    try:
        relative = os.path.relpath(absolute, ROOT)
    except ValueError:              # on Windows, a file on another drive than the checkout
        relative = ".."
    shown = absolute if relative == ".." or relative.startswith(".." + os.sep) else relative
    return shown.replace(os.sep, "/")


def name_line(text: str) -> int:
    """The line of a manifest's `name` key, as both checkers find it for a record about the name (1 when there is none):
    the first top-level line, one that does not start with a blank, whose key, before its `:` and without blanks or
    quotes, is `name`: a nested `name:` under `features:` is not the package's (D-3065). fortis-names' `name_line`."""
    for i, line in enumerate(text.split("\n")):
        key, sep, _ = line.partition(":")
        if sep and not line[:1].isspace() and key.strip().strip("\"'") == "name":
            return i + 1
    return 1


def manifest_record(error, file):
    """A load refusal names the refused manifest, including a dependency's (D-285)."""
    message = str(error)
    code = next((c for c in ('E-LIM-003', 'E-NAM-011') if message.startswith(c + ': ')), 'E-NAM-001')
    if code != 'E-NAM-001':
        message = message.split(': ', 1)[1]
    source, sep, detail = message.partition(': ')
    # a refusal of one line of the manifest names it, `project.yaml:LINE` (a repeated or mis-shaped key; D-1910)
    at = re.fullmatch(r'(.*project\.yaml):([1-9][0-9]*)', source) if sep else None
    line = int(at.group(2)) if at else 1
    if at:
        file = at.group(1)
    elif sep and source.endswith('project.yaml'):
        file = source
    else:
        detail = message
    file = rel(file)
    # what the manifest quotes is written so that it can be seen (characters.visible; D-2035)
    message = characters.visible(f'{file}: {detail}')
    if code == 'E-LIM-003':
        fields = {'budget': message.split('the budget of ', 1)[-1], 'operation': message.split(' exceeds', 1)[0]}
        return diagnostics.make(code, message, 'PROG-SEC-01', file, 1, 1, fields)
    if code == 'E-NAM-001' and detail.startswith('`edition'):
        # an unknown edition names the editions this toolchain knows (4.8, X-1244)
        known = [str(e) for e in editions.known()] if ('is not an edition this toolchain knows' in detail or 'is stated twice' in detail) else []
        return diagnostics.make(code, message, 'LANG-04-11', file, line, 1, {'name': 'edition', 'candidates': known})
    # a refused manifest breaks LR 4.1's manifest rule (LANG-04-10, D-1762); the tests/ collision keeps its own rule
    return diagnostics.make(code, message, 'LANG-04-03' if code == 'E-NAM-011' else 'LANG-04-10', file, line, 1, {'name': '', 'candidates': []})


def load_graph(root_dir, search):
    """Resolve identities once for loading, lock writing and verification, without parsing."""
    root = project.Package(root_dir)
    packages, identities, records = [root], {root.identity: root}, []
    def record(code, message, rule, file, line, col, fields):
        records.append(diagnostics.make(code, characters.visible(message), rule, rel(file), line, col, fields))
    todo = [root]
    while todo:
        pkg = todo.pop()
        for dep, ver in sorted(pkg.dependencies.items()):
            if package_lock.is_standard(dep):
                finding = package_lock.check_standard(dep, ver, os.path.join(pkg.dir, "project.yaml"))
                if finding:
                    records.append(finding)
                continue
            d = project.find_package_dir(search, dep, ver)
            if d is None:
                record("E-NAM-001", f"dependency {dep}@{ver} of {pkg.identity} not found", "LANG-04-03", os.path.join(pkg.dir, "project.yaml"), 1, 1, {"name": dep, "candidates": []})
                continue
            p = project.Package(d)
            if p.identity != f"{dep}@{ver}":
                record("E-NAM-001", f"dependency {dep}@{ver} of {pkg.identity}: the package found is {p.identity}", "LANG-04-03", os.path.join(pkg.dir, "project.yaml"), 1, 1, {"name": dep, "candidates": [p.identity]})
                continue
            previous = identities.get(p.identity)
            if previous is not None:
                if os.path.realpath(previous.dir) != os.path.realpath(p.dir):
                    record("E-NAM-001", f"package identity {p.identity} resolves to more than one directory", "LANG-04-03", os.path.join(pkg.dir, "project.yaml"), 1, 1, {"name": p.identity, "candidates": sorted([rel(previous.dir), rel(p.dir)])})
                continue
            identities[p.identity] = p
            packages.append(p)
            todo.append(p)
    return packages, records


def module_syntax_records(m, rec):
    """A package module judged as a lone file is, however it is reached (D-1764, D-1767), naming the module as its
    other records do: one that does not parse has the file's records (`E-SYN-001` with its correction, `E-SYN-000`
    with its tokens; run.py's `try_parse`), and one that parses is judged after its grammar (`E-SYN-004`, `E-SYN-014`,
    the interpolation holes; run.py's `judge_tree`). A package read without its test syntax (`run`, `build`) is
    parsed again whole, so its tests are judged as a lone file's are. fortis-syntax's `module_records` and
    fortis-names' `syntax_records` are the same judgement."""
    import run
    saved, file, package = run.RECORDS[:], run.CURRENT_FILE[0], run.CURRENT_PACKAGE[0]
    try:
        del run.RECORDS[:]
        run.CURRENT_FILE[0] = rel(m.file)
        # a code suggested for an error without one is the package's to judge (10.3; X-1364)
        run.CURRENT_PACKAGE[0] = (error_codes.code_module(m.path.split("."), m.package.name), error_codes.package_codes(m.package)) if m.error else None
        if m.error is None and m.package.include_tests:
            run.judge_tree(rec, m.tree, lexer.lex(m.source))
        else:
            run.try_parse(rec, m.source, "module")
        found = list(run.RECORDS)
    finally:
        run.RECORDS[:] = saved
        run.CURRENT_FILE[0] = file
        run.CURRENT_PACKAGE[0] = package
    if m.error and not found:
        at = re.search(r"at (\d+):(\d+)", m.error)      # the parser names the position of the offending token
        found = [diagnostics.make("E-SYN-000", m.error, "LANG-03-02", rel(m.file), int(at.group(1)) if at else 1, int(at.group(2)) if at else 1, {"expected_tokens": [], "found_token": ""})]
    return found


class PackageSet:
    def __init__(self, root_dir: str, search: str, rec):
        self.rec = rec
        self.records: List[dict] = []
        graph, self.records = load_graph(root_dir, search)
        self.root = graph[0]
        self.packages = {}
        self.versions = {self.root.name: self.root.version}
        self.identities = {p.identity for p in graph}
        for p in graph:
            key = p.identity if p.name in self.packages else p.name
            self.packages[key] = p
        with project.with_model_packages(self.packages.values()):
            for p in self.packages.values():
                p.parse_all(rec)
        for finding in package_lock.load_records(root_dir, search):
            # a command that reads text leaves the pins out, never the refusal of the lockfile's text (D-2039)
            if package_lock.TEXT_ONLY and package_lock.is_pin(finding):
                continue
            if finding not in self.records:
                self.records.append(finding)

    def record(self, code, msg, rule, file, line, col, fields):
        # a manifest's names and versions are quoted so that they can be seen (D-2035)
        self.records.append(diagnostics.make(code, characters.visible(msg), rule, rel(file), line, col, fields))

    # ---- the import split ------------------------------------------------
    def visible_packages(self, pkg: project.Package) -> Dict[str, project.Package]:
        """Packages the import split may name from `pkg`: itself, its declared dependencies (pinned
        version), and the core package `fortis` (modelled as a package with the seven modules)."""
        out = {pkg.name: pkg}
        for dep, ver in sorted(pkg.dependencies.items()):
            if package_lock.is_standard(dep):
                continue
            for p in self.packages.values():
                if p.name == dep and p.version == ver:
                    out[dep] = p
        return out

    def namespace_records(self) -> List[dict]:
        """The refusal of each package of the set named in the standard library's namespace, `fortis` or `fortis.…`
        (LR 4.1; D-3021): that namespace is the toolchain's own, whose packages are never read from a folder. A package
        named so was taken for the standard library (its types lost their identity, its body-less functions their
        effects), and one named `fortis` put its modules in place of the library's (`src/host.ft` for `fortis.host`).
        The record is `E-NAM-001` at the manifest's `name` line, and the check goes on, so that each of the package's
        own findings is reported too. fortis-names' `namespace_records`."""
        out = []
        for p in self.packages.values():
            if not package_lock.is_standard(p.name):
                continue
            manifest = os.path.join(p.dir, "project.yaml")
            try:
                with open(manifest, encoding="utf-8", newline="") as fh:
                    line = name_line(fh.read())
            except (OSError, UnicodeDecodeError):
                line = 1
            rest = p.name[len("fortis."):] if p.name.startswith("fortis.") else ""
            suggest = f", such as `{rest}`" if rest else ""
            message = (f"{rel(manifest)}: package name `{p.name}` is in the standard library's namespace: `fortis` and every `fortis.…` name belong "
                       f"to the toolchain's own packages (4.1); give the package a name of its own{suggest}")
            out.append(diagnostics.make("E-NAM-001", characters.visible(message), "LANG-04-10", rel(manifest), line, 1,
                                        {"name": p.name, "candidates": [rest] if rest else []}))
        return out

    def check_prefix_ambiguity(self, pkg: project.Package):
        names = sorted(set(list(self.visible_packages(pkg)) + ["fortis"]))
        for a in names:
            for b in names:
                if b != a and b.startswith(a + "."):
                    rest = b[len(a) + 1:]
                    mods = standard_modules() if a == "fortis" else list(self.visible_packages(pkg)[a].modules)
                    if rest in mods or any(m.startswith(rest + ".") for m in mods):
                        self.record("E-NAM-010", f"package {b} is also module path {rest} of package {a}: the import split is ambiguous", "LANG-04-03",
                                    os.path.join(pkg.dir, "project.yaml"), 1, 1, {"name": b, "candidates": [a, b]})

    def split(self, pkg: project.Package, segs: List[str]) -> Tuple[Optional[str], List[str]]:
        visible = list(self.visible_packages(pkg)) + ["fortis"]
        best = None
        for i in range(len(segs), 0, -1):
            cand = ".".join(segs[:i])
            if cand in visible:
                best = (cand, segs[i:])
                break
        return best if best else (None, segs)

    def check_module(self, mod: project.Module):
        pkg = mod.package
        seen_names = {d["name"] for d in mod.decls if d["name"]}
        bound: Dict[str, str] = {}
        for imp in mod.imports:
            tok = imp["token"]
            pkg_name, rest = self.split(pkg, imp["path"])
            if pkg_name is None:
                self.record("E-NAM-001", f"import {'.'.join(imp['path'])} names no declared package", "LANG-04-03", mod.file, tok.line, tok.col,
                            {"name": ".".join(imp["path"]), "candidates": sorted(self.visible_packages(pkg))})
                continue
            if pkg_name == "fortis":
                if not is_standard_module(rest):
                    self.record("E-NAM-001", f"fortis has no module {'.'.join(rest)}", "LANG-04-03", mod.file, tok.line, tok.col, {"name": ".".join(rest), "candidates": standard_modules()})
                    continue
                target = None
                modname = ".".join(rest)
            else:
                target_pkg = self.visible_packages(pkg)[pkg_name]
                modname = ".".join(rest) if rest else (target_pkg.root or "")
                if not modname:
                    self.record("E-NAM-001", f"package {pkg_name} has no root module; name a module", "LANG-04-03", mod.file, tok.line, tok.col, {"name": pkg_name, "candidates": sorted(target_pkg.modules)})
                    continue
                target = target_pkg.modules.get(modname)
                if target_pkg.is_test_path(modname):
                    if target_pkg is not pkg:
                        self.record("E-NAM-001", f"test-only module {modname} of {pkg_name} is private to its package", "LANG-04-03", mod.file, tok.line, tok.col, {"name": modname, "candidates": []})
                        continue
                    if not pkg.include_tests:
                        continue  # no dependency in this build; use sites are still name-checked
                if target is None:
                    self.record("E-NAM-001", f"package {pkg_name} has no module {modname}", "LANG-04-03", mod.file, tok.line, tok.col, {"name": modname, "candidates": sorted(target_pkg.modules)})
                    continue
                if target_pkg is not pkg and modname not in target_pkg.exports:
                    self.record("E-NAM-001", f"module {modname} of {pkg_name} is not in its exports", "LANG-04-03", mod.file, tok.line, tok.col, {"name": modname, "candidates": sorted(target_pkg.exports)})
                    continue
            # bindings
            if imp["members"] is None:
                alias = imp["alias"] or imp["path"][-1]
                names = [alias]
            else:
                names = imp["members"]
                if target is not None:
                    exported = {d["name"] for d in target.decls if d["exported"] and d["name"]}
                    # a listed name may name the module's exported extension methods (4.3, 9.9; X-1403): such a name binds
                    # nothing in the module's namespace, so it neither collides nor counts as bound twice
                    extensions = set().union(*[tree.extension_names(d["node"]) for d in target.decls if d["kind"] == "extend"])
                    names = [m for m in names if m in exported or m not in extensions]
                    for m in imp["members"]:
                        if m not in exported and m not in extensions:
                            self.record("E-NAM-001", f"{pkg_name}.{modname} exports no {m}", "LANG-04-04", mod.file, tok.line, tok.col, {"name": m, "candidates": sorted(exported)})
            for n in names:
                if n in bound or n in seen_names:
                    # the candidate is the first binding: a later import of the same name does not replace it (LR 4.3)
                    self.record("E-NAM-001", f"import binds {n} twice or collides with a declaration", "LANG-04-03", mod.file, tok.line, tok.col, {"name": n, "candidates": [bound.get(n, "declaration")]})
                if n not in bound:
                    bound[n] = ".".join(imp["path"])
        # the module is judged by its own package's edition (4.8, X-1244): a form that edition retires is refused
        entry = pkg.entry is not None and mod.path == pkg.entry and pkg.entry not in pkg.exports
        for tok, message in editions.retired_forms(mod.tree, entry, pkg.edition):
            self.record("E-NAM-001", message, "LANG-04-11", mod.file, tok.line, tok.col, {"name": "main", "candidates": []})
            # the record's correction removes the retired `export` (4.8; D-2084)
            self.records[-1]["correction"] = {"kind": "remove `export`", "edits": [{
                "file": rel(mod.file), "line": tok.line, "column": tok.col, "end_line": tok.line,
                "end_column": editions.removal_end(mod.tree, tok), "replacement": ""}]}

    def check_entry(self):
        pkg = self.root
        if not pkg.entry:
            return
        mod = pkg.modules.get(pkg.entry)
        if mod is None:
            self.record("E-NAM-001", f"entry module {pkg.entry} does not exist", "LANG-04-06", os.path.join(pkg.dir, "project.yaml"), 1, 1, {"name": pkg.entry, "candidates": sorted(pkg.modules)})
            return
        mains = [d for d in mod.decls if d["kind"] == "func" and d["name"] == "main"]
        if not mains:
            # the entry module's function main is the entry, exported or not (4.6, X-345)
            self.record("E-NAM-001", f"entry module {pkg.entry} declares no main", "LANG-04-06", mod.file, 1, 1, {"name": "main", "candidates": [d["name"] for d in mod.decls if d["name"]]})
            return
        head = tree.find(mains[0]["node"], "funcHead")
        mods = tree.find(head, "modifiers")
        words = " ".join(t.text for t in tree.tokens(mods)) if mods else ""
        sig = tree.find(head, "funcSignature")
        rt = tree.find(sig, "returnType")
        ret = " ".join(t.text for t in tree.tokens(rt)) if rt is not None else ""
        tok = mains[0]["token"]
        form = reading.ENTRY_FORM
        if words not in MAIN_FORMS or ret not in ("Void", "") or tree.find(sig, "typeParams") is not None or tree.find(sig, "whereClause") is not None:
            text = " ".join(t.text for t in tree.tokens(sig))
            self.record("E-NAM-001", f"main has signature `{words} func main{text}`, not one of the forms of 4.6", "LANG-04-06", mod.file, tok.line, tok.col,
                        {"name": "main", "candidates": [form]})
            return
        # the token text can match while `Void` names a declaration or import of this module. 4.6's forms use the
        # prelude types. The package resolver has no scope origins, so a module-level binding of the name is the
        # shadow (D-51.2)
        if entry_type_shadow(mod, ("Void",)):
            self.record("E-NAM-001", "main's `Void` is not the prelude Void, so the signature is not one of the forms of 4.6", "LANG-04-06", mod.file, tok.line, tok.col,
                        {"name": "main", "candidates": [form]})
            return
        for code, msg, t, fields in reading.param_findings(sig, lambda n: entry_origin(mod, n)):
            self.record(code, msg, "LANG-04-06", mod.file, t.line, t.col, fields)

    def run(self):
        for p in self.packages.values():
            for m in p.modules.values():
                if m.error or m.tree is not None:
                    # judged as a lone file is (D-1764, D-1767), as fortis-names' `syntax_records` judges it
                    self.records.extend(module_syntax_records(m, self.rec))
        self.check_prefix_ambiguity(self.root)
        if self.records:
            # an ambiguous dependency set is rejected as a whole (4.3); a module that does not parse is reported by its
            # syntax error, unless its elaboration failed, as fortis-di reports it (D-90)
            return elaboration.report(self.records + self.warning_records(), [m for p in self.packages.values() for m in p.modules.values()])
        for p in self.packages.values():
            for m in p.modules.values():
                if m.tree is not None:
                    self.check_module(m)
        self.check_entry()
        if self.records:   # with the Dependency injection kit's findings, as fortis-di reports them (D-90)
            return elaboration.report(self.records + self.warning_records(), [m for p in self.packages.values() for m in p.modules.values()])
        # the records after these are the type pass's, which brings the kits' own findings (checker/check.py)
        self.records.extend(elaboration.placed(self.warning_records(), [m for p in self.packages.values() for m in p.modules.values()]))
        return self.records

    def warning_records(self):
        """The warnings that follow the package resolver's records, with or without an error among them: the source files
        every package ignores (4.2), then the codes of the root package's errors (10.3; X-1364). `run` and `build` read a
        package without its tests, and give neither."""
        modules = [(m.path, rel(m.file), m.decls) for m in self.root.modules.values() if m.tree is not None and self.root.include_tests]
        # and each escape of a string that 3.6 does not give (D-1911), module by module, holes included (D-3089, D-3012)
        scanned = escapes.KINDS + escapes.HOLED
        strings = [r for m in self.root.modules.values() if m.tree is not None and self.root.include_tests
                   for r in escapes.warnings(rel(m.file), [t for t in tree.tokens(m.tree) if t.kind in scanned])]
        return self.ignored_records() + error_codes.warnings(modules, self.root.name) + strings

    def ignored_records(self):
        """The warning at each source file that nothing reads; one in the folder the package's application serves is
        published (`files:`, Platform 2.3, X-1366), not ignored."""
        from checker import heads
        def served(p, file):
            folders = [h.files for m in p.modules.values() if m.tree is not None for h, _ in heads.heads_of_tree(m.tree) if h.files]
            return any(os.path.relpath(file, p.dir).replace(os.sep, "/").startswith(f"{f}/") for f in folders)
        return [diagnostics.make("E-NAM-008", "ignored source file outside src/ and tests/", "LANG-04-02",
                    rel(file), 1, 1, {"name": os.path.relpath(file, p.dir).replace(os.sep, "/"),
                    "candidates": ["src/", "tests/"]}, severity="warning")
                for p in self.packages.values() for file in p.ignored if not served(p, file)]


def entry_type_shadow(mod, names=ENTRY_TYPES) -> Optional[str]:
    """The first of 4.6's `List`, `String` and `Void` bound by a declaration or an import of `mod`."""
    for n in names:
        if entry_origin(mod, n) not in (None, "prelude"):
            return n
    return None


def entry_origin(mod, n: str) -> Optional[str]:
    """Where the module's name `n` comes from (reading.param_findings): "module", an import path, "alias:<path>",
    "prelude" for 4.6's prelude types, or None."""
    if any(d.get("name") == n for d in mod.decls):
        return "module"
    for imp in mod.imports:
        path = ".".join(imp["path"])
        if imp["members"] is None:
            if (imp["alias"] or imp["path"][-1]) == n:
                return "alias:" + path
        elif n in imp["members"]:
            return path
    return "prelude" if n in ENTRY_TYPES else None


def main(argv):
    root = None
    search = os.path.join(ROOT, "conformance", "packages")
    fmt = None
    for a in argv:
        if a.startswith("--root="):
            root = a.split("=", 1)[1]
        elif a.startswith("--search="):
            search = a.split("=", 1)[1]
        elif a.startswith("--format="):
            fmt = a.split("=", 1)[1]
    rec = parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))
    ps = PackageSet(root, search, rec)
    records = ps.run()
    diagnostics.emit(records, sys.stdout, fmt)
    if not records:
        print(f"resolved: {', '.join(sorted(ps.identities))}; modules: {sum(len(p.modules) for p in ps.packages.values())}", file=sys.stderr)
    return 1 if records else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
