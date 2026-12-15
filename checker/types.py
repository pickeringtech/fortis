"""Type representations and the subtyping relation (Language Reference 6.1–6.3, 6.8, 6.9, 6.11)."""
from __future__ import annotations

from dataclasses import dataclass, field, replace
from typing import Dict, List, Optional, Tuple

INT_TYPES = {"Int": (-(2 ** 63), 2 ** 63 - 1), "Int64": (-(2 ** 63), 2 ** 63 - 1), "Int32": (-(2 ** 31), 2 ** 31 - 1),
             "Int16": (-(2 ** 15), 2 ** 15 - 1), "Int8": (-128, 127), "UInt": (0, 2 ** 64 - 1), "UInt64": (0, 2 ** 64 - 1),
             "UInt32": (0, 2 ** 32 - 1), "UInt16": (0, 65535), "UInt8": (0, 255), "Byte": (0, 255)}
# The integer types that declare the checked, wrapping and saturating families, whose operators a checked region makes
# the checked operation (6.4; X-345, X-1377). `Byte`, which names `UInt8` (6.2), declares none (X-1377, for review).
FAMILY_TYPES = ("Int", "Int8", "Int16", "Int32", "Int64", "UInt8", "UInt16", "UInt32", "UInt64", "UInt")
FLOAT_TYPES = {"Float", "Float32"}
TRIVIAL_BUILTINS = {"Void", "Never", "Bool", "Float32", "Float", "Decimal", "Byte", "Duration", "Instant", "Timestamp", "Scalar", "Ordering"} | set(INT_TYPES)
COPYABLE_HEAP = {"String", "Bytes", "BigInt"}
COPYABLE_CONTAINERS = {"List", "Array", "Map", "OrderedMap", "Set", "FixedList", "FixedMap"}
# The library's single-owner handles: each holds a resource outside the program that its end releases (a file it closes,
# a task set it joins, a server or a test issuer it stops), so a copy's end would release what the original still uses,
# and none is copyable whatever its signature declares (6.11; D-2984, D-3078, D-3113). Every other library handle is
# shared, and a copy is another owner of the same value on every backend: `Client` and `Mailer` (their settings; the
# connection pool and the transport are the runtime's), `Outbox`, `Issuer` and `OpenIdProvider` (reference-counted
# registries), `Tls` (one immutable server context), `Path`, `Secret` and `Html` (values); native code has `Clone` for
# each. `Authenticator` is not copyable by its own fields (a closure). One table for both copyability judgements, kept
# with fortis-types' types.rs `SINGLE_OWNER_HANDLES`; a program's own class of the same name is judged as itself.
SINGLE_OWNER_HANDLES = {("fortis.host", "File"), ("fortis.prelude", "Scope"), ("fortis.runtime", "RunningServer"),
                        ("fortis.security.testing", "TestIssuer")}
NOT_COPYABLE = {"Shared", "Weak", "Mutex", "MutexGuard", "AtomicInt", "AtomicBool", "Future", "Task", "Outcome", "Failure", "Must", "StringView", "BytesView", "ListView"}
LINEAR_BUILTINS = {"Outcome", "Failure", "Future", "Task", "Must"}
# A generic class, enum or newtype is copyable or shareable at its type arguments (6.11, 12.7; X-1381, D-2556). The two
# answers the owner may still change, each kept here and in fortis-types' types.rs:
# Q2.1: a type that reaches the same instantiation again through its own fields (`enum Tree { Leaf, Node(left: Tree,
# right: Tree) }`) is not copyable, as v1.0 judged it; True would judge it co-inductively.
SELF_HOLDING_COPYABLE = False
# Q2.2: `Shareable` is judged at the type arguments too; False keeps generic types unshareable, a declaration's own
# parameter in a field never shareable, which still closes D-2556's capture.
SHAREABLE_AT_ARGUMENTS = True
# The deepest chain of instantiations a judgement follows (6.10's instantiation budget, X-134): a type that holds
# itself at an ever larger argument (`Chain[T]` holding `Chain[List[T]]`) is not copyable or shareable.
INSTANTIATION_BUDGET = 32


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


def type_size(t: Type) -> int:
    """How many types a type is built of (`Int` 1, `List[Int]` 2, `Chain[Int?]` 3): an instantiation that holds a
    larger argument is larger, through an optional and a refinement too. fortis-types' `type_size`; the drop analyses and the interface proof both count with it (D-3051)."""
    if isinstance(t, LoanT):
        t = t.inner
    if isinstance(t, OptionalT):
        return 1 + type_size(t.inner)
    if isinstance(t, Refined):
        return 1 + type_size(t.base)
    if isinstance(t, Named):
        return 1 + sum(type_size(a) for a in t.args)
    if isinstance(t, TupleT):
        return 1 + sum(type_size(i) for i in t.items)
    if isinstance(t, RecordT):
        return 1 + sum(type_size(v) for _, v in t.fields)
    if isinstance(t, FnT):
        return 1 + sum(type_size(x) for x in (*t.params, t.ret))
    return 1


def past_budget(s: "Named", path) -> bool:
    """Whether a walk of a type's parts at its type arguments, following one path, has met INSTANTIATION_BUDGET smaller
    instantiations of `s`'s declaration on the way to it: a type that holds itself at an ever larger argument
    (`Chain[T]` holding `Chain[List[T]]`, `Chain[T?]` or `Chain[List[T]<length: 0..10>]`) meets them, and a written
    type never does, however deep it nests, since each instantiation inside it is smaller than the one that holds it
    (6.10, X-134; D-2562, D-3051). `path` holds the types the walk has entered (other entries are ignored). The one
    guard every such walk takes, the drop analyses' and the declaration walks' alike (D-3110). fortis-types'
    `past_budget`."""
    same = [x for x in path if isinstance(x, Named) and x.name == s.name and x.package == s.package]
    if len(same) < INSTANTIATION_BUDGET:
        return False                # sizes are compared only on a path that long
    size = type_size(s)
    return sum(1 for x in same if type_size(x) < size) >= INSTANTIATION_BUDGET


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
