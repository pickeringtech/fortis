"""Literal typing and assignability (DEL-11: Language Reference 3.5, 6.3 subtyping, 6.6, X-17).

A literal's type comes from its token: an integer literal is the exact interval `Int<v..v>` (so
it is assignable to every integer type and refinement whose range contains v, and `E-REF-001`
otherwise, reported as *violated*); a float literal is `Float` (`Float32` with the `f32` suffix); a
decimal literal is `Decimal`; a duration literal is `Duration`; a string literal without
interpolation is `StringView from static` and converts implicitly to `String` (the one implicit
conversion); with interpolation it is `String` and every interpolated expression must be
`Displayable`. `assignable(dc, have, want)` is the structural rule of 6.3 plus optional injection."""
from __future__ import annotations

from typing import Optional, Tuple

from checker.types import (failure_set, BOOL, DECIMAL, DURATION, FLOAT, INT, INT_TYPES, STRING, STRING_VIEW, DynamicT, FnT, LoanT, Named, OptionalT,
                           RecordT, Refined, TupleT, Type, TypeParam, Unknown, int_bounds)

STRLIT = Named("$strlit")
INTERP = Named("$interp")            # an interpolated literal: a fresh String (loanable as a view for a statement)
VIEW_OF = {("String", "StringView"), ("Bytes", "BytesView"), ("List", "ListView"), ("Array", "ListView"), ("FixedList", "ListView")}            # a string literal without interpolation: view or String by context
FLOAT32 = Named("Float32")


def snake_case(name: str) -> str:
    """A name as a configuration key, a metric or a label spells it (Platform 6.6, 10.1): an underscore before each
    capital that follows a lower-case letter or a digit, then lower case (`poolSize` and `pool_size` give
    `pool_size`); interpreter/config.py and interpreter/metrics.py `snake`, which every backend shares."""
    out = []
    for i, c in enumerate(name):
        if "A" <= c <= "Z" and i > 0 and ("a" <= name[i - 1] <= "z" or "0" <= name[i - 1] <= "9"):
            out.append("_")
        out.append(c.lower() if "A" <= c <= "Z" else c)
    return "".join(out)


def is_strlit(t: Type) -> bool:
    return t == STRLIT or (isinstance(t, Refined) and t.base == STRLIT)


def scalar_count(text: str) -> int:
    """Unicode scalars of a string literal's content (escapes resolved; no interpolation)."""
    body, i, n = text, 0, 0
    while i < len(body):
        if body[i] == "\\":
            i += 2
        else:
            i += 1
        n += 1
    return n


def decimal_spelling(text: str) -> str:
    """The `Decimal` literal of an integer literal's value (3.5, 6.4; X-1184, D-1664): a decimal spelling takes `d`
    (`1_000` gives `1_000d`), and a hexadecimal, binary or octal one is written in decimal first, since `d` after
    `0x10` is a hexadecimal digit (`0x10d` is the Int 269). fortis-types' `decimal_spelling`."""
    if text.lower().startswith(("0x", "0b", "0o")):
        return f"{int(text.replace('_', ''), 0)}d"
    return text + "d"


# The largest `Decimal` coefficient, 2^96 - 1, and scale (6.5): every backend represents a `Decimal` as a sign, a
# coefficient and a scale within these, as interpreter/numeric.py and fortis-runtime's decimal.rs do.
MAX_DECIMAL_COEFFICIENT = "79228162514264337593543950335"
MAX_DECIMAL_SCALE = 28


def decimal_literal_problem(text: str) -> Optional[Tuple[str, Optional[str]]]:
    """Why a `Decimal` literal (a DEC token, `12.50d`) does not fit `Decimal`, and, where rounding its fraction half to
    even at 28 digits makes it fit, that spelling (3.5, 6.5; X-1184, D-1669): its digits are its coefficient and its
    fractional digits its scale, exactly as every backend reads it. fortis-types' `decimal_literal_problem`."""
    t = text.rstrip("d").replace("_", "")
    ip, _, fp = t.partition(".")

    def fits(digits: str) -> bool:
        d = digits.lstrip("0")
        return len(d) < len(MAX_DECIMAL_COEFFICIENT) or (len(d) == len(MAX_DECIMAL_COEFFICIENT) and d <= MAX_DECIMAL_COEFFICIENT)

    digits = ip + fp
    if len(fp) <= MAX_DECIMAL_SCALE:
        if fits(digits):
            return None
        return (f"its digits {digits.lstrip('0')} are above the largest coefficient, {MAX_DECIMAL_COEFFICIENT} (2^96 - 1)", None)
    cut = len(ip) + MAX_DECIMAL_SCALE
    kept, rest = list(digits[:cut]), digits[cut:]
    up = rest[0] in "6789" or (rest[0] == "5" and (any(c != "0" for c in rest[1:]) or int(kept[-1]) % 2 == 1))
    if up:
        i = len(kept)
        while True:
            if i == 0:
                kept.insert(0, "1")
                break
            i -= 1
            if kept[i] == "9":
                kept[i] = "0"
            else:
                kept[i] = str(int(kept[i]) + 1)
                break
    kept_s = "".join(kept)
    why = f"it has {len(fp)} fractional digits, and a Decimal has at most {MAX_DECIMAL_SCALE}"
    if not fits(kept_s):
        return (why, None)
    whole, fraction = kept_s[:-MAX_DECIMAL_SCALE], kept_s[-MAX_DECIMAL_SCALE:]
    return (why, f"{whole.lstrip('0') or '0'}.{fraction}d")


def literal_type(tok) -> Type:
    k = tok.kind
    if k == "INT":
        t = tok.text.replace("_", "")
        v = int(t, 0) if t[:2].lower() in ("0x", "0b", "0o") else int(t)
        return Refined(INT, v, v, "exact")
    if k == "FLOAT":
        return FLOAT32 if tok.text.endswith("f32") else FLOAT
    if k == "DEC": return DECIMAL
    if k == "DUR": return DURATION
    if k in ("STR", "RAW"):
        if k == "STR" and "${" in tok.text:
            return INTERP
        n = scalar_count(tok.text[1:-1] if k == "STR" else tok.text[3:-3])
        return Refined(STRLIT, n, n, "scalars")          # a literal's scalar count is a fact (6.3)
    if k == "BYTES": return Named("BytesView")
    if k == "KW" and tok.text in ("true", "false"): return BOOL
    return Unknown("literal")


def negate(t: Type) -> Type:
    if isinstance(t, Refined) and t.base == INT and t.lo == t.hi and t.lo is not None:
        return Refined(INT, -t.lo, -t.lo, "exact")
    return t


def known(t: Type) -> bool:
    return not isinstance(t, Unknown)


def strip(t: Type) -> Type:
    return t.inner if isinstance(t, LoanT) else t


def concrete(t: Type) -> Type:
    """A literal's type once the context has not decided: a plain literal is a view, an interpolated one a String."""
    if is_strlit(t): return STRING_VIEW
    if t == INTERP: return STRING
    return t


def concrete_parts(t: Type) -> Type:
    """`concrete`, and inside a tuple or a record literal's type too: `{ name: "x", n: 1 }`, whose type fixes a type
    parameter where nothing else does, is a `{ name: StringView, n: Int }`, as `"x"` alone is a `StringView` (6.6,
    6.10; D-2530) and `1` an `Int` (3.5, Appendix B; D-2570), inside an optional too (`present({ n: 1 })` fixes a
    `{ n: Int }?`; D-3052). fortis-types' `concrete_parts`."""
    if isinstance(t, OptionalT):
        return OptionalT(concrete_parts(t.inner))
    if isinstance(t, TupleT):
        return TupleT(tuple(concrete_parts(i) for i in t.items))
    if isinstance(t, RecordT):
        return RecordT(tuple((k, concrete_parts(v)) for k, v in t.fields))
    if isinstance(t, Refined) and t.kind == "exact" and not t.base.package and t.base.name in INT_TYPES:
        return t.base
    return concrete(t)


def int_parts(t: Type, mutable: bool = False) -> Type:
    """A tuple or record literal's type with each integer literal's exact type widened to its base, at any depth
    (`{ n: 1 }` is a `{ n: Int }`): the type of a binding the literal initialises with no annotation, whose parts'
    values are facts of the interval domain, as a binding's own integer value is (3.5, 6.3, Appendix B; D-2570). A
    `let mut` binding's type opens an optional too (`present(1)` is an `Int?` there), since the binding may hold
    another value later (D-3052); an immutable one keeps the value it holds. Text literals keep their literal type,
    which the context decides. fortis-types' `int_parts`."""
    if isinstance(t, OptionalT) and mutable:
        return OptionalT(int_parts(t.inner, mutable))
    if isinstance(t, TupleT):
        return TupleT(tuple(int_parts(i, mutable) for i in t.items))
    if isinstance(t, RecordT):
        return RecordT(tuple((k, int_parts(v, mutable)) for k, v in t.fields))
    if isinstance(t, Refined) and t.kind == "exact" and not t.base.package and t.base.name in INT_TYPES:
        return t.base
    return t


CLOSURE_WHY = "each lambda has its own closure type (8.4): this position already holds one lambda's closure, and a second, different lambda needs a `dynamic fn(...)` position"


def _closure_id(t: Type):
    """A non-dynamic lambda's identity, or None when this type is not one closure."""
    t = strip(t)
    if isinstance(t, FnT) and t.identity and not t.dynamic:
        return t.identity
    return None


def declared_vs_lambda(have: Type, want: Type) -> bool:
    """True when `want` is one lambda's closure and `have` is a declared function at that position (8.4).

    A lambda may still fill a declared `fn` (the other direction). Two lambdas stay with
    `closure_conflict`. Optional injection and a loan are the same position as their inner closure."""
    have, want = strip(have), strip(want)
    if isinstance(want, OptionalT):
        inner = have.inner if isinstance(have, OptionalT) else have
        return declared_vs_lambda(inner, want.inner)
    if isinstance(want, LoanT):
        inner = have.inner if isinstance(have, LoanT) else have
        return declared_vs_lambda(inner, want.inner)
    if _closure_id(want) and isinstance(have, FnT) and not have.dynamic and not have.identity:
        return True
    if isinstance(have, Named) and isinstance(want, Named) and have.name == want.name:
        return any(declared_vs_lambda(a, b) for a, b in zip(have.args, want.args))
    if isinstance(have, TupleT) and isinstance(want, TupleT):
        return any(declared_vs_lambda(a, b) for a, b in zip(have.items, want.items))
    if isinstance(have, RecordT) and isinstance(want, RecordT):
        wm = dict(want.fields)
        return any(k in wm and declared_vs_lambda(ft, wm[k]) for k, ft in have.fields)
    return False


def closure_conflict(have: Type, want: Type) -> bool:
    """True when both sides are one closure type and they are different lambdas (8.4).

    A declared function type has no identity, and `dynamic fn` is the boxed position that
    may hold any lambda of the signature, so neither is a conflict. An optional position
    conflicts when its inner closure does (present injection, 6.8), so the diagnostic is
    LANG-08-04 rather than a bare optional mismatch."""
    have, want = strip(have), strip(want)
    if isinstance(want, OptionalT):
        inner = have.inner if isinstance(have, OptionalT) else have
        return closure_conflict(inner, want.inner)
    hid, wid = _closure_id(have), _closure_id(want)
    if hid and wid and hid != wid:
        return True
    if isinstance(have, Named) and isinstance(want, Named) and have.name == want.name:
        return any(closure_conflict(a, b) for a, b in zip(have.args, want.args))
    if isinstance(have, TupleT) and isinstance(want, TupleT):
        return any(closure_conflict(a, b) for a, b in zip(have.items, want.items))
    if isinstance(have, RecordT) and isinstance(want, RecordT):
        wm = dict(want.fields)
        return any(k in wm and closure_conflict(ft, wm[k]) for k, ft in have.fields)
    return False


def boxes_callable(have: Type, want: Type) -> bool:
    """Whether this value conversion creates any dynamic callable box (8.4, X-761).

    Function parameter and result types describe later calls, not values boxed here.
    """
    h, w = strip(have), strip(want)
    if isinstance(w, OptionalT):
        return boxes_callable(h.inner if isinstance(h, OptionalT) else h, w.inner)
    if isinstance(h, FnT) and isinstance(w, FnT):
        return w.dynamic and not h.dynamic
    if isinstance(h, TupleT) and isinstance(w, TupleT):
        return any(boxes_callable(a, b) for a, b in zip(h.items, w.items))
    if isinstance(h, RecordT) and isinstance(w, RecordT):
        wm = dict(w.fields)
        return any(k in wm and boxes_callable(t, wm[k]) for k, t in h.fields)
    if isinstance(h, Named) and isinstance(w, Named) and (h.name, h.package, h.origin) == (w.name, w.package, w.origin):
        return any(boxes_callable(a, b) for a, b in zip(h.args, w.args))
    return False


def callable_boxings(have: Type, want: Type) -> list:
    """The positions where a closure becomes a `dynamic fn` in this conversion, as (closure, `dynamic fn`) pairs: the
    positions `boxes_callable` charges (8.4, X-761), each judged by X-881."""
    h, w = strip(have), strip(want)
    if isinstance(w, OptionalT):
        return callable_boxings(h.inner if isinstance(h, OptionalT) else h, w.inner)
    if isinstance(h, FnT) and isinstance(w, FnT):
        return [(h, w)] if w.dynamic and not h.dynamic else []
    if isinstance(h, TupleT) and isinstance(w, TupleT):
        return [p for a, b in zip(h.items, w.items) for p in callable_boxings(a, b)]
    if isinstance(h, RecordT) and isinstance(w, RecordT):
        wm = dict(w.fields)
        return [p for k, t in h.fields if k in wm for p in callable_boxings(t, wm[k])]
    if isinstance(h, Named) and isinstance(w, Named) and (h.name, h.package, h.origin) == (w.name, w.package, w.origin):
        return [p for a, b in zip(h.args, w.args) for p in callable_boxings(a, b)]
    return []


def is_never(t: Type) -> bool:
    return isinstance(t, Named) and not t.package and t.name == "Never"


def dynamic_argument(have: Type, want: Type) -> bool:
    """A type argument that is a concrete type where a `dynamic I` is expected (`List[C]` against `List[dynamic I]`)."""
    h, w = strip(have), strip(want)
    return isinstance(w, DynamicT) and isinstance(h, (Named, Refined, TypeParam)) and not is_never(h)


def dynamic_positions(have: Type, want: Type, nested: bool = False) -> list:
    """Every position where this conversion makes a `dynamic I` value, as (value, `dynamic I`) pairs (9.5; D-970, X-880):
    the value itself, the inside of an optional it is injected into without `present`, a tuple element and a record
    field, at any depth. One rule judges each of them as it judges the value itself. A type argument is not such a
    position: `List[C]` is not `List[dynamic I]` (`assignable`), so a collection's elements become `dynamic` one at a
    time, where each is made. A loan makes no value, so only a loan of the whole value is judged, as before."""
    h, w = strip(have), strip(want)
    if nested and is_never(h):
        return []                       # `null`, or an expression that never yields a value, converts nothing
    if isinstance(w, DynamicT):
        return [(have, want)]
    if isinstance(want, LoanT) or isinstance(have, LoanT):
        return []
    if isinstance(w, OptionalT):
        return dynamic_positions(h.inner if isinstance(h, OptionalT) else h, w.inner, True)
    if isinstance(h, TupleT) and isinstance(w, TupleT) and len(h.items) == len(w.items):
        return [p for a, b in zip(h.items, w.items) for p in dynamic_positions(a, b, True)]
    if isinstance(h, RecordT) and isinstance(w, RecordT):
        wm = dict(w.fields)
        return [p for k, t in h.fields if k in wm for p in dynamic_positions(t, wm[k], True)]
    return []


def nested_in_aggregate(have: Type, want: Type) -> bool:
    """Are this conversion's `dynamic` positions inside the value (DQ5): elements of a tuple or record, or the inside of a
    value that is itself optional? A plain value injected into `dynamic I?` is converted as a whole."""
    h, w = strip(have), strip(want)
    if isinstance(h, OptionalT) and isinstance(w, OptionalT):
        return True
    while isinstance(w, OptionalT):
        w = strip(w.inner)
    return isinstance(w, (TupleT, RecordT))


def converted(have: Type, want: Type) -> Type:
    """`have` once each of its `dynamic_positions` has become the `dynamic` type `want` names there (9.5, X-880): the
    rest of the value is judged by `assignable` as written."""
    h, w = strip(have), strip(want)
    if is_never(h):
        return have
    if isinstance(w, DynamicT):
        return w                        # a `dynamic J` too: the upcast is a conversion, judged where it is made (9.5)
    if isinstance(w, OptionalT):
        if isinstance(h, OptionalT):
            return OptionalT(converted(h.inner, w.inner))
        return converted(h, w.inner)
    if isinstance(h, TupleT) and isinstance(w, TupleT) and len(h.items) == len(w.items):
        return TupleT(tuple(converted(a, b) for a, b in zip(h.items, w.items)))
    if isinstance(h, RecordT) and isinstance(w, RecordT):
        wm = dict(w.fields)
        return RecordT(tuple((k, converted(t, wm[k]) if k in wm else t) for k, t in h.fields))
    return have


def contains_dynamic_fn(t: Type) -> bool:
    t = strip(t)
    if isinstance(t, FnT):
        return t.dynamic or any(contains_dynamic_fn(p) for p in t.params) or contains_dynamic_fn(t.ret)
    if isinstance(t, Named):
        return any(contains_dynamic_fn(a) for a in t.args)
    if isinstance(t, (OptionalT, LoanT)):
        return contains_dynamic_fn(t.inner)
    if isinstance(t, TupleT):
        return any(contains_dynamic_fn(x) for x in t.items)
    if isinstance(t, RecordT):
        return any(contains_dynamic_fn(x) for _, x in t.fields)
    return False


def dynamic_covers(expected: Optional[Type], value: Type) -> bool:
    """True when every closure identity in `value` sits in a `dynamic fn` position of `expected`."""
    if expected is None:
        return False
    e, v = strip(expected), strip(value)
    # a present value covers an optional expected type by covering its inner (6.8)
    if isinstance(e, OptionalT) and not isinstance(v, OptionalT):
        return dynamic_covers(e.inner, v)
    if isinstance(v, FnT) and v.identity and not v.dynamic:
        return isinstance(e, FnT) and e.dynamic
    if isinstance(e, OptionalT) and isinstance(v, OptionalT):
        return dynamic_covers(e.inner, v.inner)
    if isinstance(e, Named) and isinstance(v, Named) and e.name == v.name and len(e.args) == len(v.args):
        return all(dynamic_covers(a, b) for a, b in zip(e.args, v.args))
    if isinstance(e, TupleT) and isinstance(v, TupleT) and len(e.items) == len(v.items):
        return all(dynamic_covers(a, b) for a, b in zip(e.items, v.items))
    if isinstance(e, RecordT) and isinstance(v, RecordT):
        em = dict(e.fields)
        return all(k in em and dynamic_covers(em[k], ft) for k, ft in v.fields)
    return _closure_id(v) is None and not _nested_identity(v)


def _nested_identity(t: Type) -> bool:
    t = strip(t)
    if isinstance(t, FnT):
        return bool(t.identity) or any(_nested_identity(p) for p in t.params) or _nested_identity(t.ret)
    if isinstance(t, Named):
        return any(_nested_identity(a) for a in t.args)
    if isinstance(t, (OptionalT, LoanT)):
        return _nested_identity(t.inner)
    if isinstance(t, TupleT):
        return any(_nested_identity(x) for x in t.items)
    if isinstance(t, RecordT):
        return any(_nested_identity(x) for _, x in t.fields)
    return False


def origin_clash(have: Type, want: Type) -> str:
    """Why these types name different declarations, or "" when every origin agrees.

    Equality ignores origin. Assignability asks this before it accepts on equality, so a type
    argument or a callback parameter cannot swap a user's class for the core type of the same name.
    A type parameter or an unknown type agrees: the caller treats that as unproved."""
    have, want = strip(have), strip(want)
    if isinstance(have, Refined):
        have = have.base
    if isinstance(want, Refined):
        want = want.base
    if not known(have) or not known(want):
        return ""
    if isinstance(have, Named) and isinstance(want, Named):
        if have.name == want.name and (have.package != want.package or have.origin != want.origin):
            from checker.types import diagnostic_types
            actual, expected = diagnostic_types(have, want)
            return f"{actual} is not {expected}"
        if have.name == want.name:
            for a, b in zip(have.args, want.args):
                found = origin_clash(a, b)
                if found:
                    return found
        return ""
    if isinstance(have, FnT) and isinstance(want, FnT):
        for a, b in zip(have.params, want.params):
            found = origin_clash(a, b)
            if found:
                return found
        return origin_clash(have.ret, want.ret)
    if isinstance(have, OptionalT) and isinstance(want, OptionalT):
        return origin_clash(have.inner, want.inner)
    if isinstance(have, TupleT) and isinstance(want, TupleT):
        for a, b in zip(have.items, want.items):
            found = origin_clash(a, b)
            if found:
                return found
        return ""
    if isinstance(have, RecordT) and isinstance(want, RecordT):
        for (hk, ht), (wk, wt) in zip(have.fields, want.fields):
            if hk != wk:
                continue
            found = origin_clash(ht, wt)
            if found:
                return found
        return ""
    if isinstance(have, LoanT) and isinstance(want, LoanT):
        return origin_clash(have.inner, want.inner)
    if isinstance(have, DynamicT) and isinstance(want, DynamicT):
        return origin_clash(have.iface, want.iface)
    return ""


def unrefined_full(t: Type) -> Type:
    """An integer refinement spanning its base's whole range is the base itself: `Int<min..max>` is `Int` (6.3)."""
    if isinstance(t, Refined) and t.kind == "range" and t.base.name in INT_TYPES and int_bounds(t) == INT_TYPES[t.base.name]:
        return t.base
    return t


def refinement_differs(a: Type, b: Type) -> bool:
    """Two type arguments that are assignable one way but differ in a refinement (6.3, X-514): `Int<0..3>` against
    `Int<0..5>` or `Int`. A literal's exact type and a string literal are not refinements a value carries."""
    a, b = unrefined_full(strip(a)), unrefined_full(strip(b))
    if a == b or is_strlit(a) or is_strlit(b):
        return False
    ra = isinstance(a, Refined) and a.kind != "exact"
    rb = isinstance(b, Refined) and b.kind != "exact"
    if ra or rb:
        return True
    if isinstance(a, OptionalT) and isinstance(b, OptionalT):
        return refinement_differs(a.inner, b.inner)
    if isinstance(a, TupleT) and isinstance(b, TupleT):
        return any(refinement_differs(x, y) for x, y in zip(a.items, b.items))
    if isinstance(a, RecordT) and isinstance(b, RecordT):
        bm = dict(b.fields)
        return any(k in bm and refinement_differs(t, bm[k]) for k, t in a.fields)
    if isinstance(a, Named) and isinstance(b, Named):
        return any(refinement_differs(x, y) for x, y in zip(a.args, b.args))
    return False


def declared_outside(have: Type, want: Type) -> Optional[str]:
    """Where a written type's refinement is not within another written type's, position by position: an integer's
    interval and a text's, bytes' or collection's count, through optionals, tuples, records and the type arguments of
    one generic type (`Box[Int<0..10>]` against `Box[Int<0..5>]`; D-2081, X-1320). A function type's result is a
    written type, not a value the interval domain can prove later: a call through a function value has the interval of
    its type's result (6.3), so a callable whose result is wider is not that type (8.4; D-1870, X-1273), at any depth.
    The reason, or None when every position is within or undecided. fortis-types' `declared_outside`."""
    have, want = strip(have), strip(want)
    if isinstance(want, OptionalT):
        return declared_outside(have.inner if isinstance(have, OptionalT) else have, want.inner)
    hb, wb = int_bounds(have), int_bounds(want)
    if hb is not None and wb is not None:
        if isinstance(want, Refined) and want.kind not in ("range", "exact"):
            return None
        return None if wb[0] <= hb[0] and hb[1] <= wb[1] else f"{have.show()} is not within {want.show()}"
    if isinstance(want, Refined) and want.kind in ("scalars", "length"):
        # the count is one position and the base's type arguments are others: a count within never hides an element
        # outside (`fn() List[Int<0..10>]` is not a `fn() List[Int<0..5>]<length: 0..10>`; X-1335)
        hbase = strip(have.base) if isinstance(have, Refined) and have.kind == want.kind else have
        wbase = strip(want.base)
        if not (isinstance(hbase, Named) and isinstance(wbase, Named) and (hbase.name, hbase.package, hbase.origin) == (wbase.name, wbase.package, wbase.origin)):
            return None
        if hbase is have:
            return f"{have.show()} is not within {want.show()}"
        within = (want.lo is None or (have.lo is not None and have.lo >= want.lo)) and (want.hi is None or (have.hi is not None and have.hi <= want.hi))
        return declared_outside(hbase, wbase) if within else f"{have.show()} is not within {want.show()}"
    if isinstance(have, Refined) and have.kind in ("scalars", "length") and isinstance(want, Named):
        return declared_outside(have.base, want)                   # a count the wanted type does not ask for (X-1335)
    if isinstance(have, TupleT) and isinstance(want, TupleT) and len(have.items) == len(want.items):
        return next((w for w in (declared_outside(a, b) for a, b in zip(have.items, want.items)) if w), None)
    if isinstance(have, RecordT) and isinstance(want, RecordT):
        wm = dict(want.fields)
        return next((w for w in (declared_outside(t, wm[k]) for k, t in have.fields if k in wm) if w), None)
    if isinstance(have, Named) and isinstance(want, Named) and (have.name, have.package, have.origin) == (want.name, want.package, want.origin) \
            and len(have.args) == len(want.args):
        return next((w for w in (declared_outside(a, b) for a, b in zip(have.args, want.args)) if w), None)
    return None


def invariant_assignable(dc, have: Type, want: Type) -> Tuple[Optional[bool], str]:
    """A writable place has the same type in both directions (6.3, 6.9; D-707)."""
    have, want = strip(have), strip(want)
    forward = assignable(dc, have, want)
    if forward[0] is False:
        return forward
    backward = assignable(dc, want, have)
    if backward[0] is False:
        return False, f"writable types are invariant: {have.show()} is not {want.show()} (6.9)"
    pairs = None
    if isinstance(have, TupleT) and isinstance(want, TupleT):
        pairs = zip(have.items, want.items)
    elif isinstance(have, RecordT) and isinstance(want, RecordT):
        wm = dict(want.fields)
        pairs = ((t, wm[k]) for k, t in have.fields)
    elif isinstance(have, OptionalT) and isinstance(want, OptionalT):
        pairs = [(have.inner, want.inner)]
    elif isinstance(have, Named) and isinstance(want, Named) and have.name == want.name and len(have.args) == len(want.args):
        pairs = zip(have.args, want.args)
    elif isinstance(have, FnT) and isinstance(want, FnT):
        pairs = list(zip(have.params, want.params)) + [(have.ret, want.ret)]
    if pairs is not None:
        unknown = False
        for a, b in pairs:
            verdict, why = invariant_assignable(dc, a, b)
            if verdict is False:
                return False, why
            unknown |= verdict is None
        return (None, "") if unknown else (True, "")
    if isinstance(have, DynamicT) or isinstance(want, DynamicT):
        if have == want:
            return True, ""
        if not isinstance(have, (Unknown, TypeParam)) and not isinstance(want, (Unknown, TypeParam)):
            return False, f"writable types are invariant: {have.show()} is not {want.show()} (6.9)"
    if refinement_differs(have, want):
        return False, f"writable types are invariant: {have.show()} is not {want.show()} (6.9)"
    return (None, "") if forward[0] is None or backward[0] is None else (True, "")


def contains_structural(t: Type) -> bool:
    """Whether an editable loan exposes a record or tuple, including inside a container."""
    t = strip(t)
    if isinstance(t, (RecordT, TupleT)):
        return True
    if isinstance(t, Refined):
        return contains_structural(t.base)
    if isinstance(t, OptionalT):
        return contains_structural(t.inner)
    return isinstance(t, Named) and any(contains_structural(a) for a in t.args)


def dynamic_assignable(have: Type, want: Type) -> Optional[Tuple[Optional[bool], str]]:
    """The one rule for `dynamic I` outside a conversion (9.5; D-1004, D-1005, X-894): a `dynamic I` is assignable only to
    the same `dynamic I`. A value becomes `dynamic` only where `expect_type` converts it, with every check, and leaves it
    only through a checked `is Class` pattern (9.8, DQ1), so a `dynamic` value is never a class, refined, type-parameter,
    tuple, record or function value, a tuple, record, function or optional value is never `dynamic`, and a `dynamic J`
    is not a `dynamic I` inside a type argument or a callable's result. None when neither side is `dynamic`."""
    hd, wd = isinstance(have, DynamicT), isinstance(want, DynamicT)
    if not (hd or wd):
        return None
    if hd and wd:
        if have.iface == want.iface:
            return True, ""
        return False, (f"{have.show()} is not {want.show()}: an interface value becomes another interface's only where it is "
                       f"converted, never inside a type argument or a callable's result (9.5)")
    if hd:
        if isinstance(want, Named) and not want.package and want.name == "Self":
            return None, ""
        return False, f"{have.show()} is not {want.show()}: a `dynamic` value leaves `dynamic` only through a checked `is Class` pattern (9.5, 9.8)"
    if isinstance(have, OptionalT):
        return False, f"{have.show()} is optional; {want.show()} is not (6.8)"
    if isinstance(have, (Named, Refined, TypeParam)):
        # never "unknown" (9.5; D-970, X-882): a value becomes `dynamic` only where `expect_type` converts it, with
        # every check, so a class value paired with a `dynamic I` anywhere else (inside a type argument or a
        # callable's result, at any depth) is a mismatch
        return False, f"{have.show()} is not {want.show()}: a value becomes `dynamic` only where it is made, never inside a type argument or a callable's result (9.5)"
    return False, f"{have.show()} is not {want.show()}: a tuple, record or function value never becomes `dynamic` (9.5)"


def assignable(dc, have: Type, want: Type) -> Tuple[Optional[bool], str]:
    """(True, "") when have is assignable to want; (False, why) when not; (None, "") when unknown."""
    if (isinstance(have, LoanT) and have.mode == "editable") or (isinstance(want, LoanT) and want.mode == "editable"):
        # A length-refined collection is never editable: its existing E-REF-003 is decisive.
        # Avoid a second type-mismatch record for the same forbidden loan.
        core = strip(have)
        if (contains_structural(have) or contains_structural(want)) and not (isinstance(core, Refined) and core.kind == "length"):
            return invariant_assignable(dc, core, strip(want))
    have, want = strip(have), strip(want)
    if isinstance(have, Unknown) or isinstance(want, Unknown):
        return None, ""
    if found := origin_clash(have, want):
        return False, found
    if closure_conflict(have, want):
        return False, CLOSURE_WHY
    if isinstance(want, OptionalT):
        if isinstance(have, OptionalT):
            return assignable(dc, have.inner, want.inner)
        if isinstance(have, Named) and not have.package and have.name == "Never":      # null
            return True, ""
        return assignable(dc, have, want.inner)
    if isinstance(have, Named) and not have.package and have.name == "Never":
        return True, ""
    if isinstance(have, TypeParam) or isinstance(want, TypeParam):
        # Body parameters are rigid. Call inference substitutes its parameters before this judgement (X-750).
        return (True, "") if have == want else (False, f"{have.show()} is not {want.show()} (rigid type parameter, 6.10)")
    dyn = dynamic_assignable(have, want)
    if dyn is not None:
        return dyn
    if is_strlit(have):
        if isinstance(want, Refined) and want.kind == "scalars" and want.base in (STRING, STRING_VIEW) and isinstance(have, Refined):
            lo, hi = want.lo if want.lo is not None else 0, want.hi if want.hi is not None else have.hi
            return (True, "") if lo <= have.lo <= hi else (False, f"the literal has {have.lo} scalars, outside {want.show()}")
        if want in (STRING_VIEW, STRING): return True, ""
        if isinstance(want, Refined) and want.base in (STRING_VIEW, STRING): return None, ""
        return False, f"a string literal is a StringView (or a String where one is expected), not {want.show()}"
    if have == INTERP:
        return assignable(dc, STRING, want)
    hb, wb = int_bounds(have), int_bounds(want)
    if hb is not None and wb is not None:
        if isinstance(want, Refined) and want.kind != "range":
            return None, ""
        ok = wb[0] <= hb[0] and hb[1] <= wb[1]
        if ok:
            return True, ""
        if isinstance(have, Refined) and have.kind == "exact":
            return False, f"interval [{hb[0]}, {hb[1]}] is outside [{wb[0]}, {wb[1]}]"
        if isinstance(have, Named) and isinstance(want, Named):
            return False, f"{have.show()} is not {want.show()} (distinct integer types)"
        if isinstance(have, Refined) and isinstance(want, Named) and have.base != want:
            # a refined value of another integer type whose interval the range does not contain converts only by `as`
            # (6.13; D-2960), wherever it stands: an optional's value, a tuple's element, a field (the reviews of 10
            # December). A place's interval is its facts' already (`fact_type`)
            return False, f"its interval [{hb[0]}, {hb[1]}] is not within the range of {want.show()}, so the conversion is fallible (6.13): convert it with `as {want.show()}`"
        return None, ""                 # a place's interval is a fact of the interval domain (DEL-13)
    if hb is not None or wb is not None:
        if isinstance(have, Refined) and isinstance(want, Refined) and have.kind == want.kind and have.base == want.base:
            return None, ""     # scalars/length refinements: DEL-13
        if isinstance(have, Refined) and have.base == want: return True, ""
        if isinstance(have, Named) and isinstance(want, Refined) and have == want.base: return None, ""   # unproved: DEL-13
        return False, f"{have.show()} is not {want.show()}"
    if isinstance(have, Refined) and isinstance(want, Refined):
        if have.base == want.base and have.kind == want.kind and have.kind in ("scalars", "length"):
            if (want.lo is None or (have.lo is not None and have.lo >= want.lo)) and (want.hi is None or (have.hi is not None and have.hi <= want.hi)):
                return True, ""
        return None, ""
    if isinstance(have, Refined): return assignable(dc, have.base, want)
    if isinstance(want, Refined): return None, ""
    if isinstance(have, Named) and isinstance(want, Named):
        if have.name == want.name == "Html" and not have.package and not want.package and have.origin == want.origin == "fortis.web.ssr" and len(have.args) == len(want.args) == 1:
            a, b = have.args[0], want.args[0]
            if isinstance(a, Named) and isinstance(b, Named) and not a.package and not b.package and a.origin == b.origin == "fortis.web.ssr" and (a.name, b.name) in {("Phrasing", "Flow"), ("Phrasing", "Body"), ("Flow", "Body")}:
                return True, ""
        if have.name == want.name and (have.package != want.package or have.origin != want.origin):
            return False, origin_clash(have, want)
        if have == want:
            # Equality ignores origins nested in the arguments. Reject before accepting.
            found = origin_clash(have, want)
            if found:
                return False, found
            return True, ""
        if not have.package and have.name == "Never": return True, ""
        if not have.package and not want.package and (have.name, want.name) in VIEW_OF and (not have.args or not want.args or have.args[0] == want.args[0]):
            if have.args and want.args:          # an owned value where its view is expected (6.6, 7.4); the element still has an origin
                found = origin_clash(have.args[0], want.args[0])
                if found:
                    return False, found
            return True, ""
        if have.name == want.name and have.origin == want.origin and have.package == want.package:
            # arguments are invariant in the proved direction: one false argument makes the whole type false,
            # so `List[Bool]` is not `List[Int]` even when another argument is still a type parameter (6.1, 6.7).
            # Unknown stays unknown only while an argument itself is incomplete or a refinement is unproved.
            if len(have.args) != len(want.args):
                # A constructor's result names the class (`Hold`) while the signature names `Hold[Tree]`,
                # and those argument counts were never proved apart. Same-arity arguments are folded below,
                # so `List[Bool]` is still not `List[Int]`.
                return None, ""
            unknown = False
            for a, b in zip(have.args, want.args):
                found = origin_clash(a, b)
                if found:
                    return False, found
                if dynamic_argument(a, b):
                    # a type argument is not a conversion position (9.5; D-970, X-880): a collection's elements become
                    # `dynamic` one at a time, where each is made, so every one is judged by the one conversion rule
                    return False, f"type arguments are invariant: {strip(a).show()} is not {strip(b).show()}; a value becomes `dynamic` where it is made, so make the elements `dynamic` as they are added (6.1, 9.5)"
                verdict, why = assignable(dc, a, b)
                if verdict is False:
                    return False, why
                if verdict is True and refinement_differs(a, b):
                    # a type argument is invariant in its refinement (6.3, X-514; D-465): through an alias with the wider
                    # element type a value the narrower one excludes could be stored
                    return False, f"type arguments are invariant in their refinement: {a.show()} is not {b.show()} (6.3)"
                if verdict is None:
                    unknown = True
            if unknown:
                return None, ""
            return True, ""
        if have.name == want.name: return False, f"{have.name} of {have.package or 'this package'} is not {want.name} of {want.package or 'this package'}"
        if want.name == "Self" or have.name == "Self": return None, ""
        return False, f"{have.show()} is not {want.show()}"
    if isinstance(have, (TupleT, RecordT)) and type(have) is type(want):
        if isinstance(have, TupleT):
            if len(have.items) != len(want.items):
                return False, "tuple element count differs"
            pairs = zip(have.items, want.items)
        else:
            hm, wm = dict(have.fields), dict(want.fields)
            if hm.keys() != wm.keys():
                return False, "record field names differ"
            pairs = ((hm[k], wm[k]) for k in hm)
        unknown = False
        for a, b in pairs:
            verdict, why = assignable(dc, a, b)
            if verdict is False:
                return False, why
            unknown |= verdict is None
        return (None, "") if unknown else (True, "")
    if isinstance(have, FnT) and isinstance(want, FnT):
        order = {"fn": 0, "fn mut": 1, "fn once": 2}
        if order[have.kind] > order[want.kind]:
            return False, f"a `{have.kind}` closure cannot be used as `{want.kind}` (8.4)"
        if len(have.params) != len(want.params):
            return False, "parameter count differs"
        for i, (hp, wp) in enumerate(zip(have.params, want.params)):
            if have.mode(i) != want.mode(i):
                return False, f"parameter {i + 1} mode {have.mode(i) or 'read'} differs from {want.mode(i) or 'read'} (8.4)"
            if known(hp) and known(wp) and strip(hp) != strip(wp):
                return False, f"parameter {hp.show()} differs from {wp.show()}"
            if known(hp) and known(wp):
                found = origin_clash(hp, wp)     # equality ignores an origin nested in the parameter
                if found:
                    return False, f"parameter {found}"
        hm, wm = set(have.modifiers), set(want.modifiers)
        if "async" in wm and "async" not in hm:
            return False, "the position requires an async callable: declare the function `async`, or wrap the call in an async lambda (8.4, 12.3)"
        for claim in ("pure", "noalloc"):
            if claim in wm and claim not in hm:
                return False, f"the position requires `{claim}`"
        for weak in ("try", "async", "recovers"):
            if weak in hm and weak not in wm:
                return False, f"the closure is `{weak}` but the position is not"
        if not failure_set(have).subset(failure_set(want)):
            return False, "callable failures exceed the written bound (8.4)"
        if dynamic_argument(have.ret, want.ret):
            # a callable's result is not a conversion position either (9.5; D-970, X-880): the callee made a concrete
            # value, which nothing boxes on the way out
            return False, f"result {strip(have.ret).show()} is not {strip(want.ret).show()}: a callable's result does not become `dynamic`; return the `dynamic` type from the callable itself (9.5)"
        r = assignable(dc, have.ret, want.ret)
        if r[0] is None:
            # the result's refinement is the callable's written promise, which every call through the type trusts (6.3):
            # a wider one is not the type, wherever the value flows (8.4; D-1870, X-1273)
            outside = declared_outside(have.ret, want.ret)
            if outside:
                return False, f"result {outside}: a function type's result refinement is part of the type (8.4)"
        return r if r[0] is not False else (False, "result " + r[1])
    if isinstance(have, OptionalT) and not isinstance(want, OptionalT):
        return False, f"{have.show()} is optional; {want.show()} is not (6.8)"
    if type(have) is not type(want):
        if isinstance(want, DynamicT) and isinstance(have, (Named, Refined, TypeParam)):
            # never "unknown" (9.5; D-970, X-882): a value becomes `dynamic` only where `expect_type` converts it, with
            # every check, so a class value paired with a `dynamic I` anywhere else (inside a type argument or a
            # callable's result, at any depth) is a mismatch
            return False, f"{have.show()} is not {want.show()}: a value becomes `dynamic` only where it is made, never inside a type argument or a callable's result (9.5)"
        if isinstance(want, DynamicT) or isinstance(have, DynamicT): return None, ""
        # two known types of different kinds (`Light` against `fn`, `fn` against `Never?`) are not the same type (6.1)
        return False, f"{have.show()} is not {want.show()}"
    return None, ""
