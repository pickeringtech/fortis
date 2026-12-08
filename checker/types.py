"""Type representations and the subtyping relation (Language Reference 6.1–6.3, 6.8, 6.9, 6.11)."""
from __future__ import annotations

from dataclasses import dataclass, field, replace
from typing import Dict, List, Optional, Tuple

INT_TYPES = {"Int": (-(2 ** 63), 2 ** 63 - 1), "Int64": (-(2 ** 63), 2 ** 63 - 1), "Int32": (-(2 ** 31), 2 ** 31 - 1),
             "Int16": (-(2 ** 15), 2 ** 15 - 1), "Int8": (-128, 127), "UInt": (0, 2 ** 64 - 1), "UInt64": (0, 2 ** 64 - 1),
             "UInt32": (0, 2 ** 32 - 1), "UInt16": (0, 65535), "UInt8": (0, 255), "Byte": (0, 255)}
FLOAT_TYPES = {"Float", "Float32"}
TRIVIAL_BUILTINS = {"Void", "Never", "Bool", "Float32", "Float", "Decimal", "Byte", "Duration", "Instant", "Timestamp", "Scalar", "Ordering"} | set(INT_TYPES)
COPYABLE_HEAP = {"String", "Bytes", "BigInt"}
COPYABLE_CONTAINERS = {"List", "Array", "Map", "OrderedMap", "Set", "FixedList", "FixedMap"}
NOT_COPYABLE = {"Shared", "Weak", "Mutex", "MutexGuard", "AtomicInt", "AtomicBool", "Future", "Task", "Outcome", "Failure", "Must", "StringView", "BytesView", "ListView"}
LINEAR_BUILTINS = {"Outcome", "Failure", "Future", "Task", "Must"}


@dataclass(frozen=True)
class FailureSet:
    """Escaping error identities; open means further identities are possible (X-805)."""
    identities: frozenset[str] = frozenset()
    open: bool = False

    def join(self, other):
        return FailureSet(self.identities | other.identities, self.open or other.open)

    def subset(self, bound):
        return bound.open or not self.open and self.identities <= bound.identities

    def show(self):
        return "{" + ", ".join(sorted(self.identities) + (["..."] if self.open else [])) + "}"


OPEN_FAILURES = FailureSet(open=True)


class Type:
    def __repr__(self): return self.show()
    def show(self) -> str: raise NotImplementedError


@dataclass(frozen=True)
class Named(Type):
    name: str
    args: Tuple[Type, ...] = ()
    package: str = ""          # nominal identity includes the declaring package@version (LANG-04-04)
    # Declaring module of a core type whose package identity is empty (`fortis.host`). Empty for prelude
    # types and for names not yet resolved. Not part of equality: identity stays `package` (LANG-04-04).
    origin: str = field(default="", compare=False, hash=False)
    failures: Optional[FailureSet] = field(default=None, compare=False, hash=False)

    deferred: object = field(default=None, compare=False, hash=False, repr=False)  # carried future facts, not nominal identity

    def interface_key(self):
        """A bound names its declaring module, even when the spelling shadows the prelude."""
        return self.name + ("@" + self.package if self.package else "")

    def show(self):
        a = f"[{', '.join(x.show() for x in self.args)}]" if self.args else ""
        return self.name + a


@dataclass(frozen=True)
class Refined(Type):
    base: Named
    lo: Optional[int]
    hi: Optional[int]
    kind: str = "range"        # range | scalars | length

    def show(self):
        lo = "" if self.lo is None else str(self.lo)
        hi = "" if self.hi is None else str(self.hi)
        prefix = "" if self.kind == "range" else f"{self.kind}: "
        return f"{self.base.show()}<{prefix}{lo}..{hi}>"


@dataclass(frozen=True)
class OptionalT(Type):
    inner: Type
    def show(self): return self.inner.show() + "?"


@dataclass(frozen=True)
class TupleT(Type):
    items: Tuple[Type, ...]
    def show(self): return "(" + ", ".join(t.show() for t in self.items) + ")"


@dataclass(frozen=True)
class RecordT(Type):
    fields: Tuple[Tuple[str, Type], ...]
    def show(self): return "{ " + ", ".join(f"{k}: {t.show()}" for k, t in self.fields) + " }"


@dataclass(frozen=True)
class FnT(Type):
    params: Tuple[Type, ...]
    ret: Type
    kind: str = "fn"           # fn | fn mut | fn once
    modifiers: Tuple[str, ...] = ()
    origin: str = ""           # the region of a loan-holding closure in an owning position (8.3): `fn(...) T from p`
    dynamic: bool = False      # declared `dynamic fn`: a boxed closure, the one heterogeneous position (8.4)
    identity: str = ""         # the lambda literal this closure type is, empty for a declared function type
    modes: Tuple[str, ...] = ()  # empty entries mean read; preserved through callable inference (8.4)
    capture_origins: Tuple[Tuple[str, str], ...] = ()  # value provenance, separate from the declared from region
    failures: Optional[FailureSet] = None
    deferred: object = field(default=None, compare=False, hash=False, repr=False)  # owned environment destruction, separate from invocation
    def mode(self, i): return self.modes[i] if i < len(self.modes) else ""
    def show(self):
        m = " ".join(self.modifiers) + " " if self.modifiers else ""
        k = self.kind if self.kind == "fn" else self.kind
        d = "dynamic " if self.dynamic else ""
        return f"{d}{m}{k}({', '.join((self.mode(i) + ' ' if self.mode(i) else '') + p.show() for i, p in enumerate(self.params))}) {self.ret.show()}" + (f" from {self.origin}" if self.origin else "") + (" fails " + ", ".join(sorted(self.failures.identities)) if self.failures is not None and self.failures.identities and not self.failures.open else "")


@dataclass(frozen=True)
class LoanT(Type):
    inner: Type
    mode: str                  # alias | editable
    origin: str
    def show(self): return f"{self.mode} {self.inner.show()} from {self.origin}"


@dataclass(frozen=True)
class DynamicT(Type):
    iface: Named
    def show(self): return f"dynamic {self.iface.show()}"


@dataclass(frozen=True)
class TypeParam(Type):
    name: str
    def show(self): return self.name


@dataclass(frozen=True)
class Unknown(Type):
    """A type the checker cannot see (a kit signature fixture or an unimplemented construct); it
    unifies with anything and is reported as `unknown` (PROG-DIA-02), never as a proved violation."""
    why: str = ""
    def show(self): return "<unknown>"


VOID = Named("Void"); NEVER = Named("Never"); BOOL = Named("Bool"); INT = Named("Int"); STRING = Named("String")
STRING_VIEW = Named("StringView"); FLOAT = Named("Float"); DECIMAL = Named("Decimal"); DURATION = Named("Duration")
NULL_T = OptionalT(NEVER)


def base_name(t: Type) -> Optional[str]:
    if isinstance(t, Named): return t.name
    if isinstance(t, Refined): return t.base.name
    return None


# The largest capacity `N` a fixed-size type takes (LR 6.2: `Array[T, N]`, `FixedList[T, N]`, `FixedMap[K, V, N]`;
# X-1183, D-1662): every backend holds it as an inline count, and its storage is inline. fortis-types' literals.rs
# MAX_CAPACITY is the same number.
MAX_CAPACITY = 65535


def shown_capacities(text: str) -> str:
    """A record's text with each integer type argument shown as its integer (`FixedList[Int, #2]` reads
    `FixedList[Int, 2]`; D-1668): a `#` before a digit at the start, after `[`, `(`, `,` or a space. `show()` keeps the
    `#`, which the runtime's facts are keyed by. fortis-types' `shown_capacities`."""
    out, prev = [], ""
    for i, c in enumerate(text):
        if c == "#" and i + 1 < len(text) and text[i + 1].isdigit() and (i == 0 or prev in "[(, "):
            prev = c
            continue
        out.append(c)
        prev = c
    return "".join(out)


def capacity_value(t: Type) -> Optional[int]:
    """The capacity an integer type argument (`Named("#…")`) spells in any of its forms (3.5: decimal, hexadecimal,
    binary, octal, underscored; X-731), or None for any other type argument. fortis-types' `capacity_value`."""
    if not (isinstance(t, Named) and t.name.startswith("#") and not t.args):
        return None
    text = t.name[1:].replace("_", "")
    try:
        return int(text, 0)
    except ValueError:
        try:
            return int(text)                    # a decimal literal written with leading zeros
        except ValueError:
            return None


def int_bounds(t: Type) -> Optional[Tuple[Optional[int], Optional[int]]]:
    """The declared interval of an integer type (None for non-integers)."""
    if isinstance(t, Refined) and t.kind in ("range", "exact") and not t.base.package and t.base.name in INT_TYPES:
        lo, hi = INT_TYPES[t.base.name]
        return (lo if t.lo is None else t.lo, hi if t.hi is None else t.hi)
    if isinstance(t, Named) and not t.package and t.name in INT_TYPES:
        return INT_TYPES[t.name]
    return None


def strip_loan(t: Type) -> Type:
    return t.inner if isinstance(t, LoanT) else t


def core_name(t: Type) -> Optional[str]:
    """The name of a built-in type, never a same-spelled program declaration (D-592)."""
    if isinstance(t, Refined):
        t = t.base
    return t.name if isinstance(t, Named) and not t.package else None


def diagnostic_types(*types: Type) -> Tuple[str, ...]:
    """Disambiguate nominal spellings within one diagnostic, leaving ordinary displays alone (D-665)."""
    from dataclasses import replace
    names = {}
    def map_type(t, named):
        if isinstance(t, Named):
            return named(replace(t, args=tuple(map_type(a, named) for a in t.args)))
        if isinstance(t, Refined): return replace(t, base=map_type(t.base, named))
        if isinstance(t, (OptionalT, LoanT)): return replace(t, inner=map_type(t.inner, named))
        if isinstance(t, TupleT): return replace(t, items=tuple(map_type(a, named) for a in t.items))
        if isinstance(t, RecordT): return replace(t, fields=tuple((k, map_type(a, named)) for k, a in t.fields))
        if isinstance(t, FnT): return replace(t, params=tuple(map_type(a, named) for a in t.params), ret=map_type(t.ret, named))
        if isinstance(t, DynamicT): return replace(t, iface=map_type(t.iface, named))
        return t
    def collect(n):
        identity = n.package or n.origin or 'fortis.prelude'
        names.setdefault(n.name, set()).add(identity)
        return n
    for t in types: map_type(t, collect)
    def module(identity): return identity.rsplit('/', 1)[-1].removeprefix('fortis.')
    def qualify(n):
        identities = names[n.name]
        if len(identities) < 2: return n
        identity = n.package or n.origin or 'fortis.prelude'
        label = module(identity)
        if sum(module(i) == label for i in identities) > 1: label = identity
        return replace(n, name=label + '.' + n.name)
    return tuple(map_type(t, qualify).show() for t in types)


def with_failures(t: Type, fs: FailureSet) -> Type:
    """`t` carrying the failure set `fs`, as fortisc's `with_failures` does: only a named type or a function type
    carries one, so a result left unknown (a call whose type arguments nothing fixed) stays unknown (D-2011)."""
    if isinstance(t, (Named, FnT)):
        return replace(t, failures=fs)
    return t


def failure_set(t: Type) -> FailureSet:
    t = strip_loan(t)
    if isinstance(t, (Named, FnT)) and t.failures is not None:
        return t.failures
    if isinstance(t, FnT) and "try" not in t.modifiers:
        return FailureSet()
    return OPEN_FAILURES


def carry_failures(want: Type, have: Type, *, join=False, erase=False, inferred=False) -> Type:
    """Keep value provenance through immutable storage, or join all alternatives.

    Mutable data erases provenance: an editable alias may replace a failure later.
    Callable bounds remain part of their checked type.
    """
    hs = strip_loan(have)
    if isinstance(want, LoanT):
        return replace(want, inner=carry_failures(want.inner, hs, join=join, erase=erase, inferred=inferred))
    if isinstance(want, Named) and isinstance(hs, Named) and want.name == hs.name and want.package == hs.package:
        fs = None if erase else (failure_set(want).join(failure_set(hs)) if join else hs.failures)
        return replace(want, failures=fs, args=tuple(carry_failures(a, b, join=join, erase=erase, inferred=inferred) for a, b in zip(want.args, hs.args)))
    if isinstance(want, OptionalT):
        return replace(want, inner=carry_failures(want.inner, hs.inner if isinstance(hs, OptionalT) else hs, join=join, erase=erase, inferred=inferred))
    if isinstance(want, TupleT) and isinstance(hs, TupleT):
        return replace(want, items=tuple(carry_failures(a, b, join=join, erase=erase, inferred=inferred) for a, b in zip(want.items, hs.items)))
    if isinstance(want, RecordT) and isinstance(hs, RecordT):
        hm = dict(hs.fields)
        return replace(want, fields=tuple((k, carry_failures(v, hm.get(k, v), join=join, erase=erase, inferred=inferred)) for k, v in want.fields))
    if isinstance(want, FnT) and erase and inferred:
        return replace(want, failures=None)
    if isinstance(want, FnT) and isinstance(hs, FnT) and join:
        return replace(want, failures=failure_set(want).join(failure_set(hs)))
    return want
