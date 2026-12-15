"""The static checker entry points: a module (names, declarations, visibility) and a package set.

`CODES` is the closed set of diagnostic codes this checker claims to judge at its current layer; the
runner holds a fixture to exactly those (a fixture rejected for another layer's code must produce
none of them). Layers append to it as they land (DEL-10 types, DEL-12 expressions, DEL-13 refinements)."""
from __future__ import annotations

import os
import sys
from typing import Dict, List, Optional

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, ".."))
sys.path.insert(0, os.path.join(ROOT, "conformance", "tools"))
import elaboration  # noqa: E402
import lexer  # noqa: E402
import names  # noqa: E402
import resolve  # noqa: E402
import tree  # noqa: E402

from checker import heads  # noqa: E402
from checker.decls import DeclChecker, Session, root_relative  # noqa: E402
from checker.typer import Typer  # noqa: E402

CODES = {
    "E-ARC-001", "E-ARC-002", "E-ARC-003", "E-ARC-004",
    "E-EMB-001", "E-EMB-002", "E-EMB-003", "E-EMB-004",
    "E-NAM-008", "E-NAM-011",  # test-only package paths and ignored-source warning (R24)
    "E-NAM-007",  # baseline/strict unused-import lint, collected separately (X-809)
    "E-NAM-001", "E-NAM-003", "E-NAM-004", "E-NAM-010",                       # names and visibility (DEL-06, DEL-07)
    "E-TYP-010", "E-TYP-020", "E-TYP-030",                                    # DEL-07 / DEL-10 declaration-level
    "E-TYP-060", "E-TYP-070", "E-TYP-080", "E-TYP-090", "E-TYP-100",          # DEL-10
    "E-OWN-030", "E-MIX-001",                                                 # DEL-10
    "E-NAM-002", "E-MAT-001", "E-MAT-002", "E-MAT-003", "E-TYP-050", "E-TYP-110", "E-TYP-120", "E-TST-001", "E-TST-002", "E-TST-003", "E-TYP-130",   # DEL-12
    "E-TYP-160",                                                                                  # DEL-40: uninferred type arguments (6.10, X-128)
    "E-TYP-170", "E-TYP-171",                                                                     # Language 1.0 limits (6.10, X-180)
    "E-TYP-172",                                                                                  # dynamic eligibility (9.5, LANG-09-07)
    "E-EFF-040", "E-EFF-070", "E-EFF-080",  # API and opt-in lint warnings (X-807)
    "E-EFF-060",  # written failure-set bounds (10.1, X-805)
    "E-EFF-050",                                                                                  # contradictory contract (11.5)
    "E-TYP-180", "E-TYP-181",                                                                     # v0.1 R18: conversions, `as` (6.13, X-475)
    "E-TYP-182", "E-TYP-183", "E-TYP-184",                                                        # v0.1 R18: declared `convert` members (6.13, X-551)
    "E-TYP-185", "E-TYP-186",                                                                     # 1.1: parameter coercions (8.5, X-1413)
    "E-TYP-190", "E-TYP-191",                                                                     # extensions (9.9, X-1403)
    "E-TYP-187",                                                                                   # 1.1: a program's variadic parameter (6.2; D-3027)
    "E-REF-001", "E-REF-002", "E-REF-003",                                    # DEL-13: the interval domain
    "E-OWN-001", "E-OWN-002", "E-OWN-010", "E-OWN-011", "E-OWN-012", "E-OWN-020", "E-OWN-040",   # DEL-14: loans and moves
    "E-OWN-050", "E-OWN-051", "E-OWN-052", "E-OWN-053",                       # DEL-15: stored loans and origins
    "E-FUN-010", "E-FUN-011",                                                 # DEL-16: closures
    "E-OBL-001", "E-OBL-002", "E-OBL-006", "E-OBL-007", "E-ERR-001",          # DEL-17: outcomes and obligations
    "E-OBL-003",                                                              # v0.1 R11: a generic holding `T` by value instantiated at a linear type without `T: linear` (6.12, 10.7)
    "E-OBL-005", "E-TYP-140",                                                 # DEL-18: linear types and discard
    "E-EFF-001", "E-EFF-020",                                                 # DEL-19: effect summaries
    "E-EFF-010", "E-TYP-150", "E-OBL-008", "E-OBS-001", "E-OBS-010", "E-OBS-011", "E-OBS-012",   # DEL-20: contracts, authorities, aspects, observation (static)
    "E-DEF-001", "E-DEF-002",                                                 # DEL-22: defer
    "E-ASY-001", "E-ASY-002",                                                 # DEL-23: tasks and guards
    "E-ASY-003",                                                              # DEL-24: pool launches
    "E-OWN-090",                                                              # DEL-25: unsupported ownership shapes (C.2)
    "E-NAM-034",                                                              # a head whose kit is not installed (LR 16; D-90, X-231)
    "E-FORM-001",
    "E-HTTP-001", "E-HTTP-002", "E-HTTP-003", "E-HTTP-004", "E-HTTP-005",                   # the HTTP kit's validator (Platform 4.1, 4.5; v0.3 X-900)
    "E-MAT-004",                                                              # a `let` pattern that can fail to match (LR 5.1; D-243)
    "E-MAT-005",                                                              # a range pattern that is not well formed (LR 9.8; X-517)
    "E-MAT-006",                                                              # an `if let` or `while let` pattern other than `present(name)` (LR 5.2; X-1414)
    "E-DATA-001", "E-DATA-002", "E-DATA-003", "E-DATA-004", "E-DATA-005", "E-DATA-006", "E-DATA-007", # model validation (Platform 5.1)
    "E-APP-001", "E-APP-002", "E-APP-003", "E-APP-004",                       # the `application` head (Platform 2.3; v0.3 R2, X-895, X-930)
    "E-APP-005", "E-JOB-001", "E-JOB-002",                                    # the head's jobs and the job kit (Platform 2.3, 5.5; X-1410)
}
# Codes the checker judges only for the forms a layer has reached: a fixture expecting one is PASS when
# the checker produces it at the marked lines, INFO ("not judged at this layer") when it produces
# nothing, FAIL when it produces it elsewhere; an accept fixture must still produce none.
PARTIAL = {"E-TYP-040": "expression typing (DEL-12); unjudged only where a type comes from a package outside the corpus"}


INFERRED_HEADS = {}
LAMBDA_MODES = {}
LAMBDA_MODIFIERS = {}
FUNCTION_MODIFIERS = {}
ASPECT_BINDINGS = {}


def elaborate_captures(mtree, file: str):
    """Attach checked heads to a fresh runtime parse, before its declarations are loaded (LR 8.2)."""
    import copy
    import tree
    heads = INFERRED_HEADS.get(os.path.abspath(file), {})
    for node in tree.find_all(mtree, "lambda"):
        if tree.child(node, "captureList") is not None:
            continue
        tok = next(t for t in tree.direct_tokens(node) if t.text == "fn")
        if (tok.line, tok.col) in heads:
            node[1].append(("inferredLambdaHead", copy.deepcopy(heads[(tok.line, tok.col)])))
    for node in tree.find_all(mtree, "lambda"):
        tok = next(t for t in tree.direct_tokens(node) if t.text == "fn")
        modes = LAMBDA_MODES.get(os.path.abspath(file), {}).get((tok.line, tok.col), ())
        lp = tree.child(node, "lambdaParams")
        if lp is not None:
            for p, mode in zip(tree.find_all(lp, "lambdaParam"), modes):
                if mode and tree.child(p, "paramType") is None:
                    p[1].append(("inferredParamMode", mode))
    return mtree


# ---- the last check, for the one consumer that would check the same module again (D-2238) ---------------------------
# A check's effects are the tree's annotations (the typer's inferred lambda heads), the module-level facts above keyed
# by its file, and LAST_TYPER/LAST_DC. A process that checks a program and then starts the interpreter on the same text
# (execute_check's static check, `fortis run|test`'s records) checked it twice: the interpreter now takes the checked
# tree of the last check when that check was of an equal module with equal settings, nothing has been checked since,
# and the tree has not changed since (take_checked_tree). Its own check would have written the same facts again.
_LAST_CHECK: Dict[str, object] = {}
REUSE_VERIFY_ENV = "FORTIS_CHECK_REUSE_VERIFY"


def tree_print(node) -> str:
    """A hash of a tree's whole content: every node's name and shape, every token's every attribute, and the nodes
    the checker adds (an inferred lambda head, an inferred parameter mode). Equal for two parses of one text."""
    import hashlib
    from lexer import Token
    digest = hashlib.blake2b(digest_size=20)
    parts = []
    stack = [node]
    while stack:
        n = stack.pop()
        if isinstance(n, tuple):
            payload = n[1] if len(n) > 1 else None
            if isinstance(payload, list):
                parts.append(f"({n[0]!r} {len(payload)}")
                stack.extend(reversed(payload))
            elif isinstance(payload, tuple):
                parts.append(f"({n[0]!r} node")
                stack.append(payload)
            else:
                parts.append(f"({n[0]!r} {payload!r}")
        elif isinstance(n, Token):
            parts.append(repr(sorted(vars(n).items(), key=lambda kv: kv[0])))
        else:
            parts.append(repr(n))
        if len(parts) > 4096:
            digest.update("\n".join(parts).encode("utf-8", "surrogatepass"))
            parts = []
    digest.update("\n".join(parts).encode("utf-8", "surrogatepass"))
    return digest.hexdigest()


def _check_key(lib, mtree, file, module, package, session, entry, architecture_enabled):
    """What a check of `mtree` depends on beyond the process's code; None when it is not known (a package check's
    session, a library of modules that are not the shared signature modules)."""
    fingerprint = getattr(lib, "fingerprint", None)
    lib_print = fingerprint() if fingerprint is not None else None
    if session is not None or lib_print is None:
        return None
    import project
    return (lib_print, tree_print(mtree), file, module, package, entry, architecture_enabled, RECORD_TYPES,
            project.test_modules_enabled(), tuple(id(p) for p in project.model_packages()))


def take_checked_tree(lib, mtree, file: str, module: str = "main", package: str = "", entry: Optional[str] = "main"):
    """The checked tree of the last check, for a consumer about to check `mtree` (a fresh parse) only for the check's
    effects and its annotated tree, ignoring its records: that tree, when the last check was of a module equal to
    `mtree` with equal settings, nothing has been checked since, its tree has not changed since and nobody has taken
    it; None otherwise, and the consumer checks `mtree` itself. FORTIS_CHECK_REUSE_VERIFY=1 never takes it."""
    last = _LAST_CHECK.get("entry")
    if last is None or last["taken"] or os.environ.get(REUSE_VERIFY_ENV) == "1" or LAST_TYPER is not last["typer"]:
        return None
    if last["key"] != _check_key(lib, mtree, file, module, package, None, entry, False):
        return None
    if tree_print(last["tree"]) != last["after"]:
        return None
    last["taken"] = True
    return last["tree"]


def last_typer_of(lib, src: str, file: str, module: str = "main", package: str = "", entry: Optional[str] = "main"):
    """The typer of the last check when `check_source(lib, src, file, ...)` would check an equal module with equal
    settings and nothing has been checked since, for a consumer that reads only the typer's facts (the interpreter's
    implied `or fail` positions); None otherwise, and the consumer checks. FORTIS_CHECK_REUSE_VERIFY=1 gives None."""
    last = _LAST_CHECK.get("entry")
    if last is None or LAST_TYPER is not last["typer"] or os.environ.get(REUSE_VERIFY_ENV) == "1":
        return None
    e = heads.elaborate(src, file)
    if e.problems:
        return None
    try:
        mtree = lib.rec.parse(lexer.lex(e.text), "module")
    except Exception:  # noqa: BLE001  (a text that does not parse is checked, and refused, by check_source)
        return None
    if last["key"] != _check_key(lib, mtree, file, module, package, None, entry, False):
        return None
    return last["typer"]


def check_tree(lib: names.Library, mtree, file: str, module: str = "main", package: str = "", session: Optional[Session] = None, entry: Optional[str] = "main", architecture_enabled: bool = False) -> List[dict]:
    """One module. `entry` is the module key of the program's entry module (4.6): a single file is its own ("main")."""
    _LAST_CHECK.pop("entry", None)
    key = _check_key(lib, mtree, file, module, package, session, entry, architecture_enabled)
    records = _check_tree(lib, mtree, file, module, package, session, entry, architecture_enabled)
    if key is not None:
        _LAST_CHECK["entry"] = {"key": key, "tree": mtree, "after": tree_print(mtree), "taken": False, "typer": LAST_TYPER}
    heap = sys.modules.get("interpreter.heap")       # a `fortis` command's process settles what it built (D-2239)
    if heap is not None:
        heap.settle()
    return records


def _check_tree(lib, mtree, file, module, package, session, entry, architecture_enabled) -> List[dict]:
    # a module of a package (a non-empty `package`) is judged by the manifest's entry (resolve.py `check_entry`);
    # a module checked on its own is its package's entry module (LR 4.6, D-51.2)
    r = names.Resolver(lib, file, entry=not package)
    r.test_module = module in lib.test_modules
    r.defer_import_lints = True
    records = list(r.resolve_module(mtree))
    dc = DeclChecker(lib, file, module, package, session, entry)
    dc.load(mtree)
    dc.check()
    heads.validate(dc, mtree)                   # the `application` head's entries (Platform 2.3; v0.3 R2)
    from checker import snapshots
    snapshots.records(dc, mtree)                # snapshot names and places (14, X-858)
    ty = Typer(dc)
    ty.architecture_enabled = architecture_enabled
    if RECORD_TYPES:
        ty.node_types = {}
    ty.run(mtree)
    heads.route_conflicts(ty, mtree)            # the routes the `application` head lists (Platform 4.1; X-901)
    for n, path, _tok, info in r.extension_imports:
        if (path, n) in ty.used_extensions:
            info["used"] = True                     # a call that resolves to an imported extension uses its import (9.9)
    records += r.finish_bare_variants(ty.bare_variant_uses, ty.compared_variants)
    records += r.finish_class_patterns(ty.class_pattern_uses)
    INFERRED_HEADS[os.path.abspath(file)] = dict(ty.inferred_heads)
    LAMBDA_MODES[os.path.abspath(file)] = dict(ty.lambda_modes)
    LAMBDA_MODIFIERS[os.path.abspath(file)] = dict(ty.lambda_modifiers)
    FUNCTION_MODIFIERS[os.path.abspath(file)] = dict(ty.function_modifiers)
    ASPECT_BINDINGS[os.path.abspath(file)] = dict(ty.aspect_bindings)
    for decl in dc.table.decls.values():
        path = file if decl.module == module else getattr(lib.modules.get(decl.module), 'file', None)
        if path is None:
            continue
        for sig in ([decl.sig] if decl.sig is not None else []) + list(decl.methods.values()):
            if sig.contracts and sig.node is not None:
                at = tree.tokens(sig.node)[0]
                FUNCTION_MODIFIERS.setdefault(os.path.abspath(path), {})[(at.line, at.col)] = sig.modifiers
    global LAST_ELABORATIONS, LAST_TYPER, LAST_DC
    LAST_ELABORATIONS = list(ty.elaborations)
    LAST_TYPER, LAST_DC = ty, dc
    IMPLIED[file] = set(ty.implied_fails)
    SNAPSHOT_KINDS[file] = dict(ty.snapshot_kinds)
    CONVERSIONS[os.path.abspath(file)] = dict(ty.conversions)
    for path, types in ty.region_types.items():
        REGION_TYPES.setdefault(path, {}).update(types)
    for path, steps in ty.refine_ops.items():
        REGION_REFINES.setdefault(path, {}).update(steps)
    for key in [key for key in MIXIN_CONVERSIONS if key[1] == os.path.abspath(file)]:
        del MIXIN_CONVERSIONS[key]
    MIXIN_CONVERSIONS.update(ty.mixin_conversions)
    return portable_corrections(records + dc.records)


def portable_corrections(records: List[dict]) -> List[dict]:
    """The records, each correction's edits naming their file as the record does, with `/` on every host (D-2200):
    an edit is made with the checker's own spelling of the file, which on Windows is written with `\\`."""
    for record in records:
        for edit in (record.get("correction") or {}).get("edits", []):
            if isinstance(edit.get("file"), str):
                edit["file"] = edit["file"].replace(os.sep, "/")
    return records


MIXIN_CONVERSIONS: Dict[tuple, dict] = {}  # lexical file, applying file and class -> per-application conversion facts
CONVERSIONS: Dict[str, dict] = {}    # absolute file -> resolved `as` rows (newtypes erase their runtime identity)
REGION_TYPES: Dict[str, dict] = {}   # absolute file -> (line, column) of a checked region's operator -> its integer type (6.4, X-1377)
REGION_REFINES: Dict[str, dict] = {} # absolute file -> (line, column) of an arithmetic newtype's operator whose construction a region checks -> (low, high, newtype) (6.9, X-1404)
IMPLIED: Dict[str, set] = {}        # file -> the positions of its test bodies' calls with an implied `or fail` (14; D-319)
SNAPSHOT_KINDS: Dict[str, dict] = {}  # file -> (line, column) of each snapshot `expect` -> text, lines or display (14, X-859)
LAST_ELABORATIONS: List[str] = []   # aspect elaboration records of the last checked module (golden tests, LANG-11-09)
RECORD_TYPES = False                 # when set, the typer records each expression's type (experimental lowering, DEL-25)
LAST_TYPER = None
LAST_DC = None


def check_source(lib: names.Library, src: str, file: str, module: str = "main", package: str = "", entry: Optional[str] = "main") -> List[dict]:
    # the `application` head is elaborated before the check, and a malformed one reported by its records alone, as
    # every reader of a module does (elaboration.read; fortis-di `source`)
    e = heads.elaborate(src, file)
    if e.problems:
        import diagnostics
        return [diagnostics.make(p["code"], p["message"], p["rule"], file, p["line"], p["column"], p["fields"]) for p in e.problems]
    records = names.collect_import_lints(lambda: check_tree(lib, lib.rec.parse(lexer.lex(e.text), "module"), file, module, package, entry=entry))
    return elaboration.remap(records, e.origins, e.source_lines)


def entry_key(ps: resolve.PackageSet) -> Optional[str]:
    """The module key of a package set's entry module: its root package's `entry` (4.6), or None for a library."""
    return f"{ps.root.name}.{ps.root.entry}" if ps.root.entry else None


def package_libs(ps: resolve.PackageSet):
    """The libraries of a package set, each complete before any module is checked: every library holds the modules
    of exactly the packages visible to its package (check_package_set, check_package_set_plans)."""
    libs = {p.identity: names.Library(ps.rec) for p in ps.packages.values()}
    session = Session()                            # the package modules' tables, built once for this check
    for p in ps.packages.values():                 # every library is complete before any module is checked
        lib = libs[p.identity]
        for m in p.modules.values():
            for imp in m.imports:
                pkg_name, rest = ps.split(p, imp["path"])
                if pkg_name == p.name and p.is_test_path(".".join(rest) if rest else (p.root or "")):
                    lib.test_modules.add(".".join(imp["path"]))
        lib.test_modules.update(f"{p.name}.{m}" for m in p.test_paths)
        visible = dict(ps.visible_packages(p))
        visible[p.name] = p
        for q in visible.values():
            for m in q.modules.values():
                if m.tree is None:
                    continue
                lm = names.LibraryModule(m.file, ps.rec, m.tree, q.identity)
                lm.library = libs[q.identity]
                lib.modules[f"{q.name}.{m.path}"] = lm
                if q.root == m.path:
                    lib.modules[q.name] = lm
    session.web_entry_libraries = tuple(libs.values())  # session checks see the entry head, not its ordinary names
    return libs, session


def seed_inferred_consts(ps: resolve.PackageSet, libs, session: Session, entry: Optional[str]) -> None:
    """Note every unannotated module constant before any module is typed, so an importer sees the initialiser's
    type whichever module is checked first (D-54.4). Each round can see what the previous round noted. The seed's
    records are discarded; the real pass reports them."""
    modules = [(p, m) for p in ps.packages.values() for m in p.modules.values() if m.tree is not None]
    for _ in range(max(len(modules), 1)):
        before = len(session.inferred_consts)
        for p, m in modules:
            key = f"{p.name}.{m.path}"
            dc = DeclChecker(libs[p.identity], os.path.abspath(m.file), key, p.identity, session, entry)
            dc.load(m.tree)
            Typer(dc).seed_consts(m.tree)
        if len(session.inferred_consts) == before:
            break


def check_package(ps: resolve.PackageSet, lint_options=None) -> List[dict]:
    """Load/name findings and the type pass; warnings never suppress a judgement."""
    records = ps.run()
    if not any(r.get("severity") == "error" for r in records):
        records += check_package_set(ps, lint_options)
    for record in records:
        # Name/load records already use repository-relative paths, independent of cwd.
        if os.path.isabs(record["file"]):
            record["file"] = resolve.rel(record["file"])
    return records


def check_package_set(ps: resolve.PackageSet, lint_options=None) -> List[dict]:
    """Every module of every package in the set, each seeing exactly the packages visible to it."""
    from checker import architecture
    policies, out = architecture.policies(ps)
    out = ps.namespace_records() + out           # a package named in the standard library's namespace (4.1; D-3021)
    architecture_calls = []
    entry = entry_key(ps)
    libs, session = package_libs(ps)
    seed_inferred_consts(ps, libs, session, entry)
    for p in ps.packages.values():
        from checker import api
        package_options = lint_options or (api.Options() if "lint" in p.manifest else None)
        for m in p.modules.values():
            if m.tree is None:
                continue
            key = f"{p.name}.{m.path}"
            # Facts use source identity, never the caller-relative diagnostic spelling (D-668).
            source_file = os.path.abspath(m.file)
            display_file = resolve.rel(source_file)
            global RECORD_TYPES
            previous_record_types = RECORD_TYPES
            RECORD_TYPES = RECORD_TYPES or bool(policies)
            try:
                if package_options is None:
                    records = names.collect_import_lints(lambda: check_tree(libs[p.identity], m.tree, source_file, key, p.identity, session, entry, architecture_enabled=bool(policies)))
                else:
                    from checker import api
                    opts = package_options.with_project(p.lint)
                    records = names.with_import_lints(opts.strict, lambda: check_tree(libs[p.identity], m.tree, source_file, key, p.identity, session, entry, architecture_enabled=bool(policies)))
                    if p is ps.root and not any(r.get("severity") == "error" for r in records):
                        records += api.lints(LAST_TYPER, m.tree, opts.strict, opts.local)
            finally:
                RECORD_TYPES = previous_record_types
            records += architecture.check_module(LAST_TYPER, m.tree, key, policies)
            architecture_calls.extend(LAST_TYPER.architecture_calls)
            IMPLIED[display_file] = IMPLIED[source_file]
            SNAPSHOT_KINDS[display_file] = SNAPSHOT_KINDS[source_file]
            for record in records:
                # a record names its file with `/` on every host (diagnostics.make), the source in the host's form
                if record.get("file") in (source_file, source_file.replace(os.sep, "/")):
                    record["file"] = display_file
            out += records
    out += architecture.check_calls(architecture_calls, policies)
    # modules that use the Dependency injection kit were read elaborated (project.py); its findings join the
    # core's as fortis-di reports them (D-90)
    return elaboration.report(out, [m for p in ps.packages.values() for m in p.modules.values()])


def check_package_set_plans(ps: resolve.PackageSet) -> List[dict]:
    """Apply the application's native plan to every loaded package, including dependencies.
    Each module retains its own visibility and policy-site identity (LR 11.4, X-761)."""
    from . import plans
    out: List[dict] = []
    entry = entry_key(ps)
    libs, session = package_libs(ps)
    for p in ps.packages.values():
        for m in p.modules.values():
            if m.tree is None:
                continue
            key = f"{p.name}.{m.path}"
            out += plans.check_module(libs[p.identity], m.tree, root_relative(m.file), key, p.identity, session, entry)
    return out
