"""Pool work that native code runs on the scheduler's thread, named when the program is checked (LR 4.1, 12.5; X-1451;
D-3045, D-3046): the warning `E-INT-004`, which the native build also writes, so that an agent reading `fortis check`
learns of it without a build. Never a silent fallback.

The shapes are the native lowering's (compiler/crates/fortis-lower/src/pool.rs `parallel` and `blocking`), judged on
what the checker sees:

- `launchParallel(f(...))`: its future is not a call of a declared `async` function written at the launch; the
  function is generic; an argument or the result holds a value native code keeps on the program's thread (a function
  value, a `dynamic` value, a type parameter's value, a `Random`, a kit's per-request or transaction handle); or the
  function, or an `async` function of this module it awaits, opens a `scope`, awaits `Clock.sleep`, `Mutex.lock` or
  `join`, or awaits a future that is not a call of a declared `async` function.
- `launchBlocking(work)`: the work is not a lambda written at the launch, or a capture or the result holds such a
  value.

What only the build can know is left to its record: an awaited `async` function of another module (the check follows
this module's), and, at run time, a test case's launches and work that finds every thread busy. The record never
changes the exit status. compiler/crates/fortis-types/src/typer/pool_placement.rs is the same judgement."""
from __future__ import annotations

from typing import Optional

from checker.decls import library_decl
from checker.types import DynamicT, FnT, LoanT, Named, OptionalT, RecordT, Refined, TupleT, TypeParam, Unknown

CODE = "E-INT-004"
RULE = "LANG-12-05"
# the standard `async` operations: each suspends on the scheduler's own executor (fortis-native task.rs)
SCHEDULER = ("Clock.sleep", "Mutex.lock", "join")
# the standard types whose native values may cross to a worker thread, and the standard types that may when what they
# hold may (fortis-lower pool.rs `named`)
PLAIN = frozenset({
    "Int", "Int64", "Int32", "Int16", "Int8", "UInt", "UInt64", "UInt32", "UInt16", "UInt8", "Byte", "Bool", "Float",
    "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView", "Scalar", "Bytes", "BytesView", "Void",
    "Never", "Failure", "Report", "AtomicInt", "AtomicBool", "Builder",
    "Console", "Clock", "Network", "Process", "Environment", "Supervisor", "SecretAccess", "RawSql", "FileSystem",
    "Path", "File", "Client", "Response", "Header", "Session", "CsrfToken", "Database", "Mailer", "Outbox",
})
HOLDERS = frozenset({"List", "ListView", "Array", "FixedList", "Map", "OrderedMap", "FixedMap", "Set", "Outcome",
                     "Secret", "VariantMap"})
# `Arc` natively, so they could cross; but pooled tasks run at once and ahead of their turns, so a shared value one of
# them changes, or a lock one of them holds, would not be met in the interpreter's order: work holding one stays on the
# scheduler's thread (review findings of 11 December; D-3048)
HANDLES = frozenset({"Shared", "Weak", "Mutex"})
HANDLE = "holds a `Shared`, `Weak` or `Mutex` handle, whose shared value pooled tasks running at once would not meet in the interpreter's order"
# the standard host authorities whose operations act outside the program: `launchParallel` work holding one stays on
# the scheduler's thread (fortis-lower pool.rs `WORLD`; review findings of 11 December; D-3048)
WORLD = frozenset({"FileSystem", "File", "Network", "Client", "Database", "Mailer", "Outbox", "Process", "RawSql", "Clock",
                   "Environment", "Supervisor", "SecretAccess", "Session"})
# the standard types the runtime represents (fortis-lower lib.rs `BUILTIN_TYPES` and the kits' `rt::` types in types.rs):
# judged by name; the library's other classes and enums are lowered from their declarations, and judged by their fields
# (deep review of 11 December, P1-6.1; D-3163)
RUNTIME = frozenset({
    "Void", "Never", "Bool", "Int", "Int8", "Int16", "Int32", "Int64", "UInt", "UInt8", "UInt16", "UInt32", "UInt64", "Byte",
    "Float", "Float32", "Decimal", "Duration", "Timestamp", "String", "StringView", "Scalar", "Bytes", "BytesView", "List",
    "ListView", "Array", "FixedList", "Map", "OrderedMap", "FixedMap", "Set", "Outcome", "Failure", "Report", "Shared",
    "Weak", "Mutex", "AtomicInt", "AtomicBool", "Builder", "ListCursor", "Capabilities", "Console", "Clock", "Random",
    "Network", "Process", "Environment", "Supervisor", "SecretAccess", "RawSql", "FileSystem", "Must", "Text", "Host",
    "Path", "Failures", "Future", "Task", "Scope", "Guard", "Secret", "File", "Session", "CsrfToken", "Logger",
    "RequestContext", "RunningServer", "Client", "Response", "Header", "Tls", "Mailer", "Outbox", "TestIssuer", "Queue",
    "TaskContext", "Database", "Db", "Tx", "Connection", "PublicProblem", "MutexGuard", "VariantMap",
})
AUTHORITY = ("holds a host authority other than a `Console` (a `FileSystem`, a `Network`, a `Clock`, a `Database`, an "
             "`Outbox` and the like), whose effects tasks running at once would make out of the interpreter's order")
BOUND = ("natively holds a value bound to the program's thread (a function value, a `dynamic` value, a type parameter's "
         "value, a `Random`, or a kit's per-request or transaction handle)")


def key(module: str, label: str) -> str:
    return f"{module}|{label}"


def callee_label(d, sig) -> str:
    return f"function {sig.name}" if d is None or d.kind == "func" else f"method {d.name}.{sig.name}"


def operation(d, sig) -> str:
    return sig.name if d is None or d.kind == "func" else f"{d.name}.{sig.name}"


def source_name(label: str) -> str:
    """The function a body label names, as the build's record names it (fortis-lower gen.rs `source_name`)."""
    if label.startswith("function "):
        return label[len("function "):]
    if label.startswith("method "):
        return label[len("method "):].rsplit(".", 1)[-1]
    return label


def crossing(ty, t, parallel=False) -> Optional[str]:
    """Why a value of `t` does not cross to a worker thread natively (fortis-lower pool.rs `crossing`), or None; for a
    `launchParallel` argument, a host authority too (`reaches_the_world`)."""
    t = t.inner if isinstance(t, LoanT) else t
    if bound(ty, t, handles=True):
        return BOUND
    if bound(ty, t, handles=False):
        return HANDLE
    if parallel and bound(ty, t, handles=False, authorities=True):
        return AUTHORITY
    return None


def facts(ty) -> dict:
    return ty.pool_facts.setdefault(key(ty.module, ty.current_label), {"events": [], "scope": False, "awaits": []})


def active(ty) -> bool:
    # a mixin's body is typed only in each class's view, under the class's label, which is where the build follows it
    # and finds its launches (review findings of 11 December; D-3099, D-3164); a mixin of another module is another
    # file's, which the build alone follows
    return ty.final_pass and getattr(ty, "current_label", None) is not None and not getattr(ty, "pool_foreign_view", False)


def in_body(ty) -> bool:
    """Whether what is typed now is the body's own code: a lambda's body is a function of its own, which the build follows
    only where the body calls or awaits it (fortis-lower pool.rs)."""
    return active(ty) and not getattr(ty, "pool_lambda_depth", 0)


def note_call(ty, call_decl, sig, arg_types, tok, mapping=None):
    """Every call's callee, its receiver (`self`) when a method call gave one, its argument types and its result, its
    type parameters given their arguments, at its name token."""
    if not active(ty):
        return
    receiver = ty.pool_receivers.get((tok.line, tok.col))
    subst = (lambda t: ty.subst(t, mapping)) if mapping else (lambda t: t)
    args = ([("self", receiver)] if receiver is not None and sig.receiver is not None else []) + [(p[0], t) for p, t, _ in arg_types]
    params = ([("self", receiver)] if receiver is not None and sig.receiver is not None else []) + [(p[0], subst(p[1])) for p in sig.params]
    ty.pool_calls[(tok.line, tok.col)] = (call_decl, sig, args, params, subst(sig.ret))
    if in_body(ty) and call_decl is not None and library_decl(call_decl) and operation(call_decl, sig) in SCHEDULER:
        facts(ty)["events"].append(((tok.line, tok.col), f"`{source_name(ty.current_label)}` reaches `{operation(call_decl, sig)}`, which suspends on the scheduler's executor"))


def note_await(ty, at, operand, call_name_token):
    """An `await` in the body being typed: the declared `async` function it follows, or why it suspends on the
    scheduler's executor."""
    if not in_body(ty):
        return
    f = facts(ty)
    who = source_name(ty.current_label)
    ctok = call_name_token(operand)
    target = ty.pool_calls.get((ctok.line, ctok.col)) if ctok is not None else None
    where = (at.line, at.col)
    if target is None:
        f["events"].append((where, f"`{who}` awaits a future the build does not follow to a declared `async` function, which may suspend on the scheduler's executor"))
        return
    d, sig = target[0], target[1]
    if d is not None and library_decl(d):
        if operation(d, sig) in SCHEDULER:
            f["events"].append((where, f"`{who}` awaits `{operation(d, sig)}`, which suspends on the scheduler's executor"))
        else:
            f["events"].append((where, f"`{who}` awaits a future the build does not follow to a declared `async` function, which may suspend on the scheduler's executor"))
        return
    if "async" in sig.modifiers and (d is None or d.kind != "interface") and "trusted" not in sig.modifiers:
        f["awaits"].append(key(d.module if d is not None else ty.module, callee_label(d, sig)))
    else:
        f["events"].append((where, f"`{who}` awaits a future the build does not follow to a declared `async` function, which may suspend on the scheduler's executor"))


def note_scope(ty):
    if in_body(ty):
        facts(ty)["scope"] = True


def note_launch(ty, method, tok, operand, captures):
    """A pool launch: its method, its name token, the operand and, for a lambda written there, its captures as
    (name, marker, type)."""
    if active(ty):
        ty.pool_launches.append((method, tok, operand, captures))


def reason_of(fact: dict, label: str) -> Optional[str]:
    if fact["scope"]:
        return f"`{source_name(label)}` opens a `scope`, whose tasks run on the scheduler's executor"
    if fact["events"]:
        return min(fact["events"], key=lambda e: e[0])[1]
    return None


def scheduler_bound(ty, root: str) -> Optional[str]:
    """The first reason the `async` function `root`, or one it awaits, suspends on the scheduler's executor, in the
    build's order (`scheduler_bound` in fortis-lower pool.rs); None when none does. Another module's function is not
    followed."""
    seen, pending = set(), [root]
    while pending:
        k = pending.pop()
        if k in seen:
            continue
        seen.add(k)
        fact = ty.pool_facts.get(k)
        if fact is None:
            continue
        why = reason_of(fact, k.split("|", 1)[1])
        if why is not None:
            return why
        pending.extend(fact["awaits"])
    return None


def bound(ty, t, seen=None, handles=True, authorities=False) -> bool:
    """Whether a value of `t` is one native code keeps on the program's thread (fortis-lower pool.rs `sendable`), its
    `Shared`, `Weak` and `Mutex` handles of such values counted as crossing when `handles`, and a host authority that
    acts outside the program counted as kept when `authorities`."""
    seen = set() if seen is None else seen
    if isinstance(t, LoanT):
        return True
    if isinstance(t, (FnT, DynamicT, TypeParam, Unknown)):
        return True
    if isinstance(t, OptionalT):
        return bound(ty, t.inner, seen, handles, authorities)
    if isinstance(t, TupleT):
        return any(bound(ty, x, seen, handles, authorities) for x in t.items)
    if isinstance(t, RecordT):
        return any(bound(ty, x, seen, handles, authorities) for _, x in t.fields)
    if isinstance(t, Refined):
        return bound(ty, t.base, seen, handles, authorities)
    if not isinstance(t, Named):
        return True
    if t.name.startswith("$"):            # a literal's or an interpolation's text is a String
        return False
    d = ty.decl_of(t)
    if d is not None and not library_decl(d):
        if d.kind == "type" and d.alias is not None:
            # a generic newtype's representation, its type parameters given the arguments (M4; D-3164)
            subst = dict(zip(d.type_params, t.args))
            return bound(ty, ty.subst(d.alias, subst) if subst else d.alias, seen, handles, authorities)
        if d.kind == "error":
            return False
        if d.kind in ("class", "enum"):
            return fields_bound(ty, d, t, seen, handles, authorities)
        return True
    if t.name in PLAIN:
        return authorities and t.name in WORLD
    if t.name in HOLDERS or (handles and t.name in HANDLES):
        return any(bound(ty, a, seen, handles, authorities) for a in t.args)
    if d is not None and d.kind in ("class", "enum") and t.name not in RUNTIME and not runtime_handle(d):
        return fields_bound(ty, d, t, seen, handles, authorities)
    return True


def runtime_handle(d) -> bool:
    """Whether a library class is a handle to the runtime's state: a `handle` field of a type other than `Void` (an
    OpenID provider's, an issuer's), whose operations read the request their thread serves (fortis-lower pool.rs
    `library_data`). A kit's private `handle: Void` holds nothing."""
    h = d.fields.get("handle") if d.kind == "class" else None
    return h is not None and not (isinstance(h[0], Named) and h[0].name == "Void")


def mentions_param(t) -> bool:
    """Whether a type names a type parameter anywhere (fortis-lower gen.rs `mentions_type_param`)."""
    if isinstance(t, TypeParam):
        return True
    if isinstance(t, LoanT):
        return mentions_param(t.inner)
    if isinstance(t, OptionalT):
        return mentions_param(t.inner)
    if isinstance(t, TupleT):
        return any(mentions_param(x) for x in t.items)
    if isinstance(t, RecordT):
        return any(mentions_param(x) for _, x in t.fields)
    if isinstance(t, Refined):
        return mentions_param(t.base)
    if isinstance(t, FnT):
        return any(mentions_param(x) for x in t.params) or mentions_param(t.ret)
    if isinstance(t, (Named, DynamicT)):
        return any(mentions_param(a) for a in getattr(t, "args", ()))
    return False


def fields_bound(ty, d, t, seen, handles, authorities) -> bool:
    """`bound` of a class or enum by its type arguments and its fields (or its variants' fields)."""
    if any(bound(ty, a, seen, handles, authorities) for a in t.args):
        return True
    ident = f"{d.module}.{d.name}"
    if ident in seen:
        return False
    seen.add(ident)
    subst = dict(zip(d.type_params, t.args))
    parts = [ft for ft, _, _ in d.fields.values()] if d.kind == "class" else [pt for fs in d.variants.values() for _, pt in fs]
    out = any(bound(ty, ty.subst(p, subst) if subst else p, seen, handles, authorities) for p in parts)
    seen.discard(ident)
    return out


def is_lambda(ty, operand) -> bool:
    from lexer import Token
    from tree import name
    core = ty.core_expr(operand) if operand is not None else None
    return core is not None and not isinstance(core, Token) and name(core) == "lambda"


def parallel_reason(ty, operand, call_name_token) -> Optional[str]:
    """Why native code runs this `launchParallel` future on the scheduler's thread (fortis-lower pool.rs `parallel`)."""
    ctok = call_name_token(operand) if operand is not None else None
    target = ty.pool_calls.get((ctok.line, ctok.col)) if ctok is not None else None
    if target is None:
        return "its future is not a call of an `async` function written at the launch"
    d, sig, args, params, ret = target
    if d is not None and (library_decl(d) or d.kind == "interface") or "async" not in sig.modifiers or "trusted" in sig.modifiers:
        return "its future is not a call of an `async` function written at the launch"
    # a type parameter anywhere in a parameter's declared type, its receiver's included, or a `where` bound of the
    # function or its class, makes it generic, as the build judges it (P1-1, M1; D-3162)
    held_params = d is not None and d.kind in ("class", "enum") and d.type_params and sig.receiver is not None
    if sig.where or (d is not None and getattr(d, "where", None)) or held_params or any(mentions_param(p[1]) for p in sig.params):
        return f"`{sig.name}` is generic"
    given = dict(args)
    for pname, declared in params:
        why = crossing(ty, given.get(pname, declared), parallel=True)
        if why is not None:
            return f"its argument `{pname}` {why}"
    why = crossing(ty, ret)
    if why is not None:
        return f"its result {why}"
    return scheduler_bound(ty, key(d.module if d is not None else ty.module, callee_label(d, sig)))


def blocking_reason(ty, tok, operand, captures) -> Optional[str]:
    """Why native code runs this `launchBlocking` work on the scheduler's thread (fortis-lower pool.rs `blocking`)."""
    if not is_lambda(ty, operand):
        return "its work is not a lambda written at the launch"
    for cname, marker, t in captures:
        if marker in ("alias", "editable"):
            return f"it captures `{cname}` as a loan, which never leaves its owner's thread"
        why = crossing(ty, t) if t is not None else None
        if why is not None:
            return f"its capture `{cname}` {why}"
    target = ty.pool_calls.get((tok.line, tok.col))
    work = dict(target[2]).get("work") if target is not None else None
    work = work.inner if isinstance(work, LoanT) else work
    if isinstance(work, FnT) and crossing(ty, work.ret) is not None:
        return f"its result {crossing(ty, work.ret)}"
    return None


def report(ty, call_name_token):
    """Write the warnings for the launches of this module's bodies, in source order."""
    errors = {r["line"] for r in ty.records if r.get("code") == "E-ASY-003"}
    named = set()
    for method, tok, operand, captures in sorted(ty.pool_launches, key=lambda x: (x[1].line, x[1].col)):
        # a mixin's launch is noted in each class's view: named once
        if tok.line in errors or (tok.line, tok.col) in named:
            continue
        named.add((tok.line, tok.col))
        if method == "launchParallel" and not is_lambda(ty, operand):
            why = parallel_reason(ty, operand, call_name_token)
            what, pool, where = "this future", "parallel", "the CPU worker pool"
        else:
            why = blocking_reason(ty, tok, operand, captures)
            what, pool, where = "this work", "blocking", "the blocking pool"
        if why is None:
            continue
        reason = f"`{method}` runs {what} on the scheduler's thread natively, not on {where}: {why}"
        r = ty.dc.rec(CODE, f"{reason}; it runs correctly, one task at a time with the scheduler's other tasks", RULE, tok,
                      {"pool": pool, "reproduction": reason})
        r["severity"] = "warning"
