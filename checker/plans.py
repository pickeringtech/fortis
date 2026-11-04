"""Plan compatibility (Language Reference 11.4; PROG-VM-04; LANG-11-03): a build-time step, separate from type
checking, whose records name the policy site. The reference toolchain runs it before `run` and `test`, as the
production toolchain does before `build`, `vm`, `native` and `test` (compiler/crates/fortis-types/src/plans.rs).

A `noalloc` function carrying `@observe(Schema)` emits that schema's record at every exit. The current native
frame uses heap storage even for an empty schema, which conflicts with the claim: `E-EFF-030` at the `@observe` site."""
from __future__ import annotations

import os
import sys
from typing import List, Optional

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "conformance", "tools"))
import diagnostics  # noqa: E402
from tree import children, name, direct_tokens, find, tokens  # noqa: E402

from .decls import DeclChecker  # noqa: E402
from .typer import Typer  # noqa: E402


def check(lib, mtree, file: str) -> List[dict]:
    """One module in its own context: no package is visible to it."""
    return check_module(lib, mtree, file)


def check_module(lib, mtree, file: str, module: str = "main", package: str = "", session=None, entry: Optional[str] = "main") -> List[dict]:
    """One module as `check_tree` contexts it: the package-aware library resolves an imported type (an alias of
    `Int`, a sibling's class) exactly as the checker resolves it, so the step sees the field's real triviality.
    `entry` is that module's program entry (4.6), as `check_tree` receives it."""
    dc = DeclChecker(lib, file, module, package, session, entry)
    dc.load(mtree)
    return check_decls(dc, file)


def check_decls(dc, file: str) -> List[dict]:
    ty = Typer(dc)
    out = []
    for label, sig, at, schema in observations(dc):
        if "noalloc" not in ty.expanded_mods(sig):
            continue
        # The current native plan serialises every completion frame with
        # Vec/String storage, including empty and all-trivial schemas.
        out.append(diagnostics.make(
            "E-EFF-030",
            f"`{label}` is declared `noalloc`, but its observation frame ({schema}) uses allocating storage in the native plan: "
            "the plan conflicts with the claim at this policy site; remove the observation policy, or drop `noalloc`",
            "LANG-11-03", file, at.line, at.col,
            {"required_contract": "noalloc", "violating_effect": "alloc", "witness_path": f"@observe({schema}) -> native observation frame"}))
    return out


def observations(dc) -> List[tuple]:
    """(label, signature, `@` token, schema) of every core `@observe(Schema)` application in the module, whatever the
    function claims: the plan check rejects the `noalloc` ones, and the effect report never proposes `noalloc` for
    any of them (R30, D-964)."""
    out = []
    # `@observe` is the prelude's aspect only where this module's table resolves the name to it: an aspect the module
    # declares or imports under that name attaches no core observation, and the IR builder records none for it
    # (fortis-mir `core_aspect`), so it has no plan to conflict with (11.8; D-314)
    od = dc.table.get("observe")
    if od is not None and od.module != "fortis.prelude":
        return out
    for _, d in dc.table.decls.items():
        if d.module != dc.module_name:
            continue
        applications = []
        if d.kind == "func" and d.sig is not None:
            applications.append((d.name, d.sig, d.aspects))
        for member in children(d.node):
            if name(member) not in ("classMember", "enumMember", "mixinMember"):
                continue
            head = find(member, "methodHead")
            sig = next((sig for sig in d.methods.values() if sig.node is head), None)
            if sig is not None:
                applications.append((d.name + "." + sig.name, sig, [a for a in children(member) if name(a) == "aspectUse"]))
        for label, sig, aspects in applications:
            for a in aspects:
                ts = direct_tokens(a)
                if len(ts) < 2 or ts[1].text != "observe":
                    continue
                al = find(a, "argList")
                schema = next((t.text for t in tokens(al) if t.text[:1].isupper()), None) if al is not None else None
                sd = dc.table.get(schema) if schema else None
                if sd is None or sd.kind != "observation":
                    continue
                out.append((label, sig, ts[0], schema))
    return out
