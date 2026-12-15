"""Linking a package program for the kernel (Language Reference 4.1-4.5, LANG-04-04; X-136).

The kernel runs one table of declarations. A name declared by two modules (two packages' `Item`, two versions of
one package, two modules' private `parse`) is entered under a program-unique key, `name@module`, where a module of a
package linked at two versions carries its version (`ver.greet.greet@2.0.0`). Every other name keeps its own
spelling, so a program without collisions links exactly as before.

Each module gets a scope: the key of every name it may write, its own declarations and its imports' members, and
`alias.name` for each name of a module it imports whole. Type names are upper case and name nothing else, so the
linker renames them in the module's tree; functions and constants share lower case with locals and keep their
spelling in the tree, and the linker notes the key of each on its token (`Token.key`), so that the module that wrote a name
decides what it names, also where another module's code evaluates it: a field's default, a refinement's bound, an aspect's
default argument (D-2358). The kernel asks the running module's scope for any other token. An aspect's name is renamed in the tree too, where it is declared and at each `@name` (11.8).

The library's names are names the kernel already knows by their own spelling, so a module's declaration of one is a
collision as well: of a core module's type, function, constant or aspect, or of one of a kit that a module of the program
imports (D-2345). An observation's name is also its schema's and its metric's, so it is qualified only for a second
declaration of the program or a core type, never for a kit's type of another kind.
"""
from __future__ import annotations

import os
import sys
from typing import Dict, List, Optional, Tuple

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "conformance", "tools"))

import elaboration  # noqa: E402
import lexer  # noqa: E402
import project  # noqa: E402
import tree  # noqa: E402
from tree import tokens  # noqa: E402

# declarations a module's code may name; tests, properties and implement blocks have no name to collide
TYPES = ("class", "enum", "error", "type", "observation", "interface", "mixin")
VALUES = ("func", "const", "aspect")
NAMED = TYPES + VALUES


class LinkedModule:
    def __init__(self, key: str, file: str, tree_, package):
        self.key, self.file, self.tree, self.package = key, file, tree_, package
        self.scope: Dict[str, str] = {}       # name or alias.name -> program key
        self.aliases: Dict[str, str] = {}     # import alias -> module key
        self.array_sizes: Dict[tuple, int] = {}
        self.property_domains: dict = {}
        self.test_capabilities: dict = {}
        self.optional_actions: dict = {}
        self.local_paths: set = set()
        self.variant_uses: dict = {}
        self.page_endpoints: set = set()
        self.origins: Optional[List[int]] = None   # the source line of each line of its text, when a kit elaborated it (D-1735)
        self.source_lines = 0                      # the lines past which its text is generated (D-3016)


class Link:
    def __init__(self):
        self.modules: Dict[str, LinkedModule] = {}
        self.colliding: set = set()
        self.package = True                   # False for a module on its own, whose one scope tells it from the library

    def key(self, module_key: str, name: str) -> str:
        return f"{name}@{module_key}" if name in self.colliding else name


def core_names(kinds=TYPES):
    from interpreter.eval import library
    return {d["name"] for m in library().values() for d in tree.declarations(m["tree"]) if d["kind"] in kinds and d["name"]}


def imported_kit_names(modules, kinds) -> set:
    """The names of these kinds that every kit declares which one of the modules imports, whole or by member, or which such a
    kit imports itself (reference/library/kits): the import in another module names the kit's, as the checkers read it,
    and never a module's declaration of the same name (LR 4.3; D-2345)."""
    from interpreter.eval import kit_trees
    kits = kit_trees()
    todo = [".".join(imp["path"]) for lm in modules for imp in tree.imports(lm.tree)]
    seen: set = set()
    while todo:
        path = todo.pop()
        if path in kits and path not in seen:
            seen.add(path)
            todo += [".".join(imp["path"]) for imp in tree.imports(kits[path])]
    return {d["name"] for path in seen for d in tree.declarations(kits[path]) if d["kind"] in kinds and d["name"]}


def colliding(modules, declared) -> set:
    """The names that need a program key, of `declared` (name -> the kind of each declaration of it): a name that two modules
    declare, and one the library has, for one rule whether the program is a package or a file on its own (D-2294)."""
    core, kit = core_names(), imported_kit_names(modules, TYPES)
    values = core_names(VALUES) | imported_kit_names(modules, VALUES)
    return {n for n, kinds in declared.items()
            if len(kinds) > 1 or n in core or (n in values if kinds[0] in VALUES else kinds[0] != "observation" and n in kit)}


def single(module, file, rec):
    out = Link()
    out.package = False
    lm = LinkedModule("main", file, module, None)
    kinds = {d["name"]: [d["kind"]] for d in tree.declarations(module) if d["kind"] in NAMED and d["name"]}
    out.colliding = colliding([lm], kinds)
    if not out.colliding:
        return None, None
    lm.scope = {n: out.key(lm.key, n) for n in kinds}
    out.modules[lm.key] = lm
    rename_types(lm, rec)
    return out, lm


def link(ps, rec, entry_module: str) -> Tuple[Link, LinkedModule]:
    """Every module of the package set, freshly parsed, with its key, scope and renamed type names."""
    counts: Dict[str, int] = {}
    for p in ps.packages.values():
        counts[p.name] = counts.get(p.name, 0) + 1
    out = Link()
    by_package: Dict[int, Dict[str, LinkedModule]] = {}
    from checker import check
    from checker.decls import root_relative
    from interpreter.type_facts import array_sizes, property_domains, optional_actions, test_capabilities
    libs, session = check.package_libs(ps)
    entry: Optional[LinkedModule] = None
    declared: Dict[str, List[str]] = {}                   # name -> the kind of each declaration
    for p in ps.packages.values():
        for mpath, m in p.modules.items():
            key = f"{p.name}.{mpath}" + (f"@{p.version}" if counts[p.name] > 1 else "")
            src = open(m.file, encoding="utf-8", newline="").read()
            # Replay the same package graph used to fix model statements at check time.
            with project.with_model_packages(ps.packages.values()):
                # relative to the checkout with `/`, absolute on another drive (Windows has no relative path there)
                src, _, origins, source_lines = elaboration.read(root_relative(m.file), src)
            from checker import check
            t = rec.parse(lexer.lex(src), "module")
            if not p.include_tests:
                from project import program_tree
                program_tree(t)
            t = check.elaborate_captures(t, m.file)
            lm = LinkedModule(key, m.file, t, p)
            lm.origins = origins            # the source line of each line of `src` (D-1735)
            lm.source_lines = source_lines  # the lines past which `src` is generated (D-3016)
            lm.array_sizes = array_sizes(t, libs[p.identity], m.file, f"{p.name}.{mpath}", p.identity, session, check.entry_key(ps))
            lm.optional_actions = optional_actions(t, libs[p.identity], m.file, f"{p.name}.{mpath}", p.identity, session, check.entry_key(ps), local_paths=lm.local_paths, page_endpoints=lm.page_endpoints, variant_uses=lm.variant_uses)
            lm.property_domains = property_domains(t, libs[p.identity], m.file, f"{p.name}.{mpath}", p.identity, session, check.entry_key(ps))
            lm.test_capabilities = test_capabilities(t, libs[p.identity], m.file, f"{p.name}.{mpath}", p.identity, session, check.entry_key(ps))
            from checker.html import apply_expansions
            apply_expansions(t, m.file)
            out.modules[key] = lm
            by_package.setdefault(id(p), {})[mpath] = lm
            if p is ps.root and mpath == entry_module:
                entry = lm
            for d in tree.declarations(t):
                if d["kind"] in NAMED and d["name"]:
                    declared.setdefault(d["name"], []).append(d["kind"])
    out.colliding = colliding(list(out.modules.values()), declared)
    names_of = {k: [d["name"] for d in tree.declarations(lm.tree) if d["kind"] in NAMED and d["name"]] for k, lm in out.modules.items()}
    for lm in out.modules.values():
        for n in names_of[lm.key]:
            lm.scope[n] = out.key(lm.key, n)
        visible = ps.visible_packages(lm.package)
        for imp in tree.imports(lm.tree):
            pkg_name, rest = ps.split(lm.package, imp["path"])
            if pkg_name is None or pkg_name == "fortis" or pkg_name not in visible:
                continue
            target_pkg = visible[pkg_name]
            mpath = ".".join(rest) if rest else target_pkg.root
            target = by_package.get(id(target_pkg), {}).get(mpath)
            if target is None:
                continue
            if imp["members"]:
                for n in imp["members"]:
                    lm.scope.setdefault(n, out.key(target.key, n))
            else:
                alias = imp["alias"] or imp["path"][-1]
                lm.aliases[alias] = target.key
                for n in names_of[target.key]:
                    lm.scope[f"{alias}.{n}"] = out.key(target.key, n)
        rename_types(lm, rec)
    assert entry is not None, f"no module {entry_module} in {ps.root.name}"
    return out, entry


def renamed(lm: LinkedModule, ts, i) -> Optional[str]:
    """The program key of the upper-case token `ts[i]`, when it differs from its spelling: `alias.Type` by the
    alias's module; any other member after `.` (an enum's variant, a type's constant) is not a module-level name."""
    t = ts[i]
    if i >= 1 and ts[i - 1].text == ".":
        alias = ts[i - 2].text if i >= 2 and ts[i - 2].kind == "LOWER" else None
        k = lm.scope.get(f"{alias}.{t.text}") if alias in lm.aliases else None
    else:
        k = lm.scope.get(t.text)
    return k if k is not None and k != t.text else None


def note_name(lm: LinkedModule, t) -> None:
    """What this module means by a lower-case name, on its token: the program key of the declaration it sees, and the module
    that an alias of its imports names. A name it does not see has neither: it is a local or the library's, also where
    another module declares one (D-2365)."""
    if t.text in lm.scope:
        t.key = lm.scope[t.text]
    if t.text in lm.aliases:
        t.module_ref = lm.aliases[t.text]


def rename_types(lm: LinkedModule, rec):
    """Upper-case names that collide take their program key, in the tree and in each string's `${...}`: a segment is
    parsed here, renamed like the tree, and kept on its token for the kernel (a key is not lexically a name, so the
    segment's text cannot carry it)."""
    ts = tokens(lm.tree)
    for i, t in enumerate(ts):
        if t.kind == "LOWER" and i and ts[i - 1].text == "@":
            t.text = lm.scope.get(t.text, t.text)                 # `@name`: an aspect, the one use of `@`
        elif t.kind == "LOWER":
            note_name(lm, t)
        elif t.kind == "UPPER" and not getattr(t, "_block_origin", None):
            k = renamed(lm, ts, i)
            if k is not None:
                t.text = k
        elif t.kind == "STR" and "${" in t.text:
            trees = {}
            from checker.typer import Typer
            for hole, src in enumerate(segments(t.text[1:-1])):
                node = rec.parse(Typer.hole_tokens(t, hole, src), "expr")
                sts = tokens(node)
                for n in range(len(sts)):
                    if sts[n].kind == "LOWER":
                        note_name(lm, sts[n])
                    if sts[n].kind == "UPPER":
                        k = renamed(lm, sts, n)
                        if k is not None:
                            sts[n].text = k
                trees[hole, src] = node
            t.interp_trees = trees
    for d in tree.declarations(lm.tree):
        if d["kind"] == "aspect":
            own = [t for t in tree.children(d["node"]) if isinstance(t, lexer.Token)]
            for at, t in enumerate(own):
                if t.kind == "LOWER" and own[at - 1].text in ("aspect", "="):      # its name, and the aspect it specialises
                    t.text = lm.scope.get(t.text, t.text)


def segments(body: str):
    """The source of each `${...}` of a string's body, scanned as the kernel's interpolation scans it."""
    i = 0
    while i < len(body):
        if body[i] == "\\":
            i += 2
        elif body.startswith("${", i):
            depth, j = 1, i + 2
            while depth and j < len(body):
                depth += {"{": 1, "}": -1}.get(body[j], 0)
                j += 1
            yield body[i + 2:j - 1]
            i = j
        else:
            i += 1
