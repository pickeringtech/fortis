"""The effect report (R30, LR 11.3, X-855 to X-857): `fortis effects` and the claims `fortis fmt --claims` adds.

One row per function and method with a body (a lambda, a test, a `convert` member, a `cleanup` and a mixin's
members are not rows: a mixin's body is checked at each application, so it has no one summary), in source order.
Each row gives the effect set the checker computed for the body (its summary, never recomputed here), the claims
written on the declaration (its contracts, then its modifiers in canonical order), and the claims that would also
hold: `pure` and `noalloc`, by the rule `--lint-level strict` uses for E-EFF-070 (`supported`). The production
toolchain gives the same rows (compiler/crates/fortis-types/src/effect_report.rs); conformance/tools/frontend_check.py
compares them on the corpus and the pilot."""
from __future__ import annotations

import json
from typing import List, Optional

from checker.effects import EFFECTS, PURE_FORBIDS
from tree import child, children, direct_tokens, find, name, tokens

# the modifier words in their canonical order (7.1; the grammar's `modifiers`)
ORDER = ("trusted", "pure", "noalloc", "async", "try", "recovers")
CLAIMS = ("pure", "noalloc")


def observed(ty) -> set:
    """The functions and methods (`f`, `Type.m`) carrying a core `@observe(Schema)`: the plan rejects `noalloc` on
    them (LR 11.4, E-EFF-030), so it is never proposed (D-964)."""
    from checker import plans
    return {label for label, _, _, _ in plans.observations(ty.dc)}


def supported(ty, sig, summary, is_observed: bool = False) -> List[str]:
    """The claims among `pure` and `noalloc` that a body proves (LR 11.3): its summary has none of the effects the
    claim excludes, not even a possible or unknown one; `pure` also needs a signature that takes no authority. A
    bodiless declaration and a body with dependent operations (a type parameter's cleanup, display or bound
    operation) prove nothing, and an observed function never proves `noalloc` (LR 11.4). Shared by the effect report
    and E-EFF-070."""
    if sig.body is None or summary is None or summary.terms:
        return []
    effects = set(summary.effects)
    out = []
    if not effects & set(PURE_FORBIDS) and not ty.authority_params(sig):
        out.append("pure")
    if "alloc" not in effects and not is_observed:
        out.append("noalloc")
    return out


def implements(ty, d, member: str) -> bool:
    """Whether method `member` of type `d` implements a member of an interface `d` implements (directly, by an
    `implement` block, or through the interface's parents) or a requirement of a mixin `d` applies (9.3, 9.6)."""
    interfaces = list(d.implements)
    key = d.as_named().interface_key()
    interfaces += [i for i, target, _, _ in ty.table.implement_blocks if target.interface_key() == key]
    for i in interfaces:
        idecl = ty.dc.resolve_type(i)
        if idecl is not None and ty.effect_member(idecl, member) is not None:
            return True
    for mx in d.mixins:
        md = ty.dc.resolve_type(mx)
        if md is not None and md.kind == "mixin" and ("requires:" + member) in md.methods:
            return True
    return False


def functions(ty):
    """(name, signature, summary label, exported, implements) of every function and method with a body that the
    checked module declares."""
    out = []
    for d in ty.table.decls.values():
        if d.module != ty.module:
            continue
        if d.kind == "func" and d.sig is not None and d.sig.body is not None:
            out.append((d.name, d.sig, f"function {d.name}", d.exported, False))
        elif d.kind in ("class", "enum"):
            for member, sig in d.methods.items():
                if sig.body is None or sig.node is None:
                    continue
                out.append((f"{d.name}.{member}", sig, f"method {d.name}.{member}", sig.exported, implements(ty, d, member)))
    for _, target, module, node in ty.table.implement_blocks:
        if module != ty.module:
            continue
        for m in children(node):
            if name(m) != "implementMember":
                continue
            head = find(m, "methodHead")
            sig = ty.dc.signature(head, True, find(m, "funcBody"))
            if sig.body is not None:
                exported = any(t.text == "export" for t in direct_tokens(m))
                out.append((f"{target.name}.{sig.name}", sig, f"method {target.name}.{sig.name}", exported, True))
    return out


def position(sig):
    tok = next((t for t in direct_tokens(sig.node) if t.text == "func"), None) if sig.node is not None else None
    return (tok.line, tok.col) if tok else (1, 1)


def ordered(contracts, words) -> List[str]:
    """Claims as the grammar writes them: contracts first, then modifiers in canonical order."""
    return list(contracts) + [w for w in ORDER if w in words]


def written(sig):
    """The claims the declaration's head writes: its contract names and its modifier words (a signature's modifiers
    also hold those its contracts expand to)."""
    mods = child(sig.node, "modifiers") if sig.node is not None else None
    words = [t.text for t in tokens(mods)] if mods is not None else []
    return [w for w in words if w[:1].isupper()], [w for w in words if w in ORDER]


def rows(ty, file: str) -> List[dict]:
    """The report's rows for the module `ty` checked, in source order."""
    out = []
    marked = observed(ty)
    for nm, sig, label, exported, impl in functions(ty):
        summary = ty.summaries.get(label)
        effects = summary.effects if summary is not None else {}
        contracts, words = written(sig)
        claimed = ty.expanded_mods(sig)
        adds = [c for c in supported(ty, sig, summary, nm in marked) if c not in claimed]
        line, column = position(sig)
        out.append({"kind": "effects", "file": file, "line": line, "column": column, "name": nm, "exported": bool(exported),
                    "implements": impl, "inferred": [e for e in EFFECTS if e in effects], "written": ordered(contracts, words),
                    "could_be": ordered(contracts, set(words) | set(adds)), "adds": adds})
    return sorted(out, key=lambda r: (r["line"], r["column"]))


def text(rows: List[dict]) -> str:
    """The rows as aligned text, as the owner's preview shows them; a report over several files names each file."""
    if not rows:
        return ""
    cells = [(r["name"], "inferred {" + ", ".join(r["inferred"]) + "}", "written " + (" ".join(r["written"]) or "-"),
              "could be: " + " ".join(r["could_be"]) if r["adds"] else "(as written)") for r in rows]
    widths = [max(len(c[i]) for c in cells) for i in range(3)]
    files = []
    for r in rows:
        if r["file"] not in files:
            files.append(r["file"])
    out = []
    for i, (r, c) in enumerate(zip(rows, cells)):
        if len(files) > 1 and (i == 0 or rows[i - 1]["file"] != r["file"]):
            out.append(("" if i == 0 else "\n") + r["file"])
        out.append("   ".join(c[j].ljust(widths[j]) for j in range(3)) + "   " + c[3])
    return "\n".join(out) + "\n"


def line(row: dict) -> str:
    return json.dumps(row, sort_keys=True)


def error_records(records) -> Optional[list]:
    errors = [r for r in records if r.get("severity", "error") == "error" and r.get("code")]
    return errors or None
