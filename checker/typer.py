"""Statement and expression typing over declaration tables (DEL-07 visibility, DEL-11 literals,
DEL-12 expressions, statements, patterns and function exits: Language Reference 4.4, 4.5, 5.1–5.6,
5.8, 6.8, 6.9, 9.2, 9.8, 10.4).

One walk per function body with an environment of bindings (type, mutability, kind). Every
expression form has its rule here; what the rule cannot decide (a generic result the arguments do
not fix, a kit type, a form a later layer owns) is `Unknown` and produces no record: the
checker never reports a proved violation it has not proved (PROG-DIA-02). Codes: E-NAM-004,
E-TYP-010/030/040/050/110/120/130, E-NAM-002, E-MAT-001/002, E-REF-001 (literals). Plug-in points
for later layers are marked `# plug-in:`."""
from __future__ import annotations

import dataclasses
import copy
import os
import re
from dataclasses import dataclass, replace
from typing import Dict, List, Optional, Sequence, Set, Tuple

import bindings
import lexer as lexer_mod
import tree as tree_mod
from lexer import Token, lex
from tree import ARITH_RULES, children, name, direct_tokens, find, find_all, lambda_body, pun_name, region_operators, tokens

from checker.decls import Decl, DeclChecker, DeclMap, Extension, Sig, extension_base, extension_same, extension_view_reach, library_decl, root_relative, standard
from reading import CAPABILITY_TYPES, LOG_LEVELS, call_name_token, config_load_site, log_call, outcome_lets, postfix_call_token
from checker import intervals as iv
from checker.intervals import Facts, below_key, shown_place
from checker.owners import Loan, Owners, overlaps, root_of
from checker import effects as fx
from checker.types import diagnostic_types
from checker import conversions as cv
from checker.effects import Summary
from checker import futures
from checker import pool_placement
from checker import known_keys
from checker import http as http_kit
from checker.futures import FutureAnalysis, Deferred
from checker.effect_worklist import Worklist
from checker.literals import CLOSURE_WHY, decimal_spelling, INTERP, STRLIT, VIEW_OF, snake_case, assignable, boxes_callable, callable_boxings, closure_conflict, concrete, concrete_parts, int_parts, contains_dynamic_fn, converted, dynamic_positions, nested_in_aggregate, declared_outside, declared_vs_lambda, dynamic_covers, is_strlit, literal_type, negate, origin_clash
from checker.types import (MAX_CAPACITY, capacity_value, type_size, past_budget, INSTANTIATION_BUDGET, FailureSet, OPEN_FAILURES, failure_set, with_failures, carry_failures, BOOL, DECIMAL, DURATION, FAMILY_TYPES, FLOAT, INT, INT_TYPES, NEVER, STRING, STRING_VIEW, VOID, DynamicT, FnT, LoanT, Named, FLOAT_TYPES,
                           OptionalT, RecordT, Refined, TupleT, Type, TypeParam, Unknown, base_name, core_name, int_bounds)

STRUCTURAL = (TupleT, RecordT)
CHECKED_OPS = ("+", "-", "*", "/", "%", "<<", ">>")     # the operators with a checked operation (6.4, X-345, X-1377)
CHECKED_NAMES = {"+": "add", "-": "sub", "*": "mul", "/": "div", "%": "rem", "<<": "shiftLeft", ">>": "shiftRight"}
# The prelude operations whose signatures may drop a value of a type parameter (10.7): instantiating one at a linear
# type for that parameter is E-OBL-003 (X-621, X-1177, X-1181; D-1660). fortis-types' typer/expr.rs keeps the same
# table, and tests/cases/obligations/dropping_operations.json checks both.
DROPPING_TYPE_PARAMS = {
    "Outcome.map": ("T",), "Outcome.collect": ("T",),
    "List.set": ("T",), "Array.set": ("T",),
    "Set.add": ("T",), "Set.remove": ("T",),
    "Map.set": ("K", "V"), "Map.remove": ("K",), "Map.replace": ("K",), "Map.add": ("K",),
    "OrderedMap.set": ("K", "V"), "OrderedMap.remove": ("K",), "OrderedMap.replace": ("K",), "OrderedMap.add": ("K",),
    "FixedList.push": ("T",), "FixedList.set": ("T",),
    "FixedMap.set": ("K", "V"), "FixedMap.remove": ("K",),
}
# The operation that hands back what a dropping one drops, for the E-OBL-003 message at a linear value (10.7; X-1160,
# D-1677): no correction, since how the old value is handled is the program's choice. fortis-types keeps the same table.
HANDS_BACK = {
    ("Map.set", "V"): "it drops the value it replaces; `replace` hands it back, as in `match m.replace(k, v) { present(old) => ..., null => {} }`",
    ("OrderedMap.set", "V"): "it drops the value it replaces; `replace` hands it back, as in `match m.replace(k, v) { present(old) => ..., null => {} }`",
    ("Set.remove", "T"): "it drops the member it removes; `take` hands it back, as in `match s.take(x) { present(old) => ..., null => {} }`",
    ("Set.add", "T"): "it drops the item when an equal member is present; `replace` puts it in and hands the member back, as in `match s.replace(x) { present(old) => ..., null => {} }`",
}


def dropping_message(where: str, tp: str, shown: str) -> str:
    """The E-OBL-003 message for a dropping prelude operation instantiated at a linear type (10.7)."""
    how = HANDS_BACK.get((where, tp))
    if how is not None:
        return f"{where} cannot be instantiated with the linear type {shown} for `{tp}`: {how} (10.7)"
    return f"{where} cannot be instantiated with the linear type {shown} for `{tp}`: its signature may drop that value; use a consuming loop and handle every item (10.7)"


FLOAT32 = Named("Float32")
FAILURE = Named("Failure")
EFFECT_SHARE_VERIFY_ENV = "FORTIS_EFFECT_SHARE_VERIFY"   # converge every module afresh and compare with the kept (D-2238)
ITERABLE = {"List", "ListView", "Array", "Set", "FixedList", "OrderedMap", "Map"}
# the methods a `T?` receiver has without a null test: the prelude's `Optional` class holds them (6.8, X-479)
OPTIONAL_HELPERS = {"map"}   # interpreter/eval.py RECEIVER_METHODS lists these and `Outcome`'s
OPEN_SCRUTINEE = {"Int", "String", "StringView", "Failure", "Scalar", "Byte", "Decimal", "Duration", "Timestamp"} | set(INT_TYPES)
# The instantiation-depth budget (6.10, X-134; 32, as the copyability judgement's, X-1381): the drop analyses follow a
# type's growing instantiations no further along one path than this many of one declaration (D-2562, D-3051).
DROP_BUDGET = INSTANTIATION_BUDGET    # one budget with the declaration walks (types.py `past_budget`)
# what each derived operation does to a value, for the record of a type past the budget (D-3051)
DERIVED_DOING = {"equals": "comparing", "compare": "ordering", "hash": "hashing", "display": "displaying"}


@dataclass
class Binding:
    type: Type
    mutable: bool = False
    kind: str = "let"            # let | mut | param | editable | owned | self | pattern | for | catch | capture | scope
    depth: int = 0               # block depth of the declaration (0: a parameter)
    hook_place: Optional[str] = None  # target parameter identity in a woven hook
    hook_borrow_only: bool = False
    absent_callable: bool = False  # constant null aspect argument: no invocation can occur (11.8)
    launched: Optional[tuple] = None  # an immutable `let` a launch initialised: (scope, its depth, why its future is not seen) (12.5; X-956)


class Env:
    def __init__(self, parent: Optional["Env"] = None):
        self.parent = parent
        self.vars: Dict[str, Binding] = {}

    def lookup(self, n: str) -> Optional[Binding]:
        e = self
        while e is not None:
            if n in e.vars:
                return e.vars[n]
            e = e.parent
        return None

    def get(self, n: str) -> Optional[Type]:
        b = self.lookup(n)
        return b.type if b else None

    def set(self, n: str, t: Type, mutable=False, kind="let"):
        self.vars[n] = Binding(t, mutable, kind)


def hook_scope(e: Env) -> None:
    """A hook's scope keeps only the target's `self` of its target's parameters: the hook reaches the others through
    `needs`, which binds them after, and every other name it writes is its aspect module's, a constant that shares a
    target parameter's name included, on a function and on a method alike (LR 11.8; D-2368)."""
    for pn in [n for n in e.vars if n != "self"]:
        del e.vars[pn]


def base_type(t: Type) -> Type:
    t = t.inner if isinstance(t, LoanT) else t
    while isinstance(t, Refined):
        t = t.base
    return t


def strip(t: Type) -> Type:
    return t.inner if isinstance(t, LoanT) else t


def known(t: Type) -> bool:
    return not isinstance(t, Unknown)


def text_type(t: Type) -> bool:
    """A core `String` or `StringView`, refined or not."""
    while isinstance(t, Refined):
        t = t.base
    t = strip(t)
    return isinstance(t, Named) and not t.package and t.name in ("String", "StringView")


def snapshot_kind(t: Type) -> Optional[str]:
    """What a snapshot compares (14, X-859): `text` for a String, `lines` for a List[String], else None (the caller
    asks whether the type is Displayable)."""
    if text_type(t):
        return "text"
    base = t.base if isinstance(t, Refined) else t
    if isinstance(base, Named) and not base.package and base.name == "List" and len(base.args) == 1 and text_type(concrete(base.args[0])):
        return "lines"
    return None


def source_text(node) -> str:
    """A node's source as its tokens spell it, for a message."""
    return " ".join(t.text for t in tokens(node))


def find_tokens_close(node) -> Optional[Token]:
    """The `]` that closes a postfix index (`[` expr `]`)."""
    kids = children(node)
    return kids[-1] if kids and isinstance(kids[-1], Token) and kids[-1].text == "]" else None


def spelled(ts: List[Token]) -> str:
    """Tokens of one line as the source spells them, each gap the columns between two tokens, for a correction's
    replacement (the Rust checker's `spelled`)."""
    out = ""
    for k, t in enumerate(ts):
        if k:
            out += " " * max(t.col - ts[k - 1].col - len(ts[k - 1].text), 0)
        out += t.text
    return out


def outer_parens(ts: Sequence[Token]) -> bool:
    """Whether the first token's `(` is closed by the last token's `)`, so the two enclose the whole expression."""
    depth = 0
    for i, t in enumerate(ts):
        if t.text == "(":
            depth += 1
        elif t.text == ")":
            depth -= 1
            if depth == 0 and i != len(ts) - 1:
                return False
    return depth == 0


def int_literal(node) -> Optional[int]:
    """The value of an operand that is an unsuffixed integer literal, negated or in parentheses or not: the operand an
    arithmetic newtype's table reads as the newtype or as its base (6.9, X-1404). None for any other operand. fortisc's
    `int_literal`."""
    if node is None:
        return None
    ts = [t for t in tokens(node) if t.kind != "NL"]
    while len(ts) >= 3 and ts[0].text == "(" and ts[-1].text == ")" and outer_parens(ts):
        ts = ts[1:-1]
    negated = len(ts) == 2 and ts[0].text == "-"
    if negated:
        ts = ts[1:]
    if len(ts) != 1 or ts[0].kind != "INT":
        return None
    v = literal_type(ts[0]).lo
    return -v if negated else v


def number_literal(node, base: str) -> bool:
    """Whether an operand is a literal of a number representation's own kind, negated or in parentheses or not: a
    `Decimal` literal (`2d`) for `Decimal`, a float literal of its type (`2.0`, `2.0f32`) for `Float` and `Float32`
    (6.9, X-1404). fortisc's `number_literal`."""
    if node is None:
        return False
    ts = [t for t in tokens(node) if t.kind != "NL"]
    while len(ts) >= 3 and ts[0].text == "(" and ts[-1].text == ")" and outer_parens(ts):
        ts = ts[1:-1]
    if len(ts) == 2 and ts[0].text == "-":
        ts = ts[1:]
    if len(ts) != 1:
        return False
    if ts[0].kind == "FLOAT":
        return base in ("Float", "Float32") and ts[0].text.endswith("f32") == (base == "Float32")
    return ts[0].kind == "DEC" and base == "Decimal"


def postfix_shape(node) -> Optional[str]:
    """What an operand is below its single-child wrappers, when `as` can follow it unparenthesised (5.6): a token, a
    postfix expression (a call, a field, an index) or a parenthesised expression; None for anything looser."""
    while not isinstance(node, Token) and len(children(node)) == 1:
        node = children(node)[0]
    if isinstance(node, Token):
        return "token"
    kids = children(node)
    if name(node) == "postfixExpr":
        return "postfix"
    if name(node) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
        return "parenthesised"
    return None


def hole_sources(tk: Token) -> List[str]:
    """The source of each `${…}` hole of a string token, in order: the lexer's record, which skips strings nested in a
    hole (D-161), else (a synthesised token) a scan of its text."""
    return [s for s, _, _ in tk.interps] if getattr(tk, "interps", None) else holes_of(tk.text)


def holes_of(text: str) -> List[str]:
    """The source of each `${…}` hole of a string literal's text, in order (braces only; see `hole_sources`)."""
    body, i, out = text[1:-1], 0, []
    while i < len(body):
        if body[i] == "\\":
            i += 2
            continue
        if body.startswith("${", i):
            depth, j = 1, i + 2
            while j < len(body) and depth:
                if body[j] == "{":
                    depth += 1
                elif body[j] == "}":
                    depth -= 1
                j += 1
            out.append(body[i + 2:j - 1])
            i = j
        else:
            i += 1
    return out


def lower_names(toks: Sequence[Token]) -> Set[str]:
    """The text of every LOWER token among `toks`, those inside the holes of a string token included: a hole is an
    expression evaluated where its string is (3.6), so a place named only in `"${t.label}"` is named (D-391)."""
    out: Set[str] = set()
    for t in toks:
        if t.kind == "LOWER":
            out.add(t.text)
        elif t.kind == "STR" and "${" in t.text:
            for src in hole_sources(t):
                try:
                    out |= lower_names(lexer_mod.lex(src))
                except Exception:  # noqa: BLE001
                    continue
    return out


def with_hole_tokens(toks: Sequence[Token]) -> List[Token]:
    """`toks`, each string token followed by the tokens of its `${…}` holes at their places in the file, a hole's own
    holes included: a hole is an expression evaluated where its string is (3.6), so a name written only in
    `"v ${helper()}"` is written, and after the tokens before its string (D-2052; fortis-types `with_hole_tokens`)."""
    out: List[Token] = []
    for t in toks:
        out.append(t)
        if t.kind == "STR" and "${" in t.text:
            for k, src in enumerate(hole_sources(t)):
                try:
                    out.extend(with_hole_tokens(Typer.hole_tokens(t, k, src)))
                except Exception:  # noqa: BLE001
                    continue
    return out



def const_place_message(place: str) -> str:
    """E-OWN-001's message where the place is an associated constant or a part of one (`Box.h`, `Box.h.items`): no code
    changes it and no binding takes it over, and since a marker takes a place rooted in a binding or `self`, an owned
    copy is made through a module constant (7.2, 9.3; X-1333; fortis-types `const_place_message`)."""
    segs = place.split(".")
    i = max(k for k, x in enumerate(segs[:-1]) if x[:1].isupper())
    const, nm, rest = ".".join(segs[:i + 2]), segs[i + 1].split("[")[0], place[len(".".join(segs[:i + 2])):]
    part = " or a part of one" if rest else ""
    return (f"`{place}` is an associated constant{part}, which no code changes and no binding takes over (9.3): read it where "
            f"a loan is taken, or name it in a module constant (`const {nm} = {const}`) and write `copy {nm}{rest}`, since a marker "
            f"takes a place rooted in a binding or `self` (7.2; X-1333)")



def declared_fn_in(t: Type) -> bool:
    """Whether a type is a declared `fn` type: a function type of no lambda and not `dynamic` (8.4). An optional one,
    or one inside a tuple or a record, is not: native code holds different closures there in no form (D-2573).
    fortis-types' `declared_fn_in`."""
    t = strip(t)
    return isinstance(t, FnT) and not t.identity and not t.dynamic


def closure_ids_of(t: Type) -> Set[str]:
    """The lambdas' identities a type holds (8.4)."""
    t = strip(t)
    if isinstance(t, FnT):
        return {t.identity} if t.identity and not t.dynamic else set()
    if isinstance(t, OptionalT):
        return closure_ids_of(t.inner)
    if isinstance(t, TupleT):
        return set().union(*(closure_ids_of(i) for i in t.items)) if t.items else set()
    if isinstance(t, RecordT):
        return set().union(*(closure_ids_of(v) for _, v in t.fields)) if t.fields else set()
    if isinstance(t, Named):
        return set().union(*(closure_ids_of(a) for a in t.args)) if t.args else set()
    return set()


def marker_of(e) -> Optional[str]:
    """The ownership marker an expression is, below its single-child wrappers and parentheses (`copy p`, `(alias p)`),
    else None (7.5)."""
    while e is not None and not isinstance(e, Token):
        kids = children(e)
        if name(e) == "markerExpr":
            ts = tokens(kids[0]) if kids else []
            return ts[0].text if ts else None
        if name(e) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
            e = kids[1]
            continue
        if len(kids) != 1:
            return None
        e = kids[0]
    return None


def literals_only(e) -> bool:
    """An expression built of literals alone: string, number and Boolean literals, tuple and record literals, and
    `List.of(...)` or `[...]` of them, so that an expected type reaches every literal in it (D-2530)."""
    ts = tokens(e)
    for i, tk in enumerate(ts):
        if tk.kind in ("STR", "RAW", "INT", "FLOAT", "DEC", "DUR", "PUNCT") or tk.kind == "KW" and tk.text in ("true", "false"):
            continue
        if tk.kind == "UPPER" and tk.text in ("List", "Map") and i + 2 < len(ts) and ts[i + 1].text == "." and ts[i + 2].text == "of":
            continue
        if tk.kind == "LOWER" and tk.text == "$prelude" and i + 2 < len(ts) and ts[i + 2].text in ("List", "Map"):
            continue                                   # a list or map literal's call names the standard type (X-1379, X-1415)
        if tk.kind == "LOWER" and (tk.text == "of" and i > 0 and ts[i - 1].text == "." or i + 1 < len(ts) and ts[i + 1].text == ":"):
            continue
        return False
    return True


def map_literal_hint(have: Type, want: Type, tok: Token) -> str:
    """What a map literal's E-TYP-040 adds where an `OrderedMap` or a `VariantMap` is expected (6.2; X-1415 rule 5): the
    literal always builds the standard `Map`, so the record names the form that builds the type wanted. fortis-types
    `map_literal_hint` is the same."""
    h, w = strip(have), strip(want)
    while isinstance(w, OptionalT):
        w = strip(w.inner)
    if tok.text != "$prelude" or not (isinstance(h, Named) and h.name == "Map" and not h.package and isinstance(w, Named) and not w.package):
        return ""
    if w.name == "OrderedMap":
        return "; a map literal builds a `Map`: write `OrderedMap.of(…)` for an ordered map (6.2)"
    if w.name == "VariantMap":
        return "; a map literal builds a `Map`: a variant map is written with braces, `{ Variant: value }` (6.9)"
    return ""


def owned_text(t: Type) -> Optional[Type]:
    """`t` with `String` for each `StringView` and an integer literal's exact type widened to its base, for writing as a
    binding's annotation; None where `t` names a type that is not a core type (D-2530)."""
    if isinstance(t, TupleT):
        items = [owned_text(i) for i in t.items]
        return None if any(i is None for i in items) else TupleT(tuple(items))
    if isinstance(t, RecordT):
        fields = [(k, owned_text(v)) for k, v in t.fields]
        return None if any(v is None for _, v in fields) else RecordT(tuple(fields))
    if isinstance(t, OptionalT):
        inner = owned_text(t.inner)
        return None if inner is None else OptionalT(inner)
    if isinstance(t, Refined) and t.kind == "exact" and t.base.name in INT_TYPES and not t.base.package:
        return t.base
    if isinstance(t, Named) and not t.package and t.origin in ("", "fortis.prelude"):
        if t.name == "StringView" and not t.args:
            return STRING
        if t.name in ("List", "Map", "String", "Bool", "Float", "Decimal") or t.name in INT_TYPES:     # a map literal's too (X-1415)
            args = [owned_text(a) for a in t.args]
            return None if any(a is None for a in args) else Named(t.name, tuple(args), t.package, t.origin)
    return None


class ExtensionDecl(Decl):
    """The callee of a call that resolved to an extension method (9.9; X-1403): the extension's function in its own
    module, named by its target, so the call's summary is the one its module publishes under `Extension.label`."""
    def __init__(self, ext: Extension):
        super().__init__("extension", ext.target.show(), ext.sig.exported, ext.module, ext.package)
        self.extension = ext

    def as_named(self, args: Tuple[Type, ...] = ()) -> Named:
        base = extension_base(self.extension.target)
        return base if isinstance(base, Named) else Named(self.name)


class Typer(FutureAnalysis):
    def __init__(self, dc: DeclChecker):
        self.dc = dc
        self.lending = False        # the next `expect_type` judges a loan, not a conversion (X-883)
        self.lending_place = False  # ... a loan of an existing place, which converts only at the top level (DQ5)
        self.table = dc.table
        self.module = dc.module_name
        self.package = dc.package
        self.entry_module: Optional[str] = dc.entry_module   # the program's entry module (4.6), whose `main` creates the capabilities
        self.records = dc.records
        self.aliases: Dict[str, str] = {}
        self.self_type: Optional[Named] = None
        self.self_mode: str = "self"
        self.ret_type: Optional[Type] = None
        self.in_try: bool = False
        self.head_sig = None                                     # the signature whose body is typed, for a modifier's correction
        self.ctx: List[str] = []          # "arm" | "ifexpr" | "catch" | "loop" | "whilecond" | "lambda" | "hook" | "function"
        self.arm_types: List[List[Type]] = []
        self.loop_labels: List[Optional[str]] = []
        self.give_seen: List[bool] = []
        self.facts: Facts = Facts()
        self.diverged: bool = False
        self.coll_path: Optional[str] = None
        self.array_counts: Dict[Tuple[int, int], int] = {}     # `a.count()` of an `Array[T, N]`, by its name token: N (D-1891)
        self.element_indexes: Set[Tuple[int, int]] = set()      # `[` of an index read of a List, Array or FixedList (7.2; D-2369)
        self.declaring = False                                   # declared_type: a place's type only, its index judged where it is read (D-2545)
        self.coll_element: Optional[str] = None                  # the receiver's path when it is a list's element (7.2; D-2369)
        self.coll_element_text: Optional[str] = None             # ... as written, for an element at a variable index (D-2545)
        self.own: Owners = Owners()
        self.depth: int = 0
        self.arg_mode: Optional[str] = None       # parameter mode of the argument being typed ("" | "editable" | "owned" | "from")
        self.receiver: Optional[Tuple[str, str]] = None   # (place path, marker) of a marked receiver for the next call
        self.in_marker: bool = False
        self.pending: Optional[Tuple[str, str, Token]] = None   # a marked place awaiting its binding (let) or position
        self.copy_refused: Set[Tuple[int, int]] = set()          # `copy` markers already E-OWN-002, by line and column (D-341)
        self.res_stack: List[List[Tuple[str, str]]] = []       # reservations of the enclosing calls being evaluated (5.7)
        self.infer_capture_node = None
        self.capture_probe_node = None
        self.capture_uses = []
        self.inferred_heads = {}
        self.lambda_modes = {}
        self.lambda_modifiers = {}
        self.function_modifiers = {}
        self.aspect_bindings = {}
        self.lambda_kind: List[str] = []                        # kinds of the lambdas being typed (8.2)
        self.lambda_fn_toks: list = []                           # the `fn` (and `mut`) of each lambda being typed, for a kind's correction
        # the statement temporaries (R28, X-862): every value a statement makes and has not handed to an owner yet, as
        # (type, token, block depth, linear, node key, statement); registered where it becomes fresh (`infer`), released
        # where it is handed on, destroyed at the statement's end and at every exit that leaves it (7.9, 11.3, 10.1)
        self.in_flight: List[Tuple[Type, Token, int, bool, object, int]] = []
        self.handing: List[object] = []                         # temporaries a call, constructor, tuple or record takes once made
        self.temps_reported: Set[Tuple[int, int]] = set()       # linear temporaries already reported lost (one record each)
        self.linear_futures: Set[Tuple[int, int]] = set()       # async calls whose future owns a linear value (12.3; D-978)
        self.call_sites: Dict[Tuple[int, int], bool] = {}       # each call's callee token: whether the call is async (12.3; D-987)
        # pool work native code keeps on the scheduler's thread, named at check time (12.5; X-1451): each call's callee
        # and argument types, each body's awaits and scopes, and the pool launches (pool_placement.py)
        self.pool_calls: Dict[Tuple[int, int], tuple] = {}
        self.pool_receivers: Dict[Tuple[int, int], Type] = {}   # each method call's receiver type, at its name token
        self.pool_lambda_depth = 0                              # inside a lambda's body, a function of its own
        self.pool_facts: Dict[str, dict] = {}
        self.pool_launches: List[tuple] = []
        # a pattern that owns what it matches (an owning `match`, a destructuring `let`), and the arm pattern whose own
        # catch-all E-MAT-002 already reports: a `_` or `otherwise` there drops a linear value (9.8; D-976)
        self.pattern_owner: Tuple[bool, object] = (False, None)
        self.stmt_tag = 0                                       # the statement whose temporaries are being registered
        self.stmt_serial = 0
        self.drop_code_cache: Dict[Type, bool] = {}
        # (type, what was done to it) for each analysis that passed DROP_BUDGET, for a record (D-2562, D-3051)
        self.drop_overflows: List[Tuple[Type, str]] = []
        self.drop_overflow_of: Dict[Type, List[Tuple[Type, str]]] = {}   # what a cached drop_runs_code answer passed the budget at
        self.conversion_takes = False
        self.stmt_records: Dict[int, int] = {}                  # where each statement's records start
        self.drops: Optional[dict] = None                       # deferred cleanup charges of the function being typed (X-822)
        self.last_closure: Optional[dict] = None                # captures of the lambda just typed, awaiting its binding
        self.closures: Dict[str, dict] = {}                     # closure binding -> {"kind", "captures": [(path, marker)]}
        self.discharges: List[dict] = []                        # failures discharged without a report (for the recovers effect, DEL-19)
        self.eff: Summary = Summary()                           # the effect summary of the body being typed (11.1)
        self.fresh: Set[str] = set()                             # locals whose storage is fresh in this activation (11.3)
        self.editable_params: Set[str] = set()
        self.summaries: Dict[str, Summary] = {}                  # function/method label -> summary (fixed point across the module)
        self.storage_substitution: Dict[str, Type] = {}
        self.storage_calls: Set[tuple] = set()
        self.storage_failed = False
        self.storage_expected = None
        self.current_label: str = ""
        self.current_pure = False            # the body being typed is `pure`: a correction never names `report` (D-926)
        self.async_body: bool = False
        self.call_decl: Optional[Decl] = None
        self.call_label: str = ""
        self.final_pass: bool = True
        self.reported: Set[str] = set()
        self.schema: Optional[Decl] = None                       # the observation schema attached by @observe (13)
        self.schema_unknown: bool = False
        self.current_aspects: list = []                          # aspectUse nodes of the function being typed (11.8)
        self.caps_calls: int = 0                                 # Host.capabilities() calls in the body (11.6)
        self.architecture_enabled = False
        self.architecture_calls = []
        self.call_sigs: Dict[Tuple[int, int], Sig] = {}          # a call's callee by its name token's position (5.5, `@ignorable`)
        self.row_source_types = {}
        self.test_body: bool = False                             # typing a test or property body: `or fail` is implied (14, X-345)
        self.in_test_code: bool = False                          # inside a test or property body, lambdas included: `expect` is allowed (14)
        self.snapshot_kinds: dict = {}                           # (line, column) of a snapshot `expect` -> what it compares (14, X-859)
        self.effect_worklist = None
        self.effect_publish_enabled = True
        self.effect_required = set()
        self.summary_evaluations = {}
        self.module_declarations = {}
        self.effect_modules = {}  # (library identity, module) -> lexical context and converging summaries
        self.effect_shared = None  # while `run` converges: the session's converged summaries it may take (D-2238)
        self.mixin_view: Optional[str] = None                    # typing a mixin's body at an application: only exported members (9.6)
        self.row_name: Optional[str] = None                      # the `as` binding of a `cases` table being typed (14)
        self.row_uses: Dict[str, List[Type]] = {}                # the types the body expects of each row field (14, D-50.3)
        self.consumed_ops: Set[int] = set()                      # nodes that `or`, `catch` or `match` consume (14)
        self.implied_fails: List[Tuple[int, int]] = []           # positions of calls with an implied `or fail` (14)
        self.mixin_conversions = {}                           # (lexical file, applying file, class) -> conversion facts
        self.conversions: Dict[Tuple[int, int], dict] = {}       # `as` token position -> the conversion it resolved to (6.13, X-475)
        self.used_extensions: Set[Tuple[str, str]] = set()      # (import path, name) of each imported extension a call resolved to (9.9)
        self.implied_regions: Set[Tuple[int, int]] = set()       # first operators of a test's checked regions (14, 6.4)
        self.tparams_in_scope: Set[str] = set()                  # the type parameters of the body being typed (6.10)
        # in a mixin's body, the applying class's type parameters: in scope for the types of values (`self`), but no
        # name in the body denotes them, as its names resolve in the mixin's declaring module (9.6; D-960)
        self.mixin_hidden: Set[str] = set()
        self.where_in_scope: list = []                           # its owner's and its own `where` bounds, with arguments
        self.pending_owner_where: tuple = ()                     # a generic class's bounds, for the method call checked next
        self.const_stack: Set[str] = set()                       # constants whose value is being typed (a cycle guard)
        self.elaborations: List[str] = []                        # aspect elaboration records (golden tests, LANG-11-09)
        self.defer_depth: int = 0                                # > 0 while typing a deferred block (12.1)
        self.class_pattern_uses = set()                       # resolved class pattern heads, for import uses (D-855)
        self.bare_variant_uses: Dict[Tuple[int, int], Tuple[str, str]] = {}  # bare variant -> its enum's (module, name) (D-905)
        self.compared_variants: Set[Tuple[int, int]] = set()     # those that are an operand of `==` or `!=` (9.7, D-905)
        self.node_types: Optional[Dict[int, Type]] = None        # id(expr node) -> inferred type when recording (DEL-25)
        self.branch_expected: List[Optional[Type]] = []           # the type a `give`/`recover` value joins, when known
        self.branch_target = False                                 # typing a branch value whose target type is known
        # the module being typed and how often each name is written in it, read by a correction that must not break
        # another use (D-2012, D-2015); a probe activation shares them (`share_module_names`; D-2050)
        self.module_tree = None
        self.expected_value = None                               # the expression whose value `expect_value` judges (D-2960)
        self.punned: Set[Tuple[int, int]] = set()                # where an argument is a pun, `sku` for `sku: sku` (D-2960)
        self.name_uses_tree = None
        self.name_uses: Dict[str, int] = {}
        self.upper_uses: Set[str] = set()
        self.module_last_tok: Optional[Token] = None
        self.closure_info: Dict[int, dict] = {}                  # id(lambda node) -> {kind, captures}
        self.regions: List[dict] = []                            # checked-arithmetic regions being typed (6.4, X-345)
        self.hole_depth: int = 0                                 # typing an interpolation hole, where no `or fail` may stand (3.6)
        self.const_string: bool = False                          # typing a constant expression's string: its holes show only constant displays (5.1; D-3111)
        self.const_depth: int = 0                                # constant expressions being typed, where a route group may stand (D-3116)
        self.chain_span = None                                   # the first and last token positions of the postfix chain being typed
        self.optional_left = None                                # the span of the `??` left operand being typed, where an optional is wanted
        self.unresolved_args: int = 0                            # > 0 while typing an unresolved call's arguments (D-304)
        # while unresolved_args > 0, the order in which each expression was last typed: an unresolved call's argument
        # list types each expression in it once, never again one typed since the list began (D-2387)
        self.typed_order: Dict[int, int] = {}
        self.typed_count = 0
        self.checked_ops: Set[Tuple[int, int]] = set()           # (line, column) of each checked operator (6.4, X-345)
        # P0 (6.4, 6.13; X-1402): the `as` a handler handles directly, and those of them proved, for `proved_handler`;
        # the place types the facts sharpened while a conversion's operand was typed, for `conversion`
        self.handled_as: Set[Tuple[int, int]] = set()
        self.p0_conversions: Dict[Tuple[int, int], tuple] = {}
        self.sharpened: Optional[Dict[str, Type]] = None
        self.or_depth = 0                                        # narrowing a `||` operand: null tests narrow nothing (R12; X-1402)
        # the first cut's intervals (X-1402; D-2610): an expression's, by its node, where narrower than its type's, and each
        # prelude length call's, by its name; `fine_of` reads them, and they decide proofs but never make a type
        self.fine_iv: Dict[int, iv.Interval] = {}
        self.length_calls: Dict[Tuple[int, int], iv.Interval] = {}
        self.last_fine: Optional[iv.Interval] = None
        # file -> (line, column) of each operator in a checked region -> its integer type, whose checked operation the
        # operator is (6.4, X-1377): the interpreter reads it, as fortisc's lowering reads `region_types`
        self.region_types: Dict[str, Dict[Tuple[int, int], str]] = {}
        # file -> (line, column) of an arithmetic newtype's operator in a checked region whose construction is checked
        # -> (low, high, newtype): the region's `x as N` step there (6.9, X-1404), which the interpreter runs
        self.refine_ops: Dict[str, Dict[Tuple[int, int], Tuple[Optional[int], Optional[int], str]]] = {}
        self.nt_ivs: Dict[Tuple[int, int, int, int], iv.Interval] = {}   # an arithmetic newtype expression's span -> its interval (6.9)
        self.nt_result_iv: Optional[iv.Interval] = None          # the interval of the last newtype operation typed (6.9)
        self.guards: List[Tuple[str, int, Token]] = []           # MutexGuard bindings (name, depth, token) live in the body (12.3)
        self.scope_depths: List[Tuple[str, int]] = []            # (scope name, block depth) of enclosing scope blocks (12.5)
        self.launch_loans: Dict[Tuple[int, int], List] = {}      # a launch's token -> the loans its task carries (12.5; X-956)
        self.deferred: List[Tuple[int, Set[str], Token]] = []    # (block depth, places the defer names, token) of active defers
        self.defer_cancellations = {}         # summaries keyed by deferred block identity (D-1540)
        self.defer_bodies: List = []           # (block depth, deferred block) registered in the blocks being walked (D-75)
        self.exit_frames: List = []            # (depth, states) per if-expression branch, match arm and catch block: the
                                               # states at each `give`/`recover`, after the cleanup they run (D-76)
        self.give_captures: List = []          # beside exit_frames: the frame's captured fields at each `give`/`recover` (13; D-1823)
        self.defer_captures = {}               # deferred block identity -> {field: (state, capture token)} it captures (13; D-1449)
        self.capture_tokens: Dict[str, Token] = {}   # field -> its latest `capture` statement's field token (13)
        self.body_exits = {"success": [], "failure": []}   # the frame at the body's success and failure exits, for its hooks (13; D-1448)
        self.second_captures: Set[Tuple[int, int]] = set()  # deferred captures already reported as a second capture (13)
        self.break_frames: List = []           # (label, depth, states) per loop: the states at each `break` (D-72)
        self.linear_loops: List = []           # (loop depth, item token): hidden owned linear remainders (D-588)
        self.block_rest: List = []             # the statements after the one being walked, in its block (D-75)
        self.catch_bound: List[str] = []                        # failure bindings of the enclosing catch blocks
        self.carried: List = []                                  # loans a call result carries, awaiting their binding
        self.arm_loans: List[List] = []        # per if-expression branch, match arm and catch block: the loans each `give`/`recover`
                                               # value carries, handed to the expression's consumer (7.3; D-355, D-395)
        self.arm_owned: List[bool] = []        # per branch: whether a `give`/`recover` value is one of the function's own (D-389)
        self.owned_parts: Set[int] = set()     # id(expr node) of each value that owns a bearing part beside a loan (7.9; D-369)
        self.coalesced_places: Dict[int, str] = {}   # id(`p ?? v` node) -> `p`, a bare owned place whose value the result is (D-357)
        self.part_owners: Set[str] = set()     # bindings that own such a part: a loan drawn from one is a loan of it (D-369, D-388)
        self.built_values: Set[str] = set()    # bindings a tuple or record literal initialised: the function's own value (7.6; D-2979)
        self.assigned_views: Set[str] = set()  # view bindings whose loan an assignment gave them: they may be assigned again (D-3070)
        self.carried_temps: List[Tuple[Token, int]] = []         # temporaries an async call's future lends, with the call's depth (12.3; D-31)
        self.temporary_values: Set[int] = set()  # expressions that may own a statement temporary (7.9; D-562)
        # Every tree parsed during the check (an interpolation hole, a capture place) stays alive with the typer: the
        # tables above are keyed by id(node), and a freed tree's ids can be reused by a later parse, which would then
        # inherit its entries (a hole operand taken for a statement temporary; D-2173).
        self.parsed_trees: List[object] = []
        self.temporary_borrows: List[Token] = []  # loans of those temporaries in the expression being inferred
        self.temporary_receiver = False
        self.receiver_span: Optional[List[Token]] = None   # the tokens of the receiver expression of the method call typed next (D-1595)
        self.fresh_receiver = False                    # the receiver of the call being typed is a fresh value (D-937)
        self.chain_fresh: Dict[int, bool] = {}          # per postfix chain: whether its value is fresh (D-937)
        self.optional_arguments = False                         # the next call skips arguments on null (D-742)
        self.optional_scopes = []                               # (external obligations, argument token)
        self.call_depth = 0                                      # calls being checked, innermost last
        self.use_ok: bool = True
        self.field_closures = self.dc.session.field_closures  # shared across modules and both passes (8.4)
        self.pending_call_expected: Optional[Type] = None        # expected type of the call about to be checked, consumed by it
        self.result_expected: Optional[Type] = None              # expected type of a chain's last call, copied across at the call itself
        self.config_targets: Dict[Tuple[int, int], Type] = {}    # `Config.load` sites -> the annotated binding's type (Platform 10.1)
        self.call_args_limit: Optional[int] = None               # the next call checks only its first n arguments (a `Logger` call, X-907)
        self.kit_argument: Optional[str] = None                  # typing the HTTP kit's own argument of this name (X-1173, X-1182)
        self.map_place_refused = None                            # (index token, record index) of a refused map index place (D-1675)
        self.lambda_fn_tok: Optional[Token] = None               # the `fn` of the lambda whose claims are judged (D-1667)
        self.lambda_recovers_breaks = False                      # that lambda is expected as a function type that is not `recovers` (D-2012)
        self.if_let_loans: Dict[str, Tuple[str, str, str]] = {}  # a binding an `if let` lends: (its form, the name, the place) (5.2; X-1414)

    # ---- records ----------------------------------------------------------------------
    def rec(self, code, msg, rule, tok, fields):
        if code == "E-OWN-001" and isinstance(fields, dict) and self.is_const_path(fields.get("place")):
            msg = const_place_message(fields["place"])
        self.dc.rec(code, msg, rule, tok, fields)

    def typ(self, code, msg, tok, expected, actual, span, rule="LANG-06-01"):
        self.rec(code, msg, rule, tok, {"expected_type": expected, "actual_type": actual, "primary_span": span})

    def decl_of(self, t: Type) -> Optional[Decl]:
        """The declaration of a named type. A type is known by its identity (package@version and module, LANG-04-04),
        computed in the module that declares it, not by a same-named declaration this module happens to import:
        `import acme.left.items as left` enters `left.Item`, whose values are `Item`."""
        t = strip(t)
        if isinstance(t, (Named, Refined)):
            return self.dc.resolve_type(t)
        return None

    def foreign(self, d: Decl) -> bool:
        return d.module != self.module

    # ---- visibility (4.4) -------------------------------------------------------------
    def member_visible(self, d: Decl, member: str) -> bool:
        if member in d.fields:
            if d.fields[member][1]: return True
        elif member in d.methods:
            if d.methods[member].exported: return True
        elif member in d.constants and d.kind in ("class", "enum"):
            # an associated constant is private unless marked `export` (4.4; X-1318, D-2073)
            if member in d.exported_consts: return True
        else:
            provided = [md.methods[member] for mx in d.mixins
                        if (md := self.dc.resolve_type(mx)) is not None and member in md.methods]
            if not provided or provided[-1].exported:
                return True
        for iface in d.implements:
            idecl = self.dc.resolve_type(iface)
            if idecl is not None and (member in idecl.methods or member in idecl.constants):
                return True
            if iface.interface_key() == "Abandonable" and member == "abandon":
                return True
        owner = self.decl_of(self.self_type) if self.mixin_view is not None and self.self_type is not None else None
        if owner is not None and (d.name, d.module) == (owner.name, owner.module):
            mdecl = self.table.get(self.mixin_view)
            if mdecl is not None and mdecl.kind == "mixin" and mdecl.module == self.module and ("requires:" + member) in mdecl.methods:
                return True
        return False

    def check_member(self, d: Decl, member: str, tok: Token, what: str = "member"):
        if bindings.privileged(tok, d.module, d.name, member):
            return                                 # a private member a binding keeps for its generated code (3.8)
        # The public `where` overloads also have fortisData names. Only private
        # storage helpers require an authenticated generated call site (D-1235).
        sig = d.methods.get(member)
        if d.model_key is not None and member.startswith("fortisData") and sig is not None and not sig.exported:
            from checker.models import generated_line_allowed
            if not generated_line_allowed(self.dc.file, tok) and self.dc.off_the_wire(d.as_named()) is not None:
                self.typ("E-TYP-090", "a password model's storage codec is available only to generated storage operations", tok,
                         "a generated storage operation", "authored access", member, "LANG-06-10")
        # a mixin body sees only the exported members of the class it is applied to, in the same module too (9.6)
        owner = self.decl_of(self.self_type) if self.mixin_view is not None and self.self_type is not None else None
        through_mixin = owner is not None and (d.name, d.module) == (owner.name, owner.module)
        if (self.foreign(d) or through_mixin) and not self.member_visible(d, member):
            why = f"a mixin ({self.mixin_view}) sees only the exported members of {d.name} (9.6)" if through_mixin else f"{d.name} is declared in {d.module}"
            self.rec("E-NAM-004", f"{what} `{member}` of {d.name} is not exported; {why}", "LANG-04-09" if what != "field" else "LANG-09-02",
                     tok, {"name": member, "candidates": sorted(k for k, v in d.fields.items() if v[1]) + sorted(k for k, s in d.methods.items() if s.exported) + sorted(d.exported_consts)})

    # ---- the interval domain (6.3) ------------------------------------------------------
    def path_of_place(self, pl) -> Optional[str]:
        """A place's path: `ts.[0].name`; an element at a variable index is `[*]`, which overlaps every element of its
        list (7.2, 7.3; D-2545)."""
        ts = direct_tokens(pl)
        parts = [ts[0].text]
        for k in children(pl)[1:]:
            if name(k) == "memberName":
                parts.append(tokens(k)[0].text)
            elif isinstance(k, Token) and k.kind == "INT":
                parts.append("[" + k.text + "]")
            elif isinstance(k, Token) and k.kind == "LOWER":
                parts.append("[*]")
        return ".".join(parts)

    def path_of_place_prefix(self, pl, upto: Token) -> str:
        """The path of the part of a place before its index `upto`: `xs` in `xs[0]`, `self.items` in `self.items[2]`."""
        ts = direct_tokens(pl)
        parts = [ts[0].text]
        for k in children(pl)[1:]:
            if k is upto:
                break
            if name(k) == "memberName":
                parts.append(tokens(k)[0].text)
            elif isinstance(k, Token) and k.kind == "INT":
                parts.append("[" + k.text + "]")
            elif isinstance(k, Token) and k.kind == "LOWER":
                parts.append("[*]")
        return ".".join(parts)

    def moved_place(self, e) -> bool:
        """Is `e` exactly `move place`: a value its owner gives up, with no call after it (7.6, DQ4)?"""
        while e is not None and name(e) in ("expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr",
                                            "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr",
                                            "unaryExpr") and len(children(e)) == 1:
            e = children(e)[0]
        if e is None or name(e) != "markerExpr" or len(children(e)) != 2:
            return False
        return [t.text for t in tokens(children(e)[0])] == ["move"]

    def path_of_expr(self, e) -> Optional[str]:
        """The place path of an expression that is a place (a binding, self, or a member path), else None."""
        if e is None:
            return None
        n = name(e)
        kids = children(e)
        if n in ("constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr",
                 "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "exprStmt") and len(kids) == 1:
            return self.path_of_expr(kids[0])
        if n == "place":
            return self.path_of_place(e)
        if n == "markerExpr" and len(kids) == 2:
            return self.path_of_place(find(e, "place"))
        if n == "primaryExpr":
            if len(kids) == 1 and isinstance(kids[0], Token) and (kids[0].kind == "LOWER" or kids[0].text == "self"):
                return kids[0].text
            if len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                return self.path_of_expr(kids[1])
            return self.assoc_const_path(e)
        if n == "postfixExpr":
            root = self.path_of_expr(kids[0])
            if root is None:
                return None
            for pf in kids[1:]:
                k = children(pf)
                if k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and name(k[1]) == "memberName":
                    root += "." + tokens(k[1])[0].text
                elif k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and isinstance(k[1], Token) and k[1].kind == "INT":
                    root += ".[" + k[1].text + "]"   # a tuple's element is a place, spelt as `place` spells `t[0]` (7.2; D-1593)
                else:
                    return None
            return root
        return None

    def element_place(self, e) -> Optional[str]:
        """The place path of an element read, `ts[0]`, `grid[0][1]`, `ts[0].name`, `self.items[2]`, and at a variable
        index `ts[i]`, whose index is `[*]` (the owner's decision of 9 December; X-1380, D-2545): a place of 7.2 (X-711)
        that path_of_expr, which the loan and fact rules read, leaves out. The marker rule of 7.5 asks the same marker of
        it as of a field path or a tuple's element (D-2369; fortis-types `element_place`). None for any other expression:
        an element of a `ListView` or of a call's result is a value."""
        if e is None:
            return None
        n = name(e)
        kids = children(e)
        if n in ("constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr",
                 "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "exprStmt") and len(kids) == 1:
            return self.element_place(kids[0])
        if n == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
            return self.element_place(kids[1])
        if n != "postfixExpr":
            return None
        root = self.path_of_expr(kids[0])
        if root is None:
            return None
        indexed = False
        for pf in kids[1:]:
            k = children(pf)
            if k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and name(k[1]) == "memberName":
                root += "." + tokens(k[1])[0].text
            elif k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and isinstance(k[1], Token) and k[1].kind == "INT":
                root += ".[" + k[1].text + "]"
            elif k and isinstance(k[0], Token) and k[0].text == "[" and (k[0].line, k[0].col) in self.element_indexes:
                ix = tokens(find(pf, "expr"))
                root += ".[" + (ix[0].text if len(ix) == 1 and ix[0].kind == "INT" else "*") + "]"
                indexed = True
            else:
                return None
        return root if indexed else None

    def unmarked_element(self, e, t: Type) -> Optional[str]:
        """The place path of `e` where it is an element at a literal index whose type asks a marker of an owned position
        (7.2, 7.5; D-2369), else None. A function, or an optional one, is not asked: every backend holds such an element
        bound without a marker as `alias` holds it, and its collection alone destroys it, so a loan of it and a copy are
        one value (7.9; D-2300, X-1380, for review)."""
        return self.element_place(e) if self.element_asks_marker(t) else None

    def element_asks_marker(self, t: Type) -> bool:
        """Whether a list's element of type `t` asks a marker of an owned position: an ownership-bearing type other than
        a function or an optional one (D-2300; X-1380)."""
        if not self.is_bearing(t) or isinstance(t, LoanT):
            return False
        s = strip(t)
        while isinstance(s, OptionalT):
            s = strip(s.inner)
        return not isinstance(s, FnT)

    def element_step(self, epath: str, pf) -> Optional[str]:
        """`epath` extended by one postfix of a chain, while the chain is a list's element or a path through one (7.2;
        D-2369): a member, a tuple's element, an index read (`[*]` at a variable index, D-2545); None for anything else."""
        k = children(pf)
        if k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and name(k[1]) == "memberName":
            return epath + "." + tokens(k[1])[0].text
        if k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and isinstance(k[1], Token) and k[1].kind == "INT":
            return epath + ".[" + k[1].text + "]"
        if k and isinstance(k[0], Token) and k[0].text == "[" and (k[0].line, k[0].col) in self.element_indexes:
            ix = tokens(find(pf, "expr"))
            return epath + ".[" + (ix[0].text if len(ix) == 1 and ix[0].kind == "INT" else "*") + "]"   # D-2545
        return None

    def element_marker(self, e, path: str, t: Type, what: str, loan: str = ""):
        """E-OWN-001 for an ownership-bearing element supplied without a marker to `what`, a position
        whose rule for a place asks one (7.5; D-2369). The list keeps its element, so `move` takes nothing out of it
        (E-OWN-040): the correction is `copy ` where the type is Copyable and the function is not `noalloc`, else
        `alias ` where the position keeps a loan (`loan` is "alias", a `let`), else none, and the message names the
        loan the position may take instead (`loan`, a `from` result's) (fortis-types `element_marker`)."""
        variable = "[*]" in path
        shown = self.written_place(e) if variable else path.replace(".[", "[")
        noalloc = self.head_sig is not None and "noalloc" in self.expanded_mods(self.head_sig)
        copyable = self.dc.is_copyable(strip(t))
        ways = ([f"`copy {shown}`"] if copyable else []) + ([f"`alias {shown}`"] if loan == "alias" else [])
        if loan == "from":
            ways.append(f"a `from` signature with `alias {shown}`")
        told = "write " + " or ".join(ways) if ways else f"{strip(t).show()} is not Copyable, so only taking the element out of the list (`pop`) gives a value of its own"
        if variable and not self.simple_indexes(e):
            told = "bind its index first (`let j = …`), then mark the element read through `j`: " + told   # X-1380
        lst = path[:path.index(".[")].replace(".[", "[")
        self.own_err("E-OWN-001", f"{what}: `{shown}` is an existing ownership-bearing place, kept by the list `{lst}`: {told}",
                     tokens(e)[0], shown if variable else path, "marker required", "LANG-07-01")
        marker = "copy " if copyable and not noalloc else "alias " if loan == "alias" else None
        if marker is None or (variable and not self.simple_indexes(e)):
            return
        ts = tokens(e)
        if not variable:
            self.insert_marker(ts[0], marker, e, path)
        elif ts and ts[0].line == ts[-1].line:
            # the element as the marked place spells it: a tuple's element `.0` is `[0]` there (7.2; D-1593, D-2545)
            self.records[-1]["correction"] = {"kind": "add the marker", "edits": [{
                "file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[0].line,
                "end_column": ts[-1].col + len(ts[-1].text), "replacement": marker + shown}]}

    def simple_indexes(self, e) -> bool:
        """Whether every index of an element read is a literal or a binding's name, as a marked place needs (X-1380)."""
        for pf in find_all(e, "postfix"):
            k = children(pf)
            if k and isinstance(k[0], Token) and k[0].text == "[":
                ts = tokens(find(pf, "expr"))
                if not (len(ts) == 1 and ts[0].kind in ("INT", "LOWER")):
                    return False
        return True

    def written_place(self, e) -> str:
        """An element read (`ts[i + 1].name`, `pairs[i].0`) as a marked place spells it: its source text, a tuple's
        element `.0` written `[0]` (7.2; D-1593, D-2545)."""
        return self.written_tokens(tokens(e))

    @staticmethod
    def written_tokens(ts: List[Token]) -> str:
        """Tokens of an element read as a marked place spells them (`written_place`; fortis-types `written_tokens`)."""
        out, end, k = "", None, 0
        while k < len(ts):
            t = ts[k]
            if end is not None:
                out += " " * max(t.col - end, 0)
            if t.text == "." and k + 1 < len(ts) and ts[k + 1].kind == "INT":
                out += "[" + ts[k + 1].text + "]"
                end = ts[k + 1].col + len(ts[k + 1].text)
                k += 2
                continue
            out += t.text
            end = t.col + len(t.text)
            k += 1
        return out

    def assoc_const_path(self, e) -> Optional[str]:
        """`Type.name` naming an associated constant is an immutable place, as a module constant's name is (7.2, 9.3;
        X-1333): its path is the read as written (`Box.h`, `boxes.Box.h`), so a write through it, an `editable` receiver
        or loan and a transfer without a marker are E-OWN-001 as for `h` (fortis-types `assoc_const_path`). None for any
        other primary."""
        kids = children(e)
        if len(kids) != 3 or name(kids[0]) != "typeRef" or name(kids[2]) != "memberName":
            return None
        tr = kids[0]
        if find(tr, "typeArgs") is not None or find(tr, "refinement") is not None:
            return None
        rts = direct_tokens(tr)
        if rts[0].kind == "LOWER":
            d = self.table.get(rts[0].text + "." + rts[-1].text) if len(rts) == 3 else None
        else:
            d = None if rts[0].text in self.tparams_in_scope else self.table.get(rts[0].text)
        m = tokens(kids[2])[0].text
        if d is None or d.kind not in ("class", "enum") or m not in d.constants:
            return None
        return ".".join(t.text for t in rts if t.text != ".") + "." + m

    @staticmethod
    def is_const_path(path: Optional[str]) -> bool:
        """Whether a place path is rooted in an associated constant (`Box.h`, `boxes.Box.h.n`), which no marker can be
        written on: a marker takes a place rooted in a binding or `self` (7.2; X-1333)."""
        return path is not None and any(s[:1].isupper() for s in path.split(".")[:-1])

    def interval_of(self, t: Type) -> Optional[iv.Interval]:
        return int_bounds(strip(t))

    def fact_type(self, path: Optional[str], t: Type) -> Type:
        """A place's type sharpened by the current facts."""
        if path is None:
            return t
        s = strip(t)
        for _ in range(self.facts.present.get(path, 0)):
            if isinstance(s, OptionalT):
                t = s.inner
                s = strip(t)
        if path in self.facts.ints and self.interval_of(s) is not None:
            lo, hi = self.facts.ints[path]
            base = s.base if isinstance(s, Refined) else s
            if self.sharpened is not None:
                self.sharpened.setdefault(path, t)   # the place's type before the facts (P0, X-1402)
            return Refined(base, lo, hi)
        return t

    def is_int(self, t: Type) -> bool:
        return self.interval_of(t) is not None

    def ref(self, code, msg, tok, status, required="", proved="", widening=""):
        self.rec(code, msg, "LANG-06-02", tok, {"required_range": required, "proved_interval": proved, "widening_point": widening})
        self.records[-1]["status"] = status

    def show_iv(self, i: Optional[iv.Interval]) -> str:
        return "?" if i is None else f"[{i[0]}, {i[1]}]"

    def set_fact(self, path: Optional[str], t: Type, node=None):
        """After `let`/assignment: the place has the interval of the assigned expression (or presence), and the first
        cut's interval of `node`, the expression, where it is narrower (X-1402; D-2610)."""
        if path is None:
            return
        self.facts.invalidate(path)
        i = self.interval_of(t)
        if i is not None:
            self.facts.ints[path] = i
            if node is not None:
                self.facts.refine(path, self.fine_of(node, t))
        s = strip(t)
        if isinstance(s, Named) and s.name != "Never" and not isinstance(s, OptionalT):
            pass
        if "[" not in path:
            self.part_facts(path, s)

    def with_part_facts(self, path: Optional[str], t: Type) -> Type:
        """`t`, the type of the place `path`, with each integer part narrowed to the interval its place's fact gives
        (`p.[0]`, `r.n`): what a binding that copies the value or takes it apart knows of its parts (6.3; D-2570).
        fortis-types' `with_part_facts`."""
        if path is None or "[" in path:
            return t                                # a list's element: no part of it is a place with facts
        def parts(path: str, t: Type) -> Type:
            s = strip(t)
            if isinstance(s, TupleT):
                return TupleT(tuple(parts(f"{path}.[{k}]", x) for k, x in enumerate(s.items)))
            if isinstance(s, RecordT):
                return RecordT(tuple((k, parts(f"{path}.{k}", x)) for k, x in s.fields))
            return self.fact_type(path, t) if path in self.facts.ints else t
        return parts(path, t)

    def part_facts(self, path: str, t: Type):
        """The interval of each integer part of a tuple or record value assigned to a place is a fact of that part's
        place (`p.[0]`, `r.n`), as an integer place's is (6.3): `let r = { n: 1 }` binds a `{ n: Int }` whose `r.n` is
        1 until the place is written (D-2570). fortis-types' `part_facts`."""
        parts = [(f"{path}.[{k}]", x) for k, x in enumerate(t.items)] if isinstance(t, TupleT) else \
            [(f"{path}.{k}", x) for k, x in t.fields] if isinstance(t, RecordT) else []
        for sub, x in parts:
            x = strip(x)
            if isinstance(x, Refined) and x.kind in ("exact", "range"):
                i = self.interval_of(x)
                if i is not None:
                    self.facts.ints[sub] = i
            self.part_facts(sub, x)

    def assigned_places(self, block) -> Set[str]:
        """Places assigned or exclusively accessed anywhere in a loop body (widened at the header, 6.3)."""
        return {o for o in self.writes_in(block) if o}

    def writes_in(self, node) -> List[str]:
        """Every place the node assigns or loans exclusively, in order and with repeats. A lambda body is a separate
        activation and is not entered: the lambda writes outside itself only through its `editable` captures, which count
        as writes where it is made; a marked use of a closure binding counts its `editable` captures as written there; an
        interpolation hole is an expression evaluated where its string is (3.6), so its writes count there."""
        out: List[str] = []
        for c in children(node):
            out += self.writes_of(c)
        return out

    def writes_of(self, c) -> List[str]:
        """The writes of one child: the node itself (see `writes_in`), then what it contains."""
        out: List[str] = []
        if isinstance(c, Token):
            if c.kind == "STR" and "${" in c.text:
                for src in hole_sources(c):
                    try:
                        et = self.dc.lib.rec.parse(lexer_mod.lex(src), "expr")
                    except Exception:  # noqa: BLE001
                        continue
                    out += self.writes_of(et)
            return out
        n = name(c)
        if n == "lambda":
            cl = find(c, "captureList")
            for cap in (find_all(cl, "capture") if cl is not None else []):
                pl = find(cap, "place")
                if pl is not None and tokens(cap)[0].text == "editable":
                    out.append(self.path_of_place(pl))
            return out
        if n == "assignStmt":
            out.append(self.path_of_place(find(c, "place")))
        elif n == "markerExpr":
            path = self.marked_path(c)
            if tokens(c)[0].text == "editable":
                out.append(path)
            for cp, cm in self.closures.get(root_of(path), {}).get("captures", []):
                if cm == "editable":
                    out.append(cp)
        return out + self.writes_in(c)

    def marked_path(self, m) -> str:
        """The place a marker loans: in `editable p.m(...)` the greedy place took the method name, so the loaned place is
        the receiver `p` (D-71: `editable xs.pop()` loans `xs`, not a place `xs.pop`)."""
        pl = find(m, "place")
        kids = children(m)
        members = [k for k in children(pl) if name(k) == "memberName"]
        if len(kids) > 2 and isinstance(kids[2], Token) and kids[2].text == "(" and members:
            return ".".join([direct_tokens(pl)[0].text] + [tokens(k)[0].text for k in members[:-1]])
        return self.path_of_place(pl)

    def move_markers(self, node) -> List[Tuple[str, Token]]:
        """Every `move` marker the node contains, in source order: the moved place and the marker's token. A lambda body
        is a separate activation and is not entered; an interpolation hole is an expression evaluated where its string
        is (3.6), so its markers count there; `match move p` moves `p` as a marker does (9.8). Bindings an arm's
        pattern makes are fresh on every evaluation, so moves of them do not count (the `skip` names)."""
        out: List[Tuple[str, Token]] = []
        for c in children(node):
            self.move_markers_of(c, out, set())
        return out

    def move_markers_of(self, c, out: List[Tuple[str, Token]], skip: Set[str]):
        if isinstance(c, Token):
            if c.kind == "STR" and "${" in c.text:
                for src in hole_sources(c):
                    try:
                        et = self.dc.lib.rec.parse(lexer_mod.lex(src), "expr")
                    except Exception:  # noqa: BLE001
                        continue
                    self.move_markers_of(et, out, skip)
            return
        n = name(c)
        if n == "lambda":
            return
        if n == "markerExpr" and tokens(c) and tokens(c)[0].text == "move":
            p = self.marked_path(c)
            if root_of(p) not in skip:
                out.append((p, tokens(c)[0]))
            return
        if n == "matchExpr":
            kids = children(c)
            mv = next((k for k in kids if isinstance(k, Token) and k.text == "move"), None)
            if mv is not None:
                scrut = next((k for k in kids if not isinstance(k, Token) and name(k) in ("expr", "place")), None)
                if scrut is not None:
                    p = self.path_of_place(scrut) if name(scrut) == "place" else self.path_of_expr(scrut)
                    if p is not None and root_of(p) not in skip:
                        out.append((p, mv))
            inner = set(skip)
            for arm in [k for k in kids if not isinstance(k, Token) and name(k) == "matchArm"]:
                for pat in [k for k in children(arm) if name(k) == "pattern"]:
                    inner.update(t.text for t in tokens(pat) if t.kind == "LOWER")
            for k in kids:
                self.move_markers_of(k, out, inner)
            return
        for k in children(c):
            self.move_markers_of(k, out, skip)

    def deferred_effects(self, facts: Facts, blk):
        """A deferred body's effect on the facts where it runs (D-75): every place it assigns or loans exclusively loses
        its facts, except that a place written once in the body, by a top-level `place = <integer literal>` (or its
        negation) with no other write to it, a prefix of it or a field of it, holds the literal afterwards (the body has no
        exits, E-DEF-001)."""
        writes = [w for w in self.writes_in(blk) if w]
        for p in sorted(set(writes)):
            facts.invalidate(p)
        for st in [c for c in children(blk) if name(c) == "statement"]:
            inner = children(st)[0]
            if name(inner) != "assignStmt":
                continue
            ts = direct_tokens(inner)
            e = find(inner, "expr")
            path = self.path_of_place(find(inner, "place"))
            ets = tokens(e) if e is not None else []
            # the literal holds only if this is the body's one write to the place, a prefix of it or a field of it
            if not path or sum(1 for q in writes if iv.overlaps(q, path)) != 1 or not any(t.text == "=" for t in ts):
                continue
            lit = ets[1:] if len(ets) == 2 and ets[0].text == "-" else ets
            if len(lit) == 1 and lit[0].kind == "INT":
                i = self.interval_of(literal_type(lit[0]))
                if i is not None and lit is not ets:
                    i = iv.arith("-", (0, 0), i)
                if i is not None:
                    facts.ints[path] = i

    def cleanup_state(self, depth: int) -> Facts:
        """The state at an exit that leaves every block deeper than `depth`: their pending deferred bodies run (D-75)."""
        s = self.facts.copy()
        for d, blk in reversed(self.defer_bodies):
            if d > depth:
                self.deferred_effects(s, blk)
        return s

    def condition_states(self, cond, env: Env) -> Tuple[Facts, Facts, bool]:
        """Type a condition and return (true state, false state, exact): the condition's effects are applied once, from
        the state before it, and both states carry them (D-73)."""
        pre = self.facts.copy()
        self.condition(cond, env)
        self.facts = pre
        return self.narrow(cond, env)

    def narrow(self, cond, env: Env) -> Tuple[Facts, Facts, bool]:
        """(facts when true, facts when false, whether the false side is the exact negation)."""
        base = self.facts
        n = name(cond)
        kids = children(cond)
        if n in ("constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr",
                 "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "postfixExpr", "exprStmt") and len(kids) == 1:
            return self.narrow(kids[0], env)
        if n == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
            return self.narrow(kids[1], env)
        if n == "orExpr" and len(kids) > 1:
            return self.or_states(cond, base, env)
        if n == "andExpr" and len(kids) > 1:
            # each conjunct is narrowed in the state where the earlier ones held, with its own effects; the expression is
            # false when some conjunct is false, so the false state joins each conjunct's false state (D-73)
            t = base.copy()
            falses = []
            for k in kids[::2]:
                self.facts = t
                t, f, _ = self.narrow(k, env)
                falses.append(f)
            self.facts = base
            return t, (base.copy() if iv.fault("and-restore") else Facts.join_all(falses)), False
        if n in ("equalityExpr", "relationalExpr") and len(kids) == 3:
            op = kids[1].text
            lp, rp = self.path_of_expr(kids[0]), self.path_of_expr(kids[2])
            before = len(self.records)
            lt = self.infer(kids[0], env)
            mark = len(iv.LOG)
            rt = self.infer(kids[2], env, expected=self.enum_operand(lt))   # `s == Error` (9.7, X-345)
            # the operands are typed again for the narrowing; their diagnostics were reported when the condition was
            # typed, so a second `move d` here is not a second move to report (D-448)
            del self.records[before:]
            # D-74, D-77: the left operand's value was read before the right operand ran; if the right operand discarded the
            # left place's facts (a write, an editable loan), the comparison says nothing about the place's current value
            if lp is not None and any(iv.overlaps(q, lp) for q in iv.LOG[mark:]) and not iv.fault("version-ignored"):
                lp = None
            cur = self.facts                       # the state after both operands' effects
            # null tests (6.8)
            if n == "equalityExpr":
                for p, t in ((lp, strip(lt)), (rp, strip(rt))):
                    other = rt if p == lp else lt
                    if p is not None and isinstance(t, OptionalT) and strip(other) == OptionalT(NEVER):
                        if self.or_depth:
                            return cur.copy(), cur.copy(), False    # a null test inside `||` narrows nothing (6.8; X-1402)
                        yes, no = cur.copy(), cur.copy()
                        (no if op == "==" else yes).present[p] = cur.present.get(p, 0) + 1
                        return yes, no, True
            # length facts (6.7): i < p.count(); the else branch of `i >= p.count()` gives `i < p`, and the else branch of
            # `i > p.count()` gives only `i <= p`, which does not permit indexing (D-70)
            if n == "relationalExpr" and rp is None and self.is_int(lt):
                # a literal index has the fact under its value's key, `#2` for `2 < xs.count()`, so an index place
                # (whose index is a literal, 7.2) is proved as a variable index is (D-1674)
                lit = int_bounds(strip(lt)) if lp is None else None
                key = lp if lp is not None else (f"#{lit[0]}" if lit is not None and lit[0] == lit[1] and lit[0] >= 0 else None)
                cp = self.count_receiver(kids[2]) if key is not None else None
                if cp is not None:
                    yes, no = cur.copy(), cur.copy()
                    if op == "<":
                        yes.add_below(key, cp)
                    elif op == ">=" or (op == ">" and iv.fault("greater-else")):
                        no.add_below(key, cp)
                    self.length_interval(op, lp, self.fine_of(kids[0], lt) if lp is not None else None, self.fine_of(kids[2], rt), yes, no)
                    # an `Array[T, N]` always has N elements, so the fact is also `i < N`, kept under the index's own
                    # `.#below` key: no loan or write of the array discards it, a write of the index does, and it proves
                    # an index without narrowing the index's interval (D-1891). A later test against a longer array keeps
                    # the tighter bound still in force: the least N stands (D-2014)
                    n = self.array_count(kids[2])
                    if n is not None and lp is not None and op in ("<", ">="):
                        side = yes if op == "<" else no
                        held = side.ints.get(below_key(lp))
                        side.ints[below_key(lp)] = (n, n) if held is None or n < held[1] else held
                    return yes, no, True
            li, ri = self.interval_of(lt), self.interval_of(rt)
            if li is None or ri is None:
                nts = self.newtype_narrowing(kids[0], kids[2], lt, rt)     # an arithmetic newtype's places (6.9, X-1404)
                if nts is None:
                    return cur.copy(), cur.copy(), False
                li, ri = nts
            yes, no = cur.copy(), cur.copy()
            nop = iv.NEGATE[op]
            # the first cut's intervals of the two sides narrow its facts as v1.0's narrow v1.0's (X-1402); an arithmetic
            # newtype's place has none of its own, so its v1.0 interval stands (fortis-types' `unwrap_or`)
            fl, fr = self.fine_of(kids[0], lt) or li, self.fine_of(kids[2], rt) or ri
            if lp is not None:
                a = iv.narrow(op, li, ri)
                b = iv.narrow(nop, li, ri)
                if a is not None: yes.ints[lp] = a
                if b is not None: no.ints[lp] = b
                yes.refine(lp, iv.narrow(op, fl, fr))
                no.refine(lp, iv.narrow(nop, fl, fr))
            if rp is not None:
                fop = iv.FLIP[op]
                a = iv.narrow(fop, ri, li)
                b = iv.narrow(iv.NEGATE[fop], ri, li)
                if a is not None: yes.ints[rp] = a
                if b is not None: no.ints[rp] = b
                yes.refine(rp, iv.narrow(fop, fr, fl))
                no.refine(rp, iv.narrow(iv.NEGATE[fop], fr, fl))
            return yes, no, (lp is not None or rp is not None)
        # no narrowing form: the condition still runs, so both branches see its effects (D-73: `c.v == 1 && reset(editable
        # c)` must not keep `c.v == 1`); its diagnostics were reported when the condition was typed
        entry = self.facts.copy()
        before = len(self.records)
        self.infer(cond, env)
        del self.records[before:]
        cur = self.facts
        self.facts = entry
        return cur.copy(), cur.copy(), False

    def length_interval(self, op: str, lp: Optional[str], li: Optional[iv.Interval], ri: Optional[iv.Interval], yes: Facts, no: Facts) -> None:
        """R5-i (6.3; X-1402): a comparison with a length narrows the place on its other side by the length's interval,
        as one with any integer expression does, beside the length fact: `i < xs.count()` gives `i <= LEN_MAX - 1`. A
        place a later operand changed (D-74) is not narrowed: the caller passes None for it. `li` and `ri` are the
        first cut's intervals of the two sides, and the narrowing is the first cut's (`Facts.fine`), never v1.0's."""
        if lp is None or li is None or ri is None:
            return
        strict = "<" if iv.fault("le-strict") else "<="
        yes.refine(lp, iv.narrow(strict if op == "<=" else op, li, ri))
        no.refine(lp, iv.narrow(iv.NEGATE[op], li, ri))

    def fine_of(self, node, t: Type) -> Optional[iv.Interval]:
        """The first cut's interval of the expression `node` of type `t` (X-1402; D-2610): its own where recorded (an
        arithmetic result, `fine_iv`), a place's first-cut fact, or a prelude length call's [0, LEN_MAX], always within
        the type's interval; else the type's. Types keep v1.0's intervals, so what is stored or inferred from a value is
        what v1.0 inferred, and these decide only the proofs the value meets. fortisc's `fine_of` gives the same."""
        base = self.interval_of(t)
        if base is None or node is None:
            return base
        f = self.fine_lookup(node)
        if f is None:
            return base
        return iv.meet(f, base) or base

    def fine_lookup(self, node) -> Optional[iv.Interval]:
        """The first cut's interval recorded for `node`, through parentheses and the grammar's single-child rules: an
        arithmetic result's, a place's fact, or a prelude length call's; None when there is none."""
        n = node
        while not isinstance(n, Token):
            if id(n) in self.fine_iv:
                return self.fine_iv[id(n)]
            path = self.path_of_expr(n)
            if path is not None:
                return self.facts.fine_at(path)
            kids = children(n)
            if name(n) == "postfixExpr" and len(kids) > 1 and not isinstance(kids[-1], Token):
                mc = find(kids[-1], "methodCall")
                mn = find(mc, "memberName") if mc is not None else None
                return self.length_calls.get((tokens(mn)[0].line, tokens(mn)[0].col)) if mn is not None else None
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]
            elif len(kids) == 1:
                n = kids[0]
            else:
                return None
        return None

    def fine_type(self, node, t: Type) -> Type:
        """`t` narrowed to the first cut's interval of `node`, for a proof against a declared type only (X-1402): the
        refinement the value must meet (E-REF-001). It is never stored."""
        s = strip(t)
        i = self.interval_of(s)
        f = self.fine_of(node, t)
        if f is None or i is None or f == i or (isinstance(s, Refined) and s.kind not in ("range", "exact")):
            return t
        base = s.base if isinstance(s, Refined) else s
        return Refined(base, f[0], f[1]) if isinstance(base, Named) else t

    def overlay(self, plain: Facts, narrowed: Facts) -> Facts:
        """R12 (X-1402): v1.0's state `plain`, where a `||` narrows nothing, with the first cut's facts of `narrowed`,
        the same state narrowed by the disjuncts, and the length facts `narrowed` holds: no type is inferred from them
        (D-2610)."""
        out = plain.copy()
        for k in set(narrowed.ints) | set(narrowed.fine):
            out.refine(k, narrowed.fine_at(k))
        out.below = dict(narrowed.below)
        return out

    def or_states(self, cond, base: Facts, env: Env) -> Tuple[Facts, Facts, bool]:
        """R12 (6.3; X-1402): `a || b` checks `b` from the state where `a` is false; the expression is false when every
        disjunct is, so the false state is the last disjunct's false state, with every disjunct's effects; it is true
        when one disjunct is true after the earlier ones were false, so the true state joins those states, and neither
        disjunct alone narrows it. A null test inside narrows nothing (`or_depth`). The narrowing is the first cut's
        alone: both states keep v1.0's facts, where `||` narrowed nothing (`overlay`; D-2610)."""
        kids = children(cond)
        f = base.copy()
        trues, falses = [], []
        self.or_depth += 1
        try:
            for k in kids[::2]:
                self.facts = (trues[-1] if trues and iv.fault("or-true") else f).copy()
                t, f, _ = self.narrow(k, env)
                trues.append(t)
                falses.append(f)
        finally:
            self.or_depth -= 1
        if iv.fault("or-true"):
            yes, no = trues[-1], f
        else:
            yes, no = Facts.join_all(trues), (falses[0] if iv.fault("or-effects-lost") else f)
        # v1.0's state after the condition: its effects, with no narrowing
        self.facts = base.copy()
        before = len(self.records)
        self.infer(cond, env)
        del self.records[before:]
        plain, self.facts = self.facts, base
        return self.overlay(plain, yes), self.overlay(plain, no), False

    def array_count(self, e) -> Optional[int]:
        """N, when `e` is `a.count()` of an `Array[T, N]` the typer has already typed (D-1891)."""
        mc = find(e, "methodCall")
        if mc is None or self.count_receiver(e) is None:
            return None
        t = tokens(find(mc, "memberName"))[0]
        return self.array_counts.get((t.line, t.col))

    def count_receiver(self, e) -> Optional[str]:
        """The collection place of `p.count()`."""
        pe = find(e, "postfixExpr")
        if pe is None or len(tokens(e)) != len(tokens(pe)):
            return None
        kids = children(pe)
        if len(kids) < 2:
            return None
        last = kids[-1]
        mc = find(last, "methodCall")
        if mc is None or tokens(find(mc, "memberName"))[0].text != "count" or find(mc, "argList") is not None:
            return None
        prefix = kids[0] if len(kids) == 2 else None
        if prefix is None:
            root = self.path_of_expr(kids[0])
            if root is None:
                return None
            for pf in kids[1:-1]:
                k = children(pf)
                if k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and name(k[1]) == "memberName":
                    root += "." + tokens(k[1])[0].text
                else:
                    return None
            return root
        return self.path_of_expr(prefix)

    # ---- ownership (7.2–7.6, 5.7) ----------------------------------------------------------
    def own_err(self, code: str, msg: str, tok: Token, place: str, conflict: str, rule: str = "LANG-07-04", region: str = ""):
        # a tuple element's path `t.[0]` is shown as the place is written, `t[0]` (7.2; D-1593)
        msg, place = msg.replace(".[", "["), place.replace(".[", "[")
        self.rec(code, msg, rule, tok, {"place": place, "conflict": conflict, "spans": place, "loan_region": region})

    def is_bearing(self, t: Type) -> bool:
        """Ownership-bearing for the marker rules: a known type outside the trivial set (6.11) that is not
        itself a loan or a view (a loan is duplicated as a loan; X-95); literals and unknowns are not."""
        if isinstance(t, LoanT):
            return False
        s = base_type(strip(t))
        if isinstance(s, TypeParam):
            return True                 # a type parameter is never trivial: a loan of a `T` stays a loan (6.12, X-513; D-352)
        if not known(s) or is_strlit(s) or s == INTERP:
            return False
        if isinstance(s, Named) and not s.package and s.name in ("StringView", "BytesView", "ListView"):
            return False
        return not self.dc.is_trivial(s)

    def charge_drop(self, t: Type, tok: Token, seen=frozenset(), skip: Optional[str] = None):
        """Charge destruction of every owned part, stopping at loans and recursive shapes (X-757). `skip` names a field
        (or a tuple position) of the value itself that is not destroyed with it: the field a projection takes (D-937)."""
        if isinstance(t, LoanT):
            return
        s = strip(t)
        if isinstance(s, Named) and not futures.is_future(s) and s.deferred is not None:
            self.eff.imports(s.deferred.destroy, tok)
            for (tp, op), claims in s.deferred.destroy.terms.items(): self.eff.term(tp, op, claims)
            return
        if futures.is_future(s) or isinstance(s, FnT):
            summary = self.future_operation(s, 'destroy')
            self.eff.imports(summary, tok)
            for (parameter, operation), claims in summary.terms.items():
                self.eff.term(parameter, operation, claims)
            return
        if isinstance(s, OptionalT):
            self.charge_drop(s.inner, tok, seen)
            return
        if isinstance(s, TypeParam):
            self.eff.term(s.name, "cleanup")
            return
        if isinstance(s, DynamicT):
            # the class behind a `dynamic I` value is not known here: its cleanup is charged as a foreign one, which may
            # allocate, perform I/O, mutate and be nondeterministic (11.3; D-956). Its possible `block` is not charged
            # yet: it would refuse every `async` function that drops a dynamic value (X-862, D-970)
            self.eff.imports(Summary(authority_exclusions=set()), tok)
            for effect in ("alloc", "io", "mutate", "nondet"):
                self.eff.add_uncertain(effect, "proved", "possible", tok)
            return
        if isinstance(s, TupleT):
            for i, x in enumerate(s.items):
                if str(i) != skip:
                    self.charge_drop(x, tok, seen)
            return
        if isinstance(s, RecordT):
            for k, x in s.fields:
                if k != skip:
                    self.charge_drop(x, tok, seen)
            return
        if s in seen:
            return
        if isinstance(s, Named) and past_budget(s, seen):
            self.drop_overflows.append((s, "destroying"))
            self.report_drop_overflow(tok)
            return
        seen = seen | {s}
        if isinstance(s, Named) and self.dc.is_core_type(s) and s.name in ("List", "Array", "Set", "Map", "OrderedMap", "VariantMap", "FixedList", "FixedMap", "Shared", "Mutex", "Outcome"):
            # an ordered map destroys its keys and values; a variant map only its values (6.7, 6.9; X-1173, X-1174)
            for x in (s.args[1:] if s.name == "VariantMap" else s.args):
                self.charge_drop(x, tok, seen)
        cd = self.decl_of(s) if known(s) else None
        if cd is not None:
            if cd.module == "fortis.host" and cd.name == "File":
                self.eff.imports(fx.library_summary(cd.module, cd.name, "close", (), False, "editable self", ()), tok)
            if cd.has_cleanup:
                if cd.module == self.module:
                    summary = self.read_summary(f"cleanup {cd.name}")
                    needs_auth = self.eff.needs_auth
                    auth_paths = set(self.eff.auth_paths)
                    self.eff.imports(summary, tok)
                    if self.receiver_authorities(s):
                        self.eff.needs_auth = needs_auth
                        self.eff.auth_paths = auth_paths
                    self.instantiate_terms(summary, self.dc.type_substitution(cd, s), tok, seen=seen)
                else:
                    # A foreign cleanup has no public purity/allocation or authority exclusion claim.
                    self.eff.imports(Summary(authority_exclusions=set()), tok)
                    for effect in ("alloc", "io", "mutate", "nondet", "block"):
                        self.eff.add_uncertain(effect, "proved", "possible", tok)
            sub = self.dc.type_substitution(cd, s)
            parts = [ft for fname, (ft, _, _) in cd.fields.items() if fname != skip]
            parts += [ft for fields in cd.variants.values() for _, ft in fields]
            if cd.alias is not None:
                parts.append(cd.alias)
            for ft in parts:
                self.charge_drop(self.subst(ft, sub), tok, seen)

    def report_drop_overflow(self, tok: Optional[Token]):
        """A type that holds itself at an ever larger type argument (`Chain[T]` holding `Chain[List[T]]`) has no last
        instantiation, so what destroying one runs cannot be known: E-LIM-001, naming the budget, where a function owns
        one, rather than an analysis without end (6.10, X-134; D-2562). fortis-types' `report_drop_overflow`."""
        hits, self.drop_overflows = self.drop_overflows, []
        if tok is None:
            return
        for s, doing in hits:
            self.rec("E-LIM-001", f"`{s.name}` holds itself at an ever larger type argument, so it has no last instantiation, and {doing} a value of it follows them past the budget of {DROP_BUDGET}: hold the growing part behind a type that does not grow",
                     "PROG-SEC-01", tok, {"budget": str(DROP_BUDGET), "operation": f"{doing} a {s.name}"})

    def charge_fresh(self, t: Type, tok: Token):
        """A fresh value (not a place) that a destructuring `let`, a `match` or a `for` takes apart or walks is destroyed
        by the function, what its bindings own included, as a place's drop is charged (7.9, 11.3; D-393, D-879, D-880)."""
        if not isinstance(t, LoanT):
            self.charge_drop(t, tok)

    def fresh_value(self, e) -> bool:
        """Whether `e` makes a value of the statement's own: not a place (a binding, `self`, a member path, a marked
        place) and not a postfix chain that ends at a place or a loan (D-937)."""
        core = self.core_expr(e)
        if core is None or isinstance(core, Token):
            return False
        f = self.chain_fresh.get(id(core))
        return f if f is not None else self.path_of_expr(core) is None

    def cold_future(self, node, s: Type) -> bool:
        """A never-polled future that may be dropped (12.3): its call is not marked `editable` or `move`, and took no
        linear value `owned`; the call is the one written outside the expression's argument lists (D-978). It comes
        straight from a direct call of an async function, method or function value: every call written outside the
        argument lists and lambdas is async and owns nothing linear. A future that a non-async function, a generic
        call or a lambda returns may own whatever its maker took, which the caller cannot see, so it is never cold
        (X-877; D-987)."""
        if not (isinstance(s, Named) and s.name == "Future") or [m for m in find_all(node, "markerExpr") if tokens(m)[0].text in ("editable", "move")]:
            return False
        inner = {(t.line, t.col) for a in find_all(node, "argList") + find_all(node, "lambda") for t in tokens(a)}
        calls = [k for k in ((t.line, t.col) for t in tokens(node)) if k not in inner and k in self.call_sites]
        return bool(calls) and all(self.call_sites[k] and k not in self.linear_futures for k in calls)

    def note_temporary(self, node, t: Type, core=None):
        """R28 (X-862): a value an expression makes is a statement temporary from here until it is handed to an owner
        (a binding, an `owned` parameter, a field, an item, a return, a `give`): one whose destruction runs code or that
        is linear is registered, so the statement's end and every exit that leaves the statement destroy it (7.9, 11.3).
        `core`: `core_expr(node)` when the caller has it (D-2238)."""
        if node is None or isinstance(node, Token) or isinstance(t, LoanT):
            return
        if core is None:
            core = self.core_expr(node)
        if core is None or isinstance(core, Token) or name(core) in ("block", "argList", "place", "lambda"):
            return
        if any(x[4] is core for x in self.in_flight):
            return
        s = strip(t)
        linear = self.is_linear(t)
        runs = linear or (known(s) and s not in (VOID, NEVER) and self.drop_runs_code(t))
        if self.drop_overflows:
            # the site is looked up only for a type past the budget: a site costs a flattening (D-2236, D-2562)
            self.report_drop_overflow(tokens(core)[0] if tokens(core) else None)
        if not runs:
            return
        if not self.fresh_value(core):
            return
        # a never-polled future is the one linear value that may be dropped (12.3), as `discard` allows
        cold = self.cold_future(core, s)
        self.in_flight.append((t, (tree_mod.first_tokens(core, 1) or tokens(core))[0], self.depth, linear and not cold, core, self.stmt_tag))

    def hand_on(self, e):
        """The value of `e` is handed to an owner, or consumed: it is no longer a statement temporary (R28)."""
        if e is None or isinstance(e, Token):
            return
        core = self.core_expr(e)
        if any(x[4] is core for x in self.in_flight):
            self.in_flight = [x for x in self.in_flight if x[4] is not core]

    def hand_later(self, e):
        """An operand a call, constructor, tuple or record takes: a temporary until that value is made, so an exit in a
        later operand still destroys it (D-881, D-933, D-934, D-935)."""
        if e is not None and not isinstance(e, Token):
            self.handing.append(self.core_expr(e))

    def hand_over(self, mark: int):
        """The call, constructor, tuple or record is made: it takes the operands handed to it since `mark`."""
        keys = {id(c) for c in self.handing[mark:]}
        del self.handing[mark:]
        if keys:
            self.in_flight = [x for x in self.in_flight if id(x[4]) not in keys]

    def begin_statement(self) -> int:
        saved = self.stmt_tag
        self.stmt_serial += 1
        self.stmt_tag = self.stmt_serial
        self.stmt_records[self.stmt_tag] = len(self.records)
        return saved

    def typing_failed(self, tag: int) -> bool:
        """The statement already has a type error: a linear temporary in it is not reported lost as well (a cascade)."""
        start = self.stmt_records.get(tag)
        return start is not None and any(r["code"].startswith(("E-TYP", "E-ERR")) for r in self.records[start:])

    def end_statement(self, saved: int):
        """The statement ends: each temporary it still holds is destroyed, its drop charged, and a linear one is lost
        without a consumer, E-OBL-001 as for a binding dropped unconsumed (7.9, 10.1, 11.3; R28, X-862)."""
        tag = self.stmt_tag
        self.stmt_tag = saved
        ending = [x for x in self.in_flight if x[5] == tag]
        if not ending:
            return
        self.in_flight = [x for x in self.in_flight if x[5] != tag]
        for t, tok, _d, linear, _core, _tag in ending:
            self.charge_drop(t, tok)
            if linear and (tok.line, tok.col) not in self.temps_reported and not self.typing_failed(tag):
                self.temps_reported.add((tok.line, tok.col))
                self.obl_err("E-OBL-001", f"the linear value {strip(t).show()} made at {tok.line}:{tok.col} is not handed to an owner, so it is destroyed at the end of its statement without being consumed: bind it and consume it (or fail, or recover, catch, match) (7.9, 10.1)", tok, f"{tok.line}:{tok.col}", "statement temporary")

    def leave_flight(self, tok: Token, what: str, env: Env, depth: int = -1, unwind: bool = False):
        """An exit destroys every statement temporary deeper than `depth` (all of them for a return or an unwind): its drop
        is charged, and a linear one has no consumer: E-OBL-005 at an unwind unless it is Abandonable, E-OBL-001 at a
        `return`, `break` or `continue`, as for a bound one (5.3, 10.1, 12.4; D-933, D-935)."""
        for t, tok1, d, linear, _core, tag in self.in_flight:
            if d <= depth:
                continue
            self.charge_drop(t, tok1)
            if not linear or self.typing_failed(tag):
                continue
            s = strip(t)
            if unwind and known(s) and self.dc.implements(s, "Abandonable"):
                continue
            if not unwind and (tok1.line, tok1.col) in self.temps_reported:
                continue                                   # its loss is reported already, once (X-862)
            self.temps_reported.add((tok1.line, tok1.col))
            if unwind:
                self.obl_err("E-OBL-005", f"the linear operand {s.show()} at {tok1.line}:{tok1.col} is evaluated and not yet handed on at `{what}`, which may unwind the function, and its type is not Abandonable: bind it and consume it, or evaluate the `{what}` first (12.4)", tok, f"{tok1.line}:{tok1.col}", "operand in flight", "LANG-06-09")
            else:
                self.obl_err("E-OBL-001", f"the linear operand {s.show()} at {tok1.line}:{tok1.col} is evaluated and not yet handed on at this `{what}`, which drops it without consuming it: bind it and consume it before the `{what}` (10.1)", tok, f"{tok1.line}:{tok1.col}", "operand in flight")

    @staticmethod
    def lent(t: Type) -> Optional[Type]:
        """What a loan lends, as the owned value a copy of it is: `alias T` gives `T` and `(alias T)?` gives `T?`; None
        for a type that is not a loan."""
        if isinstance(t, LoanT):
            return t.inner
        if isinstance(t, OptionalT):
            inner = Typer.lent(t.inner)
            return OptionalT(inner) if inner is not None else None
        if isinstance(t, TupleT):
            items = [Typer.lent(x) for x in t.items]
            return TupleT(tuple(x if l is None else l for x, l in zip(t.items, items))) if any(l is not None for l in items) else None
        if isinstance(t, RecordT):
            fs = [(k, Typer.lent(x)) for k, x in t.fields]
            return RecordT(tuple((k, x if l is None else l) for (k, x), (_, l) in zip(t.fields, fs))) if any(l is not None for _, l in fs) else None
        return None

    def lent_operand(self, node, env: Env) -> Optional[str]:
        """The origin of a `??` operand that is a place read through a loan, written bare: a read or `editable`
        parameter, an `alias` capture, a binding that holds a loan, or `self` in a method that borrows it."""
        path = self.path_of_expr(node)
        if path is None or find(node, "markerExpr") is not None:
            return None
        root = root_of(path)
        kind = self.binding_kind(path, env)
        if kind in ("param", "editable", "capture-alias") or root in self.own.holders:
            return root
        if root == "self" and kind == "self" and self.self_mode in ("self", "editable self"):
            return root
        return None

    def coalesce_result(self, inner: Type, right: Type, left_node, right_node, env: Env) -> Type:
        """The type of `a ?? b`: `a`'s present type, and a loan of it when the result can be a loan (D-341): `a`
        lends, the fallback is a loan (a nested lent `??`, at any depth), or either operand is a place read through
        a loan. An owned value is then made from it only by `copy`, wherever it meets an owned expectation."""
        inner = self.with_closure(inner, right)
        if isinstance(inner, LoanT) or not self.is_bearing(inner):
            return inner
        if isinstance(right, LoanT):
            return LoanT(inner, right.mode, right.origin)
        origin = self.lent_operand(left_node, env) or self.lent_operand(right_node, env)
        return LoanT(inner, "alias", origin) if origin is not None else inner

    def owns_value(self, e, t: Type, env: Env) -> bool:
        """Whether `e`, of type `t`, is a bearing value of its own where it stands: not a loan, nor a place read through
        one (a fresh value, `move p`, `copy p`, a bare owned place). The part of a `??`, a tuple, an `if` or a `match`
        that makes its binding own something beside the loans it holds (7.9; D-366, D-369)."""
        return self.is_bearing(t) and self.lent(t) is None and self.lent_operand(e, env) is None

    def builds_aggregate(self, e) -> bool:
        """Whether `e` is a tuple or record literal, looking through the wrappers of one expression and parentheses: a
        value the function builds, which a binding then holds as its own (7.6; D-2979)."""
        n = e
        while n is not None and not isinstance(n, Token):
            if name(n) in ("tupleLit", "recordLit"):
                return True
            kids = children(n)
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]
            elif len(kids) == 1 and not isinstance(kids[0], Token):
                n = kids[0]
            else:
                return False
        return False

    def has_owned_part(self, e) -> bool:
        """Whether the value of `e` owns a bearing part beside a loan it holds (`owned_parts`), looking through the
        wrappers of one expression and parentheses."""
        n = e
        while n is not None and not isinstance(n, Token):
            if id(n) in self.owned_parts:
                return True
            kids = children(n)
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]
            elif len(kids) == 1 and not isinstance(kids[0], Token):
                n = kids[0]
            else:
                return False
        return False

    def borrows_value(self, t: Type) -> bool:
        if isinstance(t, (LoanT, OptionalT)):
            return (self.is_bearing(t.inner) or self.borrows_value(t.inner)) if isinstance(t, LoanT) else self.borrows_value(t.inner)
        if isinstance(t, TupleT):
            return any(self.borrows_value(x) for x in t.items)
        if isinstance(t, RecordT):
            return any(self.borrows_value(x) for _, x in t.fields)
        if isinstance(t, Named) and not t.package and t.name in ("Outcome", "Future", "Task") and t.args:
            return self.borrows_value(t.args[0]) or t.name in ("Future", "Task")
        return self.loan_carrying_or_cursor(t) or isinstance(t, FnT) and bool(t.origin)

    def temporary_given(self, node, word: str) -> bool:
        for c in children(node):
            if isinstance(c, Token):
                continue
            if name(c) == "statement" and direct_tokens(c) and direct_tokens(c)[0].text == word:
                if self.temporary_value(find(c, "expr")):
                    return True
            elif name(c) not in ("lambda", "ifExpr", "matchExpr", "outcomeExpr") and self.temporary_given(c, word):
                return True
        return False

    def temporary_value(self, e, t: Optional[Type] = None, core=None) -> bool:
        """Whether the expression may supply an owned temporary, rather than static storage or a named place.
        Branches are checked before their joined type: a loan type can conceal an owned fallback (7.9; D-562).
        `core`: `core_expr(e)` when the caller has it (D-2238)."""
        if e is None:
            return False
        n = core if core is not None else self.core_expr(e)
        if id(n) in self.temporary_values:
            return True
        nm, kids = name(n), children(n)
        if nm == "coalesceExpr" and len(kids) == 3:
            return self.temporary_value(kids[0]) or self.temporary_value(kids[2])
        if nm == "outcomeExpr" and len(kids) > 1:
            words = [k.text for k in kids if isinstance(k, Token)]
            return self.temporary_value(kids[0]) or ("recover" in words and self.temporary_value(kids[-1])) or ("catch" in words and self.temporary_given(tree_mod.child(n, "block"), "recover"))
        if nm == "ifExpr":
            return any(self.temporary_given(c, "give") if name(c) == "block" else self.temporary_value(c)
                       for c in kids if not isinstance(c, Token) and name(c) != "expr")
        if nm == "matchExpr":
            return any(self.temporary_given(c, "give") if name(c) == "block" else self.temporary_value(c)
                       for arm in kids if name(arm) == "matchArm" for c in children(arm) if name(c) in ("expr", "block"))
        if nm == "primaryExpr" and len(kids) == 4 and isinstance(kids[0], Token) and kids[0].text == "present":
            return self.temporary_value(kids[2])
        ts = tree_mod.first_tokens(n, 2)      # the first token and whether there is a second (D-2236)
        if self.path_of_expr(n) is not None and not (nm == "markerExpr" and ts and ts[0].text in ("move", "copy")):
            return False
        if len(ts) == 1 and ts[0].kind in ("STR", "RAW", "BYTES") and not hole_sources(ts[0]):
            return False
        return t is not None and (self.is_bearing(t) or t == INTERP) and not self.borrows_value(t)

    def check_temporary_borrows(self, e=None):
        span = tokens(e) if e is not None else []
        for tok in self.temporary_borrows:
            if span and not (span[0].line, span[0].col) <= (tok.line, tok.col) <= (span[-1].line, span[-1].col):
                continue
            self.own_err("E-OWN-051", f"the result of `{tok.text}` borrows from a possible owned temporary that ends with the statement: bind the receiver first (`let v = …`) and call `{tok.text}` on it (7.6, 7.9)",
                         tok, tok.text, "loan of a temporary receiver", "LANG-07-06")

    def core_expr(self, e):
        """The core of `e`, seen through the wrappers of one expression and parentheses (D-447): `(move d)` is marked
        exactly as `move d`, since parentheses group an expression and change nothing else (5.6)."""
        n = e
        while n is not None and not isinstance(n, Token):
            kids = children(n)
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(" and not isinstance(kids[1], Token):
                n = kids[1]
            elif len(kids) == 1 and not isinstance(kids[0], Token):
                n = kids[0]
            else:
                return n
        return n

    def coalesced_place(self, e) -> Optional[str]:
        """The bare owned place `p` of a `p ?? v` whose result `e` is, through the wrappers of one expression, parentheses
        and `present(…)`; None otherwise. Where `e` is given to a position that takes ownership, `p` needs the marker
        `let x = p` would (7.5; D-357)."""
        n = e
        while n is not None and not isinstance(n, Token):
            if id(n) in self.coalesced_places:
                return self.coalesced_places[id(n)]
            kids = children(n)
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]
            elif name(n) == "primaryExpr" and len(kids) == 4 and isinstance(kids[0], Token) and kids[0].text == "present":
                n = kids[2]
            elif len(kids) == 1 and not isinstance(kids[0], Token):
                n = kids[0]
            else:
                return None
        return None

    def coalesced_marker(self, e, t: Type, what: str):
        """E-OWN-001 where a `p ?? v` whose value may be the owned place `p`'s is given to `what`, a position that takes
        ownership (7.5; D-357)."""
        lp = self.coalesced_place(e)
        if lp is not None and self.is_bearing(t):
            self.own_err("E-OWN-001", f"{what} `{lp} ?? …`: `{lp}` is an existing ownership-bearing place and the result is owned, so the value would have two owners: write `move {lp}` or `copy {lp}`",
                         tokens(e)[0], lp, "marker required", "LANG-07-01")

    def note_owned_part(self, node, t: Type, owned: bool):
        """Record that `node`'s value, of type `t`, owns a bearing part beside the loans it holds (7.9)."""
        if owned and (isinstance(t, LoanT) or self.holds_loan(t)):
            self.owned_parts.add(id(node))

    def guard_reads(self, e) -> Set[str]:
        """The live mutex guards `e` reads without `move` (12.7; D-1132). A guard owns its lock, so a value read from it
        bare or with `alias` is a loan of the guard binding, which ends with it, not a second loan of the mutex:
        dropping the guard unlocks the mutex, and nothing read from it may outlive that. `move g` hands the guard on."""
        if not self.guards or e is None:
            return set()
        core = self.core_expr(e)
        if name(core) == "markerExpr" and tokens(core):
            if tokens(core)[0].text != "alias":
                return set()
            core = self.core_expr(children(core)[-1])
        path = self.path_of_expr(core)
        live = {g for g, _, _ in self.guards}
        return {path} if path is not None and path in live else set()

    def handed_on(self, e, t: Type) -> List[Loan]:
        """The loans a `give` or `recover` value carries to the expression it ends (7.3; D-355): those its calls carry,
        and those held by the bindings it reads (a pattern binding of the arm, a binding of the branch), as
        `keep_nested` passes them to a binding. They are handed to the expression's consumer when the expression ends."""
        out = list(self.carried)
        if isinstance(t, LoanT) or self.holds_loan(t):
            names = {tk.text for tk in tokens(e) if tk.kind == "LOWER"}
            line = tokens(e)[0].line if tokens(e) else 0
            out += self.loans_of_names(names, self.guard_reads(e), line)
        return out

    def loans_of_names(self, names: Set[str], guards: Set[str], line: int, parts: bool = True) -> List[Loan]:
        """The loans held by the bindings `names` reads, as loans of their owners, and a loan of each binding among them
        that owns a part beside its loans or is a guard (`parts`): what a value read from those bindings carries
        (7.3; D-355, D-369, D-1132)."""
        out = []
        for l in self.own.loans:
            if l.holder in names and l.holder not in guards and root_of(l.owner) != l.holder:
                via = l.via if l.via is not None else (l.holder if l.mode == "alias" else None)
                out.append(Loan(l.owner, l.mode, None, self.depth, l.line, True, via, parent=l.parent))
        if parts:
            for h in sorted((names & self.part_owners) | guards):
                out.append(Loan(h, "alias", None, self.depth, line, True, None))   # a loan of what the binding owns (D-369, D-1132)
        return out

    def retain_future_loans(self, names: Set[str], guards: Set[str], line: int, parts: bool = True):
        """An async call's future holds the loans its receiver and arguments carry, whatever their shape: those held by
        the bindings each one reads, traced to their owners, beside those its calls carry already (12.3, 12.5; D-1593,
        D-1594, D-1595, D-1840). They are the future's environment, not loans inside its result type."""
        loans = self.loans_of_names(names, guards, line, parts)
        for loan in loans:
            loan.nested = False
        self.take_handed(None, loans)

    def take_handed(self, node, loans: List[Loan]):
        """The expression `node` has ended: the loans its branches handed on are carried to its consumer (7.3; D-355)."""
        for l in loans:
            if l not in self.own.loans:
                self.own.loans.append(l)
            if l not in self.carried:
                self.carried.append(l)

    @staticmethod
    def source_text(node) -> str:
        """An expression as the source spells it, for a message: `move d`, `make(console, "x")`."""
        s = " ".join(t.text for t in tokens(node))
        s = re.sub(r"\s+([,)\].])", r"\1", s)
        s = re.sub(r"(\w)\s+([(\[])", r"\1\2", s)
        return re.sub(r"([(\[.])\s+", r"\1", s)

    def owned_into_lent(self, have: Type, ret: Optional[Type], e, env: Env):
        """A value of the function's own where the result is declared a loan (7.6; D-373, D-377, D-381). A `from`
        result is a loan, so the expression that produces it must lend: what does not would be held by the caller as
        a loan of what ends with the call, as a loan of a local or a temporary returned is: E-OWN-051."""
        if ret is None or self.lent(ret) is None:
            return
        what = self.unlent_in(e, ret, env, have)
        if what is None:
            return
        owned = self.lent(ret)
        self.own_err("E-OWN-051", f"the result is declared as a loan, but `{what}` is a value of the function's own, which ends with the call: return an owned value from a function returning `{owned.show()}` (bind the loan first, `let v = …`, then `return copy v ?? …`), or `match` the loan",
                     tokens(e)[0], what, "owned value in a lent result", "LANG-07-06")

    UNLENT_WRAP = ("constExpr", "expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr",
                   "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "postfixExpr", "primaryExpr", "exprStmt")
    UNLENT_OPS = ("orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr")

    def unlent_in(self, e, want: Type, env: Env, t: Optional[Type] = None) -> Optional[str]:
        """The first part of `e` that is a value of the function's own where `want`, a result declared `from` a
        parameter, is a loan, as the source spells it; None when the expression lends (7.6; D-381). What lends: a
        place read through a loan (a parameter, `self`, a binding that holds a loan, a field or element path through
        one), `alias p`, a call whose result lends, a `??` both of whose sides lend, an `if` or `match` every one of
        whose results lends, an outcome expression whose value side and every `recover` lend (D-385), `present` of
        one (an optional holds nothing of its own), parentheses, and a string literal without interpolation where a
        view is declared, a view of static storage (6.6). What does not: an interpolated string, a literal where a
        `String` loan is declared (it converts by allocating; D-386), a tuple or record literal, a constructor,
        `move x`, `copy x`, a call whose result is owned, a lambda, an arithmetic or string result. A trivial value
        holds nothing and is exempt. `t` is `e`'s type where the caller has it; otherwise the type recorded while `e`
        was inferred says."""
        w = want
        while isinstance(w, OptionalT):
            w = w.inner
        if not isinstance(w, LoanT):
            return None                                    # an owned result: a loan there is loan_into_owned's
        n = e
        while True:
            nm, kids = name(n), children(n)
            if nm in self.UNLENT_WRAP and len(kids) == 1 and not isinstance(kids[0], Token):
                n = kids[0]
            elif nm == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]
            else:
                break
        nm, kids = name(n), children(n)
        if nm == "outcomeExpr" and len(kids) > 1:
            # an outcome expression produces its value side, or what its handler recovers, so both must lend; `or
            # fail`, and a handler that fails or returns, produce nothing (10.2; D-385)
            hit = self.unlent_in(kids[0], want, env)
            if hit is not None:
                return hit
            words = [k.text for k in kids if isinstance(k, Token)]
            if "recover" in words:
                return self.unlent_in(kids[-1], want, env)
            if "catch" in words:
                return self.unlent_recovered(next(k for k in kids if name(k) == "block"), want, env)
            return None
        if nm == "coalesceExpr" and len(kids) == 3:
            return self.unlent_in(kids[0], want, env) or self.unlent_in(kids[2], want, env)
        if nm == "primaryExpr" and len(kids) == 4 and isinstance(kids[0], Token) and kids[0].text == "present":
            return self.unlent_in(kids[2], want, env)
        if nm == "matchExpr":
            for arm in (c for c in kids if name(c) == "matchArm"):
                body = [c for c in children(arm) if name(c) in ("expr", "block")][-1]
                hit = self.unlent_in(body, want, env) if name(body) == "expr" else self.unlent_given(body, want, env)
                if hit is not None:
                    return hit
            return None
        if nm == "ifExpr":
            for c in kids:
                if isinstance(c, Token) or name(c) == "expr":
                    continue                               # a condition decides nothing
                hit = self.unlent_given(c, want, env) if name(c) == "block" else self.unlent_in(c, want, env)
                if hit is not None:
                    return hit
            return None
        if t is None:
            t = self.recorded_type(e)
        s = strip(t) if t is not None else None
        if isinstance(s, Named) and not s.package and s.name == "Outcome" and s.args:
            t = s.args[0]                                  # a `try` call produces its success value
        if nm == "literal" and isinstance(kids[0], Token) and kids[0].kind in ("STR", "RAW", "BYTES"):
            # text: a literal without interpolation is a view of static storage, which lends where a view is
            # declared (6.6); an interpolation allocates a fresh String, and a literal converts to one where a
            # `String` loan is declared: the function's own (D-386)
            core = want
            while isinstance(core, (OptionalT, LoanT)):
                core = core.inner
            core = strip(core)
            # "without interpolation" is decided by the lexer's recorded holes, as `lower_names` decides it: an escaped
            # `\${` opens no hole and prints literally on every backend (D-412)
            static = kids[0].kind != "STR" or not hole_sources(kids[0])
            if static and isinstance(core, Named) and not core.package and core.name in ("StringView", "BytesView"):
                return None
            return self.source_text(n)
        if nm in self.UNLENT_OPS and len(kids) > 1:
            # computed here: a trivial result holds nothing, any other is the function's own
            return None if t is None or self.dc.is_trivial(strip(t)) else self.source_text(n)
        if t is not None and not self.is_bearing(self.lent(t) or t):
            return None                                    # trivial, a literal or unknown: it holds nothing
        if nm in ("tupleLit", "recordLit", "lambda"):
            return self.source_text(n)                     # constructed here, whatever its parts
        path = self.path_of_expr(n)
        if path is not None and root_of(path) in self.part_owners:
            # the binding owns a part of what it holds (a `??` fallback, a tuple's own element, a branch's own value):
            # its value is the function's own on that path, lent or not (7.9; D-369, D-388, D-389)
            return self.source_text(n)
        if path is not None and path in self.built_values:
            # the whole of a binding a tuple or record literal initialised: the aggregate is the function's own, as the
            # literal is, though each part lends (7.6; D-2979); one of its parts, `p.0`, is judged as itself
            return self.source_text(n)
        if t is None or self.lent(t) is not None or self.lent_operand(n, env) is not None:
            return None
        return self.source_text(n)

    def unlent_recovered(self, node, want: Type, env: Env) -> Optional[str]:
        """`unlent_in` over every `recover` of the handler `node`, at any depth of its statements: not one of a
        nested `catch`, whose handler recovers its own value, nor one inside a lambda (10.2; D-385)."""
        for c in children(node):
            if isinstance(c, Token):
                continue
            kids = children(c)
            if name(c) == "statement" and kids and isinstance(kids[0], Token) and kids[0].text == "recover":
                hit = self.unlent_in(next(k for k in kids if name(k) == "expr"), want, env)
            elif name(c) == "lambda" or (name(c) == "outcomeExpr" and any(isinstance(k, Token) and k.text == "catch" for k in kids)):
                hit = None
            else:
                hit = self.unlent_recovered(c, want, env)
            if hit is not None:
                return hit
        return None

    def unlent_given(self, node, want: Type, env: Env) -> Optional[str]:
        """`unlent_in` over every `give` that ends the arm or branch `node` is in, not one nested in an inner
        `if` or `match` expression (5.5)."""
        for c in children(node):
            if isinstance(c, Token):
                continue
            kids = children(c)
            if name(c) == "statement" and kids and isinstance(kids[0], Token) and kids[0].text == "give":
                hit = self.unlent_in(next(k for k in kids if name(k) == "expr"), want, env)
            elif name(c) not in ("matchExpr", "ifExpr", "lambda"):
                hit = self.unlent_given(c, want, env)
            else:
                hit = None
            if hit is not None:
                return hit
        return None

    def lends_result(self, ret: Optional[Type]) -> bool:
        """Start recording the types of the expressions inferred next when the result they produce is declared a
        loan, for `unlent_in`; True when this call started it, so its caller stops it. A recording already running
        (a lowering's, or an enclosing result's) is kept."""
        if self.node_types is not None or ret is None or self.lent(ret) is None:
            return False
        self.node_types = {}
        return True

    def recorded_type(self, e) -> Optional[Type]:
        """The type recorded for `e` while it was inferred, or for the one expression it wraps; None when none was."""
        if self.node_types is None:
            return None
        n = e
        while True:
            t = self.node_types.get(id(n))
            if t is not None:
                return t
            kids = children(n)
            if len(kids) != 1 or isinstance(kids[0], Token):
                return None
            n = kids[0]

    def loan_into_owned(self, have: Type, want: Optional[Type], tok: Token, what: str, aggregate=False):
        """A loan where an owned value is expected (a return, an annotated binding, an assignment, an `owned` argument
        or field, a payload, a recovered value) stays a loan (X-95): an owned value is made from it
        only by `copy` (7.5, 7.6; D-341). A trivial value needs no marker. Without one, a copyable value is E-OWN-001
        (write `copy`); a value that is not Copyable has no owned copy at all, E-OWN-002. `want` is the expected type,
        or None where the position itself is owned; a loan or a view expected is lent on."""
        # Compare aggregate constituents, without erasing a loan in an owned sibling (X-754).
        if isinstance(want, OptionalT):
            self.loan_into_owned(have.inner if isinstance(have, OptionalT) else have, want.inner, tok, what, aggregate)
            return
        if isinstance(have, TupleT) and isinstance(want, TupleT) and len(have.items) == len(want.items):
            for h, w in zip(have.items, want.items):
                self.loan_into_owned(h, w, tok, what, True)
            return
        if isinstance(have, RecordT) and isinstance(want, RecordT) and {k for k, _ in have.fields} == {k for k, _ in want.fields}:
            fields = dict(want.fields)
            for k, h in have.fields:
                self.loan_into_owned(h, fields[k], tok, what, True)
            return
        if aggregate and isinstance(want, LoanT) and self.lent(have) is None and self.is_bearing(have):
            self.own_err("E-OWN-051", f"{what} contains an owned {have.show()} where a loan is declared: an aggregate cannot relabel its owned constituent as a loan (7.6)", tok, tok.text, "owned value in a lent result", "LANG-07-06")
            return
        lent = self.lent(have)
        if lent is None:
            return
        w = want
        while isinstance(w, OptionalT):
            w = w.inner
        if isinstance(w, (LoanT, Unknown)) or (isinstance(w, Named) and not w.package and w.name in ("StringView", "BytesView", "ListView", "ListCursor")):
            return
        core = lent
        while isinstance(core, OptionalT):
            core = core.inner
        if isinstance(core, Unknown) or self.dc.is_trivial(lent) or (tok.line, tok.col) in self.copy_refused:
            return
        if isinstance(core, Named) and not core.package and core.name in ("StringView", "BytesView", "ListView", "ListCursor"):
            return                                    # a view held whole is a stored loan (E-OWN-053, E-OWN-090), not a copy
        if self.dc.is_copyable(lent):
            self.own_err("E-OWN-001", f"{what} must be owned, but it is a loan of {lent.show()}: write `copy` to make an owned copy (a call's result is bound first, `let v = …`, then `copy v`)",
                         tok, tok.text, "copy required", "LANG-07-01")
            return
        dup = " (a `Shared` or `Weak` is duplicated with `retain()`)" if isinstance(core, Named) and not core.package and core.name in ("Shared", "Weak") else ""
        self.own_err("E-OWN-002", f"{what} must be owned, but it is a loan of {lent.show()}, which is not Copyable (6.11), so no owned copy can be made{dup}: keep the loan (a read parameter or a `from` result), or take the value out of its owner",
                     tok, tok.text, "loan where an owned value is required", "LANG-07-01")

    def binding_kind(self, path: str, env: Env) -> Optional[str]:
        b = env.lookup(root_of(path))
        return b.kind if b else ("self" if root_of(path) == "self" else None)

    @staticmethod
    def first_loan(t: Type) -> Optional[LoanT]:
        """The first loan a type holds, whole or inside an optional, a tuple or a record; None when it holds none."""
        if isinstance(t, LoanT):
            return t
        if isinstance(t, OptionalT):
            return Typer.first_loan(t.inner)
        if isinstance(t, TupleT):
            return next((l for l in (Typer.first_loan(x) for x in t.items) if l is not None), None)
        if isinstance(t, RecordT):
            return next((l for l in (Typer.first_loan(x) for _, x in t.fields) if l is not None), None)
        return None

    def writes_through_read_loan(self, pl, b: Binding) -> bool:
        """Whether assigning the field path `pl` of the `let mut` binding `b` writes through a read loan: a step of the path
        before the field assigned reaches a lent value (`g.n = 9` on `let mut g = first(alias xs)`, or on a narrowed
        `let mut t = xs.get(0)`), which would change what its owner lends (7.3; D-356). Assigning a field that itself
        holds a loan (`rec.item = …` on a record the binding owns) replaces the loan and writes through none (7.9)."""
        t = b.type
        steps = [k for k in children(pl)[1:] if name(k) == "memberName" or (isinstance(k, Token) and k.kind == "INT")]
        n_records = len(self.records)
        try:
            for k in steps:
                core = t
                while isinstance(core, OptionalT):
                    core = core.inner
                if isinstance(core, LoanT):
                    return core.mode == "alias"
                if name(k) == "memberName":
                    t = self.member_type(core, tokens(k)[0])
                elif isinstance(core, TupleT) and int(k.text) < len(core.items):
                    t = core.items[int(k.text)]
                else:
                    return False
                if not known(t):
                    return False
            return False
        finally:
            del self.records[n_records:]            # the place was typed already; this walk reports nothing

    # ---- markers the declaration already shows (X-345: R1, R2, R16) ------------------------------
    def editable_root(self, path: str, env: Env) -> bool:
        """Whether `editable p` may be written: `p` rooted in a `let mut` binding, an `editable` parameter, an
        `editable` or `move` capture, a binding that holds an exclusive loan, or the method's own `editable self`."""
        kind = self.binding_kind(path, env)
        holder = self.own.holders.get(root_of(path))
        return kind in ("mut", "editable", "capture-editable", "capture-move", "capture-probe") or (holder is not None and holder.mode == "editable") \
            or (root_of(path) == "self" and self.self_mode == "editable self")

    def unmarked_editable_root(self, path: str, env: Env) -> bool:
        """The receiver of an `editable self` method, or a `fn mut` closure being called, needs no `editable` wherever
        `editable` could be written (7.5, X-345), whatever the receiver's type, and the call is then checked exactly as
        `editable p…`. On any other root it is rejected as the marked form is (D-303)."""
        return self.editable_root(path, env)

    def collection_representation(self, t: Type):
        """One declared representation, never a second newtype (6.9, X-581). Check core identity, not spelling."""
        d = self.decl_of(t)
        if d is None or d.kind != "type" or d.alias is None:
            return None
        rep = strip(d.alias)
        base = rep.base if isinstance(rep, Refined) else rep
        rd = self.decl_of(base)
        if rd is not None and library_decl(rd) and rd.name in ("List", "Array", "ListView", "Map", "Set", "OrderedMap", "FixedList", "FixedMap", "Deque", "Queue", "SortedSet"):
            return d, rep
        return None

    def receiver_mode(self, recv: Type, m: str) -> Optional[str]:
        """The receiver mode of method `m` on `recv`, found as method_call_named finds it, recording nothing."""
        s = concrete(strip(recv))
        forwarded = self.collection_representation(s)
        if forwarded is not None:
            s = forwarded[1]
        if isinstance(s, Refined):
            s = s.base
        if isinstance(s, Named) and not s.package and s.name == "Shared" and s.args and m not in ("retain", "downgrade"):
            s = strip(s.args[0])
        if isinstance(s, OptionalT) or not known(s):
            return None
        d = self.dc.resolve_type(s.iface) if isinstance(s, DynamicT) else self.decl_of(s)
        if d is None:
            return None
        sig = d.methods.get(m)
        if sig is None and d.kind == "mixin":
            sig = d.methods.get("requires:" + m)
        if sig is None:
            for mx in d.mixins:
                md = self.dc.resolve_type(mx)
                if md is not None and m in md.methods:
                    sig = md.methods[m]
            for iface in d.implements:
                idecl = self.dc.resolve_type(iface)
                if sig is None and idecl is not None and m in idecl.methods:
                    sig = idecl.methods[m]
        if sig is None and m not in d.fields:
            ext = self.extension_for(recv, m)
            sig = ext.sig if ext is not None else None
        return sig.receiver if sig is not None else None

    # ---- extension methods (9.9; X-1403) ----------------------------------------------
    def extension_for(self, recv: Type, m: str) -> Optional[Extension]:
        """The extension method named `m` in scope that a receiver of type `recv` reaches (9.9), or None: its type with
        its refinement removed is the target's, or a read receiver lends a `String`, `Bytes` or `List[T]` to a view
        target. A newtype reaches its own extensions only. At most one applies: overlapping ones are refused."""
        r = concrete(strip(recv))
        if not isinstance(extension_base(r), Named) or self.mixin_view is not None and self.coll_path == "self":
            return None                  # in a mixin's body `self` reaches no extension (9.9)
        for e in self.table.extensions:
            if e.sig.name == m and (extension_same(r, e.target) or e.sig.receiver == "self" and extension_view_reach(r, e.target)):
                return e
        return None

    def extension_receiver(self, e: Extension, recv: Type, mtok: Token, env: Env):
        """A call resolved to extension `e` (9.9): the refined target is proved of the receiver as of an argument (6.3,
        E-REF-001), an `editable self` receiver's type is the target exactly (E-TYP-040), and the resolution is recorded
        at the method name for every backend, which calls the extension's function directly."""
        r = concrete(strip(recv))
        t = e.target
        if e.sig.receiver == "editable self":
            # the place's declared type, not what a test or an assignment has narrowed it to (6.9, X-712)
            b = env.lookup(self.coll_path) if self.coll_path is not None and self.coll_path.isidentifier() else None
            r = concrete(strip(b.type)) if b is not None and known(b.type) else r
            if not (r == t and not origin_clash(r, t)):
                shown, wanted = diagnostic_types(r, t)
                self.typ("E-TYP-040", f"`{e.sig.name}` takes `editable self` of {wanted}, and the receiver is {shown}: an editable loan is "
                         f"invariant, so the place's declared type must be the target exactly (9.9)", mtok, wanted, shown, e.sig.name, "LANG-09-09")
        elif isinstance(t, Refined):
            base = extension_base(r)
            want = Refined(base, t.lo, t.hi, t.kind) if isinstance(base, Named) and base != t.base else t
            self.expect_type(r, want, mtok, f"the receiver of `{e.sig.name}`")
        self.conversions[(mtok.line, mtok.col)] = {"kind": "extension", "module": e.module, "file": e.file, "block": e.block, "name": e.sig.name}
        if e.via is not None:
            self.used_extensions.add((e.via_path, e.sig.name))
            if e.via_path in getattr(self.dc.lib, "test_modules", ()) and not self.in_test_code:
                # a test-only module's extension method serves test bodies only, as its other names do (4.3, 9.9)
                self.rec("E-TYP-120", f"test-only import `{e.sig.name}` from {e.via_path} used outside a test or property body", "LANG-14-04", mtok,
                         {"expected_type": "a test or property body", "actual_type": "program code", "primary_span": e.sig.name, "import": e.via_path})

    def unmarked_editable(self, path: str, tok: Token, env: Env):
        """An unmarked receiver or callee the declaration shows to be editable: the steps of `editable p` (marker)."""
        self.use_place(path, tok, "editable", env)
        self.facts.invalidate(path)
        self.receiver = (path, "editable")

    def returned_local(self, e, env: Env) -> Optional[str]:
        """`return x` moves `x` when `x` is a local `let` binding of the function: its use visibly ends there
        (7.5, X-345). A field, a parameter, a capture or any other expression keeps the markers of 7.5."""
        if e is None or find(e, "markerExpr") is not None:
            return None
        path = self.path_of_expr(e)
        if path is None or not path.isidentifier():
            return None
        b = env.lookup(path)
        if b is None or b.kind not in ("let", "mut") or b.depth <= 0:
            return None
        return path

    def set_last_status(self, status: str):
        """The status of the record just made (it was deduplicated away if the last record is another)."""
        if self.dc.records and self.dc.records[-1]["code"].startswith("E-EFF"):
            self.dc.records[-1]["status"] = status

    def eff_err(self, code: str, msg: str, tok: Token, required: str, effect: str, witness: str, rule: str = "LANG-11-01"):
        self.rec(code, msg, rule, tok, {"required_contract": required, "violating_effect": effect, "witness_path": witness, "evidence": self.eff.effects.get(effect, "proved")})

    def provenance(self, path: str, env: Env) -> str:
        """fresh | footprint:<param> | mutate | none, for a write through the place (11.3)."""
        root = root_of(path)
        binding = env.lookup(root)
        if root == "self" and (binding is None or not binding.kind.startswith("capture-")):
            return "footprint:self" if self.self_mode == "editable self" else "none"   # a write through read self is E-NAM-002 already
        h = self.own.holders.get(root)
        if h is not None and root_of(h.owner) != root:
            return self.provenance(h.owner, env)
        b = env.lookup(root)
        if b is None:
            return "none"
        if b.kind == "editable":
            return f"footprint:{root}"
        if b.kind in ("capture-alias", "capture-editable"):
            return "mutate"
        if b.kind in ("capture-move", "capture-copy"):
            return "fresh" if self.lambda_kind and self.lambda_kind[-1] == "fn once" else "mutate"  # X-762
        if root in self.fresh or b.kind in ("mut", "let", "owned", "for", "pattern", "pattern-loan"):
            return "fresh"
        return "mutate"

    def invalidate_local_cleanup(self, path, tok, env):
        for root in {root_of(path), root_of(self.own.owner_path(path))}:
            binding = env.lookup(root)
            if binding is not None and futures.has_local_cleanup(binding.type):
                binding.type = futures.forget_local_cleanup(binding.type)
                self.charge_drop(binding.type, tok)

    def note_write(self, path: str, tok: Token, env: Env):
        self.invalidate_local_cleanup(path, tok, env)
        prov = self.provenance(path, env)
        if prov.startswith("footprint:"):
            self.eff.footprint.add(prov.split(":", 1)[1])
        elif prov == "mutate":
            self.eff.add("mutate", "proved", tok)

    def import_call(self, callee: Summary, tok: Token, receiver_path: Optional[str], arg_places: List[Tuple[str, str]], env: Env, is_async_callee: bool, callback_types: List[Type]):
        """Import a callee's summary: footprint parameters instantiated with the argument places (11.3)."""
        # `fail` is imported only where the outcome leaves the function unhandled: `or fail` and `fail f` add it
        # themselves (11.3); an async callee's suspension is imported by the await of its future
        skip = {"suspend", "fail"} if is_async_callee else {"fail"}
        self.eff.imports(callee, tok, skip)
        for fp in callee.footprint:
            place = receiver_path if fp == "self" else dict(arg_places).get(fp)
            if place is not None:
                self.note_write(place, tok, env)
        # callback arguments add nothing here: the callee's summary already counts what each callback
        # parameter's type permits (11.3), a superset of any lambda assignable to it

    def function_label(self, d: Decl) -> str:
        """The summary label of a call of function `d`: `function f` for the module's own function, which a unit of the
        module may have summarised; qualified by its module for another module's, whose summary its modifiers give
        (D-37: the labels of two modules never meet)."""
        if d.module == self.module or library_decl(d) or d.kind == "unknown":
            return f"function {d.name}"
        return f"function {d.module}::{d.name}"

    def method_label(self, d: Decl, m: str) -> str:
        """As `function_label`, for method `m` of type `d`."""
        if d.module == self.module or library_decl(d) or d.kind == "unknown":
            return f"method {d.name}.{m}"
        return f"method {d.module}::{d.name}.{m}"

    def callee_summary(self, d: Optional[Decl], sig: Sig, label: str) -> Summary:
        if d is not None and sig.name.startswith("derive:from:"):
            return self.derived_conversion_summary(d, sig, set())
        if label == "closure":
            return self.summaries["closure"]          # a callback contributes what its type permits (11.3)
        if d is not None and d.kind == "interface":
            return self.opaque_summary(sig)
        if sig.body is None and sig.node is not None and d is not None and not library_decl(d) and "trusted" not in sig.modifiers:
            # X-812: signature-only boundaries promise only their written claims.
            return self.opaque_summary(sig)
        if sig.body is None or "trusted" in sig.modifiers:
            # the declaration the effect data names the operation by: the owning type of a method or associated
            # function, else the free function itself (an alias call names it; otherwise its label does)
            fd = d if d is not None and d.kind == "func" else None
            owner = d if d is not None and d.kind != "func" else None
            if fd is None and owner is None and label.startswith("function "):
                fd = self.table.get(label[len("function "):])
            home = owner if owner is not None else fd
            auth = owner is not None and (self.dc.implements_core_authority(owner) or (owner.name in fx.AUTHORITIES and library_decl(owner)))
            s = fx.library_summary(home.module if home is not None else None, owner.name if owner is not None else None, sig.name, sig.modifiers, auth,
                                   sig.receiver, sorted(self.authority_params(sig)))
            if "async" in sig.modifiers:
                futures.declared_terms(sig, s)
                s.constrain(self.claim_constraints(sig))
            # Callback effects follow the declared type, including pure callbacks' allocation (11.3, X-610). A variant's
            # payload is stored, never called by its constructor (9.7; D-1609).
            for pn, pt, pm in sig.params:
                ft = strip(pt)
                if isinstance(ft, FnT) and pm != "payload":
                    if "pure" not in ft.modifiers:
                        s.authority_exclusions = set()
                        for e in ("io", "mutate", "nondet"):
                            s.add_uncertain(e, "proved", "possible")
                    if "noalloc" not in ft.modifiers:
                        s.add_uncertain("alloc", "proved", "possible")
                    pool = owner is not None and owner.module == "fortis.prelude" and owner.name == "Scope" and sig.name == "launchBlocking"
                    if "async" not in ft.modifiers and not pool:
                        s.cancel_params.add("$callable:" + pn)
                    if "pure" not in ft.modifiers and "async" not in ft.modifiers and not pool:
                        s.add_uncertain("block", "proved", "possible")
            # a foreign `trusted` function of the program (not the standard library, whose summaries are tabled):
            # what it does is behind a trust boundary except for the claims its signature writes (X-132)
            def user(x):
                return not library_decl(x) and x.kind != "unknown"
            if "trusted" not in sig.modifiers:
                foreign = False
            elif d is not None:
                foreign = user(d)
            else:
                f = self.table.get(label[len("function "):].rsplit("::", 1)[-1]) if label.startswith("function ") else None
                foreign = f is not None and f.kind == "func" and user(f)
            if s.needs_auth:
                s.auth_paths = self.authority_keys(sig)
                if owner is not None and sig.receiver is not None:
                    s.auth_paths |= self.receiver_authority_keys(owner.as_named())
            if foreign:
                if "pure" not in sig.modifiers:
                    for e in ("io", "mutate", "nondet"):
                        s.add_uncertain(e, "trusted", "unknown")
                if "noalloc" not in sig.modifiers:
                    s.add_uncertain("alloc", "trusted", "unknown")
            generated_cancellation = fx.cancellation_data().get((home.module if home is not None else None, owner.name if owner is not None else None, sig.name))
            if generated_cancellation is not None:
                s.cancels, parameters, guards = generated_cancellation
                s.cancel_params, s.cancel_guards = set(parameters), set(guards)
            s.failures = sig.failures if sig.failures is not None and not foreign else (OPEN_FAILURES if "try" in sig.modifiers else FailureSet())
            return s
        if d is not None and d.module != self.module:
            home, summaries = self.effect_module(d)
            out = Typer(home).declared_summary(sig) if home is not None else self.declared_summary(sig)
            if sig.receiver is not None and "pure" not in self.expanded_mods(sig):
                paths = self.receiver_authority_keys(d.as_named())
                out.auth_paths |= paths
                out.needs_auth |= bool(paths)
            local = f"function {d.name}" if d.kind == "func" else f"method {d.name}.{sig.name}"
            generated = home is not None and sig.node is not None and __import__("checker.models", fromlist=["generated_line_allowed"]).generated_line_allowed(home.file, tokens(sig.node)[0])
            # A concrete declaration cannot export a free type-parameter term. Its
            # concrete effects still cross this boundary solely by its signature.
            if home is not None:
                key = (id(home.lib), home.module_name)
                self.effect_required.add(key)
                if self.effect_worklist is not None:
                    self.effect_worklist.read((key, local))
                inferred_cancellation = summaries.get(local, Summary())
                out.cancels = inferred_cancellation.cancels
                out.cancel_params = set(inferred_cancellation.cancel_params)
                out.cancel_guards = set(inferred_cancellation.cancel_guards)
            carries_future = futures.facts(futures.parameter_type(sig.ret, '$return')) or any(futures.facts(futures.parameter_type(pt, pn)) for pn, pt, _ in sig.params)
            if not generated and not d.type_params and not sig.type_params and not carries_future:
                return out
            if d.module in fx.parametric_modules() and not carries_future:
                owner = None if d.kind == "func" else d.name
                for tp, operation, claims in fx.parametric_data().get((d.module, owner, sig.name), ()):
                    out.term(tp, operation, claims)
                return out
            if home is not None:
                # A known body exports the operations it actually reaches. An
                # opaque callable's permission to poll is not an operation of a
                # forwarding function which only returns the cold future.
                out.terms = {key: claims for key, claims in out.terms.items() if not key[0].startswith('$future:')}
                key = (id(home.lib), home.module_name)
                self.effect_required.add(key)
                if self.effect_worklist is not None:
                    self.effect_worklist.read((key, local))
            inferred = summaries.get(local, Summary())
            if generated:
                return inferred
            for (tp, operation), claims in inferred.terms.items():
                out.term(tp, operation, claims)
            out.returned = inferred.returned
            return out
        return self.read_summary(label)

    def effect_module(self, d):
        lm = self.dc.lib.modules.get(d.module)
        if lm is None:
            return None, {}
        library = getattr(lm, "library", None) or self.dc.lib
        key = (id(library), d.module)
        if key not in self.effect_modules:
            self.dc.session.loaded[(id(self.dc.lib), self.module)] = self.table
            converged = self.converged_effects(key, d.package)
            if converged is not None:
                self.effect_modules[key] = converged
                return converged
            home = DeclChecker(library, lm.path, d.module, d.package, self.dc.session, self.dc.entry_module)
            __import__("checker.models", fromlist=["validate_intrinsic_tree"]).validate_intrinsic_tree(lm.path, lm.tree)
            home.load(lm.tree)
            home.effect_home = d.package                 # made here, as converged_effects would take it (D-2238)
            self.effect_modules[key] = (home, {})
        return self.effect_modules[key]

    def converged_effects(self, key, package):
        """Another module's converged summaries, as an earlier check of this session left them (`keep_converged`),
        when they do not depend on the module being checked now and its context was made as `effect_module` would make
        it here (the same package and entry module); None otherwise (D-2238)."""
        if self.effect_shared is None:
            return None
        root, kept, taken = self.effect_shared
        entry = kept.get(key)
        if entry is None or root in entry[2] or os.environ.get(EFFECT_SHARE_VERIFY_ENV) == "1":
            return None
        home = entry[0]
        if home.effect_home != package or home.entry_module != self.dc.entry_module:
            return None
        taken.add(key)
        return entry[0], entry[1]

    def read_summary(self, label):
        if self.effect_worklist is not None and label != "closure":
            self.effect_worklist.read(((id(self.dc.lib), self.module), label))
        return self.summaries.get(label, Summary())

    def publish_summary(self, label, summary):
        if self.effect_worklist is not None and self.effect_publish_enabled and label != "closure":
            before = self.summaries.get(label, Summary()).semantic_key()
            self.effect_worklist.publish(((id(self.dc.lib), self.module), label), before != summary.semantic_key())
        self.summaries[label] = summary

    def derived_conversion_summary(self, d, sig, seen):
        out = Summary()
        if d.kind == "enum":
            out.add("alloc")
            return out
        key = (d.module, d.name, sig.name)
        if key in seen:
            return out
        seen = seen | {key}
        source = self.decl_of(sig.params[0][1])
        if source is None:
            return out
        for name, (ft, _, _) in d.fields.items():
            if name not in source.fields:
                continue
            st = self.dc.subst(source.fields[name][0], self.dc.type_substitution(source, sig.params[0][1]))
            ft = self.dc.subst(ft, self.dc.type_substitution(d, sig.ret))
            if not self.dc.is_trivial(st):
                out.add("alloc")
            if self.dc.same_type(st, ft):
                continue
            owner = self.decl_of(st)
            if owner is not None and owner.has_cleanup:
                out.imports(self.read_summary(f"cleanup {owner.name}"))
            sb, tb = cv.base_of(st), cv.base_of(ft)
            row = cv.resolve(sb, tb) if sb and tb and self.dc.is_core_type(st) and self.dc.is_core_type(ft) else None
            if row is not None:
                if row.allocates:
                    out.add("alloc")
                continue
            for t, direction, other in ((st, "to", ft), (ft, "from", st)):
                owner = self.decl_of(t)
                if owner is None:
                    continue
                for member in self.dc.instantiated_conversions(owner, t):
                    if member.direction == direction and self.dc.same_type(member.other, other) and (member.exported or owner.module == d.module):
                        sub = self.derived_conversion_summary(owner, member.sig, seen) if member.derived else self.callee_summary(owner, member.sig, self.method_label(owner, member.sig.name))
                        out.imports(sub)
        return out

    def opaque_summary(self, sig):
        """An unavailable generic body may use any operation its written bounds permit (X-812)."""
        summary = self.declared_summary(sig)
        claims = self.claim_constraints(sig)
        for parameter, interface in sig.where:
            pending, seen = [interface], set()
            while pending:
                bound = pending.pop()
                declaration = self.decl_of(bound)
                if declaration is None or (declaration.module, declaration.name) in seen:
                    continue
                seen.add((declaration.module, declaration.name))
                if declaration.module == 'fortis.prelude' and declaration.name == 'Copyable':
                    summary.term(parameter, 'copy', claims)
                    summary.term(parameter, 'cleanup', claims)
                for operation, member in declaration.methods.items():
                    summary.term(parameter, operation, claims)
                    returned = self.subst(member.ret, {'Self': TypeParam(parameter)})
                    if self.has_free(returned):
                        saved, self.eff = self.eff, Summary()
                        try:
                            self.charge_drop(returned, None)
                            for (tp, op) in self.eff.terms:
                                if tp == parameter: summary.term(tp, op, claims)
                        finally:
                            self.eff = saved
                pending.extend(declaration.requires)
        return summary

    def declared_summary(self, sig: Sig) -> Summary:
        """Only signature guarantees cross an interface or module boundary (X-756)."""
        from dataclasses import replace
        s = self.summary_from_modifiers(replace(sig, modifiers=tuple(self.expanded_mods(sig))))
        s.cancels = True  # no callable signature promises absence of checkpoint
        s.footprint = {pn for pn, _, mode in sig.params if mode.lstrip(".") == "editable"}
        if sig.receiver == "editable self":
            s.footprint.add("self")
        s.authorities = self.authority_params(sig)
        s.needs_auth = bool(s.authorities) and "pure" not in self.expanded_mods(sig)
        if s.needs_auth:
            s.auth_paths = self.authority_keys(sig)
        for c in sig.contracts:
            d = self.table.get(c)
            if d is not None and d.kind == "contract":
                for e in d.items.get("forbids", ()):
                    s.remove(e)
        if "io" in s.effects:
            s.authority_exclusions = {self.contract_authority_key(d, a)
                for c in sig.contracts for d in [self.table.get(c)] if d is not None and d.kind == "contract"
                for a in d.items.get("excludes", ())}
        saved, self.eff = self.eff, Summary()
        try:
            for _, pt, mode in sig.params:
                if mode.lstrip(".") == "owned" and self.has_free(pt):
                    self.charge_drop(pt, tokens(sig.node)[0] if sig.node is not None else None)
            s.terms = self.eff.terms
            futures.declared_terms(sig, s)
            s.constrain(self.claim_constraints(sig))
        finally:
            self.eff = saved
        return s

    def summary_from_modifiers(self, sig: Sig) -> Summary:
        """Before a body has been analysed (or across a module boundary) only its written claims count (11.3)."""
        s = Summary()
        mods = set(sig.modifiers)
        if "try" in mods: s.fails_with(sig.failures if sig.failures is not None else OPEN_FAILURES)
        if "async" in mods: s.add("suspend")
        if "recovers" in mods: s.add("recovers")
        # a function value's effects are those its type permits: possible, not shown to happen (11.3; X-132)
        if "pure" not in mods:
            for e in ("io", "mutate", "nondet"):
                s.add_uncertain(e, "proved", "possible")
        if "noalloc" not in mods:
            s.add_uncertain("alloc", "proved", "possible")
        if "pure" not in mods and "async" not in mods:
            s.add_uncertain("block", "proved", "possible")
        return s

    def expanded_mods(self, sig: Sig) -> Set[str]:
        """The written modifiers plus those of every named contract (11.5)."""
        mods = set(sig.modifiers)
        for c in sig.contracts:
            d = self.table.get(c)
            if d is not None and d.kind == "contract":
                mods |= d.items.get("modifiers", set())
        return mods

    @staticmethod
    def unshared(t: Type) -> Type:
        """A `Shared[A]` handle carries A's authority (11.6, X-137)."""
        s = strip(t)
        return strip(s.args[0]) if isinstance(s, Named) and not s.package and s.name == "Shared" and len(s.args) == 1 else s

    def is_authority(self, t: Type) -> bool:
        """An Authority type (11.6), `Shared[A]` included, recognised by its declaration: a program's own class named
        like a capability is not one (review of D-145); a type whose declaration is unknown keeps the name rule."""
        s = self.unshared(t)
        if isinstance(s, TypeParam):
            return self.dc.proves_interface(s, "Authority")
        if not isinstance(s, Named):
            return False
        d = self.decl_of(s)
        if d is not None and d.kind != "unknown":
            return self.dc.implements_core_authority(d)
        return s.name in fx.AUTHORITIES

    def authority_key(self, t: Type) -> Optional[str]:
        """The nominal or bounded-parameter identity of one authority (11.6; D-1206)."""
        s = self.unshared(t)
        if not self.is_authority(t):
            return None
        return s.interface_key() if isinstance(s, Named) else s.name if isinstance(s, TypeParam) else None

    def authority_params(self, sig: Sig) -> Set[str]:
        return {key for _, pt, _ in sig.params if (key := self.authority_key(pt)) is not None}

    def receiver_authorities(self, t: Type) -> Set[str]:
        """The receiver's own authority, else its direct authority fields (11.6; D-173).
        Shared authority fields and bounded parameters count; ordinary aggregates do not."""
        key = self.authority_key(t)
        return {key} if key is not None else self.receiver_authority_keys(t)

    def authority_keys(self, sig: Sig) -> Set[str]:
        return set().union(*(self.receiver_authority_keys(pt) for _, pt, _ in sig.params if self.is_authority(pt)))

    def receiver_authority_keys(self, t: Type) -> Set[str]:
        s = self.unshared(t)
        key = self.authority_key(t)
        own = {key} if key is not None else set()
        d = self.decl_of(s)
        if d is not None and d.kind == "class":
            own.update(key for ft, _, _ in d.fields.values() if (key := self.authority_key(ft)) is not None)
        return own

    def data_minted_keys(self, t: Type) -> Set[str]:
        """The closed data-adapter chain, allowed by the source authority (11.6; X-964, X-972).
        Called only for authority parameters and method receivers, never arbitrary record parameters."""
        s = self.unshared(t)
        d = self.decl_of(s)
        candidates = [s] + ([ft for ft, _, _ in d.fields.values() if self.is_authority(ft)] if d is not None and d.kind == "class" else [])
        out = set()
        for candidate in candidates:
            source = self.decl_of(self.unshared(candidate))
            if source is None or not self.dc.std_module_name(source.module):
                continue
            # Sqlite.open mints a Database from FileSystem, Postgres.open from Network (X-972, X-1407)
            out.update({("fortis.host", "FileSystem"): ("Database", "Db", "Tx"),
                        ("fortis.host", "Network"): ("Database", "Db", "Tx"),
                        ("fortis.data", "Database"): ("Db", "Tx"),
                        ("fortis.data", "Db"): ("Tx",)}.get((source.module, source.name), ()))
        return out

    def data_signature_keys(self, sig: Sig, self_t: Optional[Type]) -> Set[str]:
        out = set().union(*(self.data_minted_keys(pt) for _, pt, _ in sig.params if self.is_authority(pt)))
        if self_t is not None and sig.receiver is not None:
            out |= self.data_minted_keys(self_t)
        return out

    def is_entry_main(self, label: Optional[str] = None) -> bool:
        """The body being typed (or `label`) is the entry `main` (4.6): the function `main` of the entry module."""
        return (label if label is not None else self.current_label) == "function main" and self.entry_module is not None and self.module == self.entry_module

    def is_entry_main_decl(self, d: Optional[Decl]) -> bool:
        return d is not None and d.kind == "func" and d.name == "main" and self.entry_module is not None and d.module == self.entry_module

    def entry_main_ref(self, d: Optional[Decl], tok: Token):
        """The entry `main` is never referenced from Fortis code: only the runtime calls it, once, so the capabilities
        it creates are created once (11.6, LANG-11-07)."""
        if self.is_entry_main_decl(d):
            self.eff_err("E-EFF-010", "the entry `main` is referenced from Fortis code: only the runtime calls it, once, so the capabilities it creates are created once (11.6)",
                         tok, "no reference to the entry main", "io", self.current_label or "a declaration", "LANG-11-07")

    def config_site(self, e) -> Optional[Tuple[int, int]]:
        """The `load` token of `Config.load(...)` initialising an annotated binding, alone or as the left operand of
        `or fail` or `or recover` (Platform 10.1, X-905): the annotation is its type argument."""
        tok = config_load_site(e)
        return (tok.line, tok.col) if tok is not None else None

    def config_load_target(self, tok: Token, called: bool) -> Type:
        """`Config.load`'s type argument (Platform 10.1, X-905): the annotation of the binding the call initialises,
        which must be a configuration class; anywhere else the call has none to take (E-TYP-160)."""
        target = self.config_targets.get((tok.line, tok.col)) if called else None
        if target is None:
            self.typ("E-TYP-160", "the type argument of `Config.load` is fixed by the binding it initialises: write `let config: AppConfig = Config.load(environment, files, args) or fail` (Platform 10.1)",
                     tok, "an annotated binding", "uninferred type arguments", tok.text, "LANG-06-11")
            return Unknown("config")
        if known(target):
            why = self.config_class_problem(target)
            if why is not None:
                self.typ("E-TYP-040", f"`Config.load` needs a configuration class: {why} (Platform 10.1)", tok, "a configuration class", strip(target).show(), tok.text, "LANG-06-10")
        return target

    def library_named(self, t: Type, *names_: str) -> bool:
        """`t` is one of the standard library's types `names_` (not a program's own type of that name)."""
        if not isinstance(t, Named) or t.name not in names_:
            return False
        d = self.dc.resolve_type(t)
        return d is None or library_decl(d)

    def config_class_problem(self, t: Type, path: str = "", seen: Tuple[str, ...] = ()) -> Optional[str]:
        """Why `t` is not a configuration class (Platform 10.1, X-905), or None: a class without type parameters whose
        every field is Bool, an integer type, String (a range or `scalars:` refinement allowed), Secret[String], an
        optional of these, or a configuration class not already on its own path."""
        s = strip(t)
        d = self.dc.resolve_type(s) if isinstance(s, Named) else None
        if not path:
            if d is None or d.kind != "class" or library_decl(d):
                return f"{s.show()} is not a class"
            if d.type_params:
                return f"{s.show()} has type parameters"
        keys: Dict[str, str] = {}
        for fname in d.fields:
            # one key per field in every layer: `aB` and `a_b` are both `a_b`, `APP__A_B` and `--a-b` (D-1137)
            key = snake_case(fname)
            if key in keys:
                at = f"{path}." if path else ""
                return f"fields `{at}{keys[key]}` and `{at}{fname}` are both the key `{key}`, so a layer that sets one would set the other"
            keys[key] = fname
        for fname, (ft, _, _) in d.fields.items():
            where = f"{path}.{fname}" if path else fname
            f = strip(ft)
            leaf = f.inner if isinstance(f, OptionalT) else f
            base = leaf.base if isinstance(leaf, Refined) else leaf
            kind = leaf.kind if isinstance(leaf, Refined) else None
            if (self.library_named(base, "Bool") and kind is None) or (self.library_named(base, *INT_TYPES) and kind in (None, "range")) \
                    or (self.library_named(base, "String") and kind in (None, "scalars")) \
                    or (kind is None and self.library_named(base, "Secret") and len(base.args) == 1 and self.library_named(strip(base.args[0]), "String")):
                continue
            nd = self.dc.resolve_type(f) if isinstance(f, Named) else None
            if nd is not None and nd.kind == "class" and not nd.type_params and not library_decl(nd):
                if nd.name in seen or nd.name == d.name:
                    return f"field `{where}` contains {nd.name} again"
                why = self.config_class_problem(f, where, seen + (d.name,))
                if why is not None:
                    return why
                continue
            return f"field `{where}` has type {f.show()}; a configuration field is Bool, an integer, String, Secret[String], an optional of these, or a configuration class"
        return None

    def applies_json(self, d: Optional[Decl], mixin: str) -> bool:
        """The class applies the JSON format's mixin `mixin` of `fortis.codec.json`, by declaration (6.10; X-903)."""
        if d is None or d.kind != "class":
            return False
        for mx in d.mixins:
            md = self.dc.resolve_type(mx)
            if md is not None and md.kind == "mixin" and md.name == mixin and md.module == "fortis.codec.json":
                return True
        return False

    @staticmethod
    def is_host(d: Optional[Decl]) -> bool:
        """`Host` of `fortis.host`, not a program's own class of that name."""
        return d is not None and d.name == "Host" and d.kind == "class" and d.module == "fortis.host"

    def capabilities_use(self, tok: Token, called: bool):
        """`Host.capabilities` (11.6, LANG-11-07): only a direct call in the entry `main`'s own body, at most once, outside
        every loop (its condition included), lambda and aspect hook; never taken as a value."""
        where = self.current_label or "a declaration"
        if not called:
            self.eff_err("E-EFF-010", "`Host.capabilities` is taken as a value: the capabilities are created only by a direct call in the entry `main` (11.6)",
                         tok, "a direct call in the entry main", "io", where, "LANG-11-07")
            return
        if not self.is_entry_main():
            self.eff_err("E-EFF-010", "`Host.capabilities()` is called outside the entry `main` (11.6)", tok, "the entry main only", "io", where, "LANG-11-07")
            return
        md = self.table.get("main")
        if md is not None and md.sig is not None and any(isinstance(pt, Named) and not pt.package and pt.name in CAPABILITY_TYPES for _, pt, _ in md.sig.params):
            self.eff_err("E-EFF-010", "`Host.capabilities()` is called in a `main` that takes capability parameters: the runtime has already created the capabilities, once (4.6, 11.6)",
                         tok, "no Host.capabilities() beside capability parameters", "io", where, "LANG-11-07")
            return
        inside ="a lambda" if "lambda" in self.ctx else "an aspect's hook" if "hook" in self.ctx else "a loop" if ("loop" in self.ctx or "whilecond" in self.ctx) else None
        if inside is not None:
            self.eff_err("E-EFF-010", f"`Host.capabilities()` is called inside {inside}: the capabilities are created once, by a direct call in the entry `main`'s own body (11.6)",
                         tok, "a direct call in the entry main", "io", where, "LANG-11-07")
            return
        self.caps_calls += 1

    def contract_authority_key(self, contract: Decl, name: str) -> str:
        home = self.dc if contract.module == self.module else self.effect_module(contract)[0]
        d = home.table.get(name) if home is not None else None
        return d.as_named().interface_key() if d is not None and d.kind != "unknown" else name

    def check_contracts(self, sig: Sig, head_tok: Token, label: str):
        """Each named contract subtracts (11.5): forbidden effects, required and excluded authorities, named by origin."""
        e = self.eff
        params = self.authority_params(sig)
        for c in sig.contracts:
            d = self.table.get(c)
            if d is None or d.kind != "contract":
                self.rec("E-NAM-001", f"`{c}` is not a declared contract", "LANG-11-06", head_tok, {"name": c, "candidates": sorted(k for k, v in self.table.decls.items() if v.kind == "contract")})
                continue
            for f in sorted(d.items.get("forbids", ())):
                if f in e.effects:
                    self.eff_err("E-EFF-001", f"{label} carries contract {c}, which forbids `{f}`, but its body has that effect", e.sites.get(f, head_tok), c, f, label, "LANG-11-06")
            for a in sorted(d.items.get("requires", ())):
                if self.contract_authority_key(d, a) not in params:
                    self.eff_err("E-EFF-001", f"{label} carries contract {c}, which requires capability {a}, but takes no parameter of that type", head_tok, c, "io", label, "LANG-11-06")
            for a in sorted(d.items.get("excludes", ())):
                if self.contract_authority_key(d, a) in params:
                    self.eff_err("E-EFF-001", f"{label} carries contract {c}, which excludes capability {a}, but takes a parameter of that type", head_tok, c, "io", label, "LANG-11-06")
                elif e.may_use_authority(self.contract_authority_key(d, a)):
                    self.eff_err("E-EFF-001", f"{label} carries contract {c}, which excludes capability {a}, but calls a function that requires it", head_tok, c, "io", label, "LANG-11-06")

    def check_contradictions(self, sig: Sig, head_tok: Token, label: str):
        """A declaration's written modifiers and the contracts it carries must agree, two by two (11.5, E-EFF-050): `pure`
        beside a required capability, a modifier beside `forbids` of the effect it permits, an authority both required
        and excluded. A contract's own contradiction is reported at the contract."""
        parts = [("", {"modifiers": set(sig.modifiers)})]
        for c in sig.contracts:
            cd = self.table.get(c)
            if cd is not None and cd.kind == "contract":
                items = dict(cd.items)
                for clause in ("requires", "excludes"):
                    items[clause] = {self.contract_authority_key(cd, a) for a in items.get(clause, ())}
                parts.append((c, items))
        side = lambda o: "its own modifiers" if not o else f"contract {o}"   # noqa: E731
        for kind, first, second, claim, effect in fx.contract_contradictions(parts, skip_own=True):
            if kind == "pure":
                msg = f"{label} is `pure` (by {side(first)}) and requires capability {claim} (by {side(second)}): a pure function receives no authority, so the declaration contradicts itself (11.5)"
            elif kind == "forbids":
                msg = f"{label} is `{claim}` (by {side(first)}), which permits `{effect}`, and forbids `{effect}` (by {side(second)}): the declaration contradicts itself (11.5)"
            else:
                msg = f"{label} requires capability {claim} (by {side(first)}) and excludes it (by {side(second)}): the declaration contradicts itself (11.5)"
            self.eff_err("E-EFF-050", msg, head_tok, second, effect, label, "LANG-11-06")

    def claim_constraints(self, sig):
        mods = self.expanded_mods(sig)
        claims = {e: "pure" for e in ("io", "mutate", "nondet", "block", "suspend") if "pure" in mods}
        if "noalloc" in mods:
            claims["alloc"] = "noalloc"
        if "async" in mods:
            claims["block"] = "async"
        for contract in sig.contracts:
            d = self.table.get(contract)
            if d is not None and d.kind == "contract":
                for effect in d.items.get("forbids", ()):
                    claims[effect] = contract
                for authority in d.items.get("excludes", ()):
                    claims["$authority:" + self.contract_authority_key(d, authority)] = contract
        return claims

    def check_interface_terms(self, d, actual, tok):
        substitution = self.recv_subst(actual, d)
        for interface in d.implements:
            instantiated = self.subst(interface, substitution)
            definition = self.decl_of(instantiated)
            if definition is None:
                continue
            mapping = self.recv_subst(instantiated, definition)
            mapping["Self"] = actual
            for member, signature in definition.methods.items():
                summary = self.declared_summary(signature)
                summary.terms = {k: v for k, v in summary.terms.items() if k[0] in mapping}
                self.instantiate_terms(summary, mapping, tok, execute=False)
                implementation = d.methods.get(member)
                if implementation is not None:
                    summary = self.callee_summary(d, implementation, self.method_label(d, member))
                    dependent = Summary(terms={k: v for k, v in summary.terms.items() if k[0] in substitution})
                    self.instantiate_terms(dependent, substitution, tok, execute=False)

    def effect_member(self, declaration, member, seen=frozenset()):
        if declaration is None or (declaration.module, declaration.name) in seen:
            return None
        if member in declaration.methods:
            return declaration
        seen = seen | {(declaration.module, declaration.name)}
        for parent in declaration.requires:
            found = self.effect_member(self.decl_of(parent), member, seen)
            if found is not None:
                return found
        return None

    def operation_summary(self, actual, operation, tok, seen=frozenset()):
        saved, self.eff = self.eff, Summary()
        try:
            t = strip(actual)
            if operation in ('poll', 'destroy') and (futures.is_future(t) or isinstance(t, FnT)):
                self.eff = self.future_operation(t, operation)
            elif operation == "cleanup" or operation == "dynamic" and not isinstance(t, TypeParam):
                self.charge_drop(actual, tok, seen)          # `dynamic`: the drop a conversion to `dynamic I` defers (X-875)
            elif isinstance(t, TypeParam):
                self.eff.term(t.name, operation)
            elif operation == 'copy':
                if known(t) and self.dc.copy_allocates(t): self.eff.add('alloc', 'proved', tok)
            elif t not in seen:
                d = self.decl_of(t)
                sig = d.methods.get(operation) if d is not None else None
                if sig is not None:
                    summary = self.callee_summary(d, sig, self.method_label(d, operation))
                    self.eff.imports(summary, tok, {"fail", "suspend"})
                    if sig.type_params:
                        from dataclasses import replace
                        summary = replace(summary, terms={key: claims for key, claims in summary.terms.items() if key[0] not in sig.type_params})
                    self.instantiate_terms(summary, self.recv_subst(t, d), tok, seen=seen)
                elif isinstance(t, Named) and operation in DERIVED_DOING and past_budget(t, seen):
                    # a derived operation on a type that holds itself at an ever larger argument follows its
                    # instantiations no further than the drop analyses do: E-LIM-001, and what it runs is unknown
                    # (6.10, X-134; D-3051)
                    self.drop_overflows.append((t, DERIVED_DOING[operation]))
                    self.report_drop_overflow(tok)
                    for effect in ("alloc", "io", "mutate", "nondet"):
                        self.eff.add_uncertain(effect, "proved", "possible", tok)
                else:
                    parts = []
                    if operation in ('equals', 'compare', 'hash', 'display'):
                        if isinstance(t, OptionalT): parts = [t.inner]
                        elif isinstance(t, TupleT): parts = list(t.items)
                        elif isinstance(t, RecordT): parts = [ft for _, ft in t.fields]
                        elif isinstance(t, Named) and self.dc.is_core_type(t) and t.name in ('List', 'Array', 'Set', 'Map', 'FixedList', 'FixedMap', 'Outcome', 'Shared'):
                            parts = list(t.args)
                        elif d is not None:
                            interface = {'equals': 'Equatable', 'compare': 'Comparable', 'hash': 'Hashable', 'display': 'Displayable'}[operation]
                            if any(name == interface for name, _ in d.derives):
                                parts = [ft for ft, _, _ in d.fields.values()]
                                parts += [ft for fields in d.variants.values() for _, ft in fields]
                            if d.alias is not None: parts.append(d.alias)
                            sub = self.dc.type_substitution(d, t)
                            parts = [self.subst(ft, sub) for ft in parts]
                    for part in parts:
                        summary = self.operation_summary(part, operation, tok, seen | {t})
                        self.eff.imports(summary, tok)
                        for (parameter, member), claims in summary.terms.items():
                            self.eff.term(parameter, member, claims)
            if self.dc.is_core_type(t) and fx.lowering_allocates(f"{core_name(t)}.{operation}"):
                self.eff.add("alloc", "proved", tok)
            return self.eff
        finally:
            self.eff = saved

    def instantiate_terms(self, summary, substitution, tok, execute=True, seen=frozenset()):
        """Substitute parametric operations once, retaining inner claims in generic callers (X-757)."""
        for (parameter, operation), claims in sorted(summary.terms.items()):
            if not execute and parameter.startswith(('$future:', '$callable:')) and parameter not in substitution:
                continue
            actual = self.subst(TypeParam(parameter), substitution)
            resolved = self.operation_summary(actual, operation, tok, seen)
            for effect, claim in sorted(claims.items()):
                if operation == "dynamic" and effect != "block":
                    continue                                 # a conversion to `dynamic` destroys nothing here (X-875)
                if effect.startswith('$authority:'):
                    authority = effect[len('$authority:'):]
                    if resolved.may_use_authority(authority):
                        self.eff_err("E-EFF-001", f"type argument {actual.show()}: {operation} may use excluded capability {authority}, breaking `{claim}`; drop the claim, or use a type whose operation does not use that authority (11.3)", tok, claim, "io", actual.show(), "LANG-11-06")
                        self.records[-1]["fields"]["evidence"] = resolved.effects.get("io", "proved")
                        self.set_last_status(resolved.status('io'))
                elif effect in resolved.effects and (operation == "dynamic" or claim == "dynamic"):
                    self.eff_err("E-EFF-020", f"type argument {actual.show()}: it becomes a `dynamic` value, but destroying it may block (its cleanup, or a field's, has `block`), and a `dynamic` value's destruction is charged without `block`: destroy the value in synchronous code, or keep the concrete type (11.3, X-875)", tok, "dynamic", "block", actual.show(), "LANG-11-01")
                    self.records[-1]["fields"]["evidence"] = resolved.effects[effect]
                    self.set_last_status(resolved.status(effect))
                elif effect in resolved.effects:
                    blocking = claim == "async" and effect == "block"
                    correction = "route the blocking work through a pool, or use a type whose operation does not block" if blocking else f"drop the claim, or use a type whose {operation} has no such effect"
                    self.eff_err("E-EFF-020" if blocking else "E-EFF-001", f"type argument {actual.show()}: {operation} has effect `{effect}`, breaking `{claim}`; {correction} (11.3)", tok, claim, effect, actual.show(), "LANG-11-01")
                    self.records[-1]["fields"]["evidence"] = resolved.effects[effect]
                    self.set_last_status(resolved.status(effect))
            for (tp, op), inherited in resolved.terms.items():
                op = "dynamic" if operation == "dynamic" and op in ("cleanup", "destroy") else op
                self.eff.term(tp, op, inherited)
                self.eff.term(tp, op, claims)
            if execute and operation != "dynamic":
                self.eff.imports(resolved, tok)
                if operation in ('poll', 'destroy'):
                    self.eff.footprint.update(resolved.footprint)

    def check_claims(self, sig: Sig, head_tok: Token, label: str):
        # Parametric operations are checked when the actual type is known, not as unknown effects.
        self._check_claims(sig, head_tok, label)

    @staticmethod
    def open_failure_repair(mods) -> str:
        """E-EFF-060's repair for an open failure set under a closed `fails`, in a form that checks as written: the
        caught failure must be consumed before the new `fail` replaces it (E-OBL-005), by `report` or, in a `pure`
        function, which cannot `report`, by matching it (10.4, 10.5; D-926)."""
        if "pure" in mods:
            return "omit `fails`, or `catch e` and, as a `pure` function cannot `report e`, consume it with `match move e { otherwise => fail ... }`, failing with a declared error, and declare the function `recovers` (the arm discharges `e`; D-979)"
        return "omit `fails`, or `catch e`, `report e`, then `fail` with a declared error"

    def _check_claims(self, sig: Sig, head_tok: Token, label: str):
        """The body's summary against the modifiers (11.2): E-EFF-001; `block` in an async function: E-EFF-020."""
        mods = self.expanded_mods(sig)
        e = self.eff
        if sig.failures is not None and not e.failures.subset(sig.failures):
            unwritable = f": `...` stands for failures with no writable name, such as a decoder's (`Entry.fromJson(text)`), which no `fails` clause can list; {self.open_failure_repair(mods)} (10.1; D-915)" if e.failures.open and not sig.failures.open else ""
            self.eff_err("E-EFF-060", f"{label} may escape failures {e.failures.show()}, outside its written bound {sig.failures.show()}{unwritable}", e.site_outside(sig.failures) or head_tok, "fails " + sig.failures.show(), "fail", label, "LANG-10-01")
        if self.self_type is not None and label != "lambda":
            owner = self.decl_of(self.self_type)
            if owner is not None:
                interfaces = list(owner.implements)
                interfaces += [i for i, target, _, _ in self.table.implement_blocks if target.interface_key() == owner.as_named().interface_key()]
                for interface in interfaces:
                    idecl = self.dc.resolve_type(interface)
                    promised = idecl.methods.get(sig.name) if idecl is not None else None
                    if promised is not None and promised.failures is not None and sig.failures is None and not e.failures.subset(promised.failures):
                        self.typ("E-TYP-080", f"{owner.name}.{sig.name} failure set exceeds {interface.name}.{sig.name}", head_tok, promised.failures.show(), e.failures.show(), sig.name, "LANG-09-03")
        self.check_contracts(sig, head_tok, label)
        self.check_contradictions(sig, head_tok, label)
        # the authority must be in this function's own signature (11.6): one a callee takes, reached through a value that
        # is not an Authority (`caps.clock` of a Capabilities), does not count; a lambda acts under its enclosing
        # function's (D-144)
        own = e.authorities if label == "lambda" else self.authority_params(sig)
        if label != "lambda" and sig.receiver is not None and self.self_type is not None:
            own = own | self.receiver_authorities(self.self_type)
        paths = self.authority_keys(sig)
        if label == "lambda":
            paths |= getattr(self, "authority_scope", set())
        elif sig.receiver is not None and self.self_type is not None:
            paths |= self.receiver_authority_keys(self.self_type)
        paths |= self.data_signature_keys(sig, self.self_type)
        missing = e.auth_paths - paths
        if ((e.needs_auth and not own) or missing) and not self.is_entry_main(label):
            detail = ", ".join(sorted(missing)) or "an Authority value"
            self.eff_err("E-EFF-010", f"{label} performs I/O requiring {detail}, which its signature does not name (11.6)", e.sites.get("io", head_tok), "an explicit Authority parameter", "io", label, "LANG-11-07")
        if self.is_entry_main(label) and self.caps_calls > 1:
            self.eff_err("E-EFF-010", "`Host.capabilities()` is called more than once in main: the capabilities are created once (11.6)", head_tok, "one Host.capabilities() call", "io", label, "LANG-11-07")
        if "pure" in mods and label != "lambda":
            # a `pure` function may not take a capability parameter at all (11.5): the claim rules out the I/O it is for (D-145)
            for a in sorted(self.authority_params(sig)):
                self.eff_err("E-EFF-001", f"{label} is declared `pure` but takes the capability {a}: a pure function receives no authority (11.5)", head_tok, "pure", "io", label, "LANG-11-06")
        # the record's status says how certain the effect is (PROG-DIA-02, X-132)
        why = {"unproved": ": the declared boundary permits it, so its absence is not proved",
               "unknown": ": it comes through a foreign `trusted` function that does not claim its absence, so it is behind a trust boundary"}
        for effect in fx.PURE_FORBIDS:
            if "pure" in mods and effect in e.effects:
                st = e.status(effect)
                verb = "has" if st == "violated" else "may have"
                self.eff_err("E-EFF-001", f"{label} is declared `pure` but its body {verb} the `{effect}` effect{why.get(st, '')}", e.sites.get(effect, head_tok), "pure", effect, label, "LANG-11-02" if effect == "mutate" else "LANG-11-01")
                self.set_last_status(st)
        if "noalloc" in mods and "alloc" in e.effects:
            st = e.status("alloc")
            verb = "allocates" if st == "violated" else "may allocate"
            call = f" at call `{e.sites.get('alloc', head_tok).text}`" if st == "unproved" else ""
            self.eff_err("E-EFF-001", f"{label} is declared `noalloc` but its body {verb}{call}{why.get(st, '')}", e.sites.get("alloc", head_tok), "noalloc", "alloc", label, "LANG-11-03")
            self.set_last_status(st)
        failure_site = e.sites.get("fail", head_tok)
        reported_failure = any(r["code"] == "E-ERR-001" and r["line"] == failure_site.line for r in self.records)
        if "fail" in e.effects and "try" not in mods and not reported_failure:
            self.eff_err("E-EFF-001", f"{label} returns a failure but is not declared `try`", e.sites.get("fail", head_tok), "try", "fail", label, "LANG-11-01")
        # a modifier that changes the function's type is withheld where another use of it would then break (D-2012)
        breaks = lambda: self.head_sig is not None and self.try_breaks_a_use(self.head_sig)
        if "suspend" in e.effects and "async" not in mods:
            self.eff_err("E-EFF-001", f"{label} suspends (`await`) but is not declared `async`", e.sites.get("suspend", head_tok), "async", "suspend", label, "LANG-11-05")
            if label != "lambda" and not breaks():
                self.declare_effect(self.modifier_site(sig, ("try", "recovers", "coercion", "func")), "async ")
        if "recovers" in e.effects and "recovers" not in mods:   # a lambda too: it writes `recovers` (8.4; D-51.7)
            self.eff_err("E-EFF-001", f"{label} discharges a failure without reporting it but is not declared `recovers`", e.sites.get("recovers", head_tok), "recovers", "recovers", label, "LANG-10-05")
            # a lambda whose expected function type is not `recovers` would be refused there (D-2012)
            if not (self.lambda_recovers_breaks if label == "lambda" else breaks()):
                self.declare_effect(self.lambda_fn_tok if label == "lambda" else self.modifier_site(sig, ("coercion", "func")), "recovers ")
        if "block" in e.effects and "async" in mods:
            self.eff_err("E-EFF-020", f"{label} is `async` but its body may block the executor's thread", e.sites.get("block", head_tok), "async", "block", label, "LANG-11-01")
            self.set_last_status(e.status("block"))

    @staticmethod
    def modifier_site(sig: Sig, before) -> Optional[Token]:
        """The first of `before` in the head of the function being judged, where a missing modifier is inserted."""
        if sig.node is None or isinstance(sig.node, Token):
            return None
        return next((t for t in tokens(sig.node) if t.text in before), None)

    def insert_marker(self, tok: Token, text: str, e, path: str):
        """The last record's correction: a marker inserted before the place (7.5; fortis-types `marker_edit`), or, for a
        tuple's element (`t.0`, a place spelt `t[0]` after a marker), the place rewritten so the marked form parses
        (D-1593, D-2075, D-2086). None on an associated constant, which no marker can be written on (7.2; X-1333)."""
        kind = "add the marker"
        if self.is_const_path((self.records[-1].get("fields") or {}).get("place")):
            return
        ts = tokens(e)
        if "[*]" in path and not self.simple_indexes(e):
            return                                  # its index is bound to a name first (X-1380)
        if ".[" in path and ts and ts[0].line == ts[-1].line:
            # an element at a variable index keeps its index as written (D-2545)
            place = self.written_place(e) if "[*]" in path else path.replace(".[", "[")
            self.records[-1]["correction"] = {"kind": kind, "edits": [{
                "file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[0].line,
                "end_column": ts[-1].col + len(ts[-1].text), "replacement": text + place}]}
            return
        self.records[-1]["correction"] = {"kind": kind, "edits": [{
            "file": self.dc.file, "line": tok.line, "column": tok.col, "end_line": tok.line, "end_column": tok.col,
            "replacement": text}]}

    def module_names(self):
        """How often each name is written in the module being typed, the type names written in it, and its last token,
        computed once per module tree when a correction first needs them, a name in an interpolation hole included
        (D-2012, D-2015, D-2052; fortis-types `run_once`)."""
        mtree = self.module_tree
        if self.name_uses_tree is not mtree:
            self.name_uses_tree = mtree
            self.name_uses, self.upper_uses, self.module_last_tok = {}, set(), None
            for t in tokens(mtree) if mtree is not None else ():
                if t.kind not in ("NL", "EOF"):
                    self.module_last_tok = t
            for t in with_hole_tokens(tokens(mtree) if mtree is not None else ()):
                if t.kind == "LOWER":
                    self.name_uses[t.text] = self.name_uses.get(t.text, 0) + 1
                elif t.kind == "UPPER":
                    self.upper_uses.add(t.text)
        return self.name_uses, self.upper_uses, self.module_last_tok

    def share_module_names(self, probe: "Typer", tree=None) -> "Typer":
        """Give a probe activation the module it types in and that module's name counts (D-2050): a probe judges a
        lambda's captures, an enum operand or a generic body's storage with a fresh Typer, whose corrections read
        them as the checking activation's do. `tree` is another module's, for a body typed in its own module."""
        if tree is None or tree is self.module_tree:
            probe.module_tree, probe.name_uses_tree = self.module_tree, self.name_uses_tree
            probe.name_uses, probe.upper_uses, probe.module_last_tok = self.name_uses, self.upper_uses, self.module_last_tok
        else:
            probe.module_tree = tree
        return probe

    def try_breaks_a_use(self, sig: Sig) -> bool:
        """Whether making `sig` `try` would add a record elsewhere (10.1; D-2012): its result becomes an outcome at every
        call, function value and recursion, which the module names by writing the function's name again (in an
        interpolation hole too; D-2052); an exported
        function may be called from another module; and a method of a type that implements an interface, or one a
        mixin lends, may implement a method that is not `try` (E-TYP-080). The name is judged by spelling, so a
        same-named local only withholds the correction, never offers a wrong one (fortis-types `try_breaks_a_use`)."""
        if sig.exported or self.mixin_view or self.module_names()[0].get(sig.name, 0) > 1:
            return True
        owner = getattr(self, "head_owner", None)
        if owner is None:
            return False
        return bool(owner.implements) or owner.kind in ("mixin", "interface") or any(self.decl_of(tt) is owner for _, tt, _, _ in self.table.implement_blocks)

    def moved_local_reused(self, root: str, tok: Token) -> bool:
        """Whether `move` of the local `root` written at `tok` may leave a later use of it (7.5; D-2012), so that a `move `
        correction would add E-OWN-020: the name is written again after `tok` in the body being typed (in an
        interpolation hole too; D-2052), the argument is
        in a loop or a lambda (a later iteration, or a later call, reads it again), or a lambda captures it anywhere in
        the body. Judged by spelling over the body's tokens, so a same-named binding only withholds `move `; an
        argument outside the body (a woven hook) counts as reused (fortis-types `moved_local_reused`)."""
        sig = self.head_sig
        body = sig.body if sig is not None else None
        if body is None or isinstance(body, Token):
            return True
        ts = tokens(body)
        at = (tok.line, tok.col)
        if not ts or at < (ts[0].line, ts[0].col) or at > (ts[-1].line, ts[-1].col):
            return True
        if any(t.kind == "LOWER" and t.text == root and (t.line, t.col) > at for t in with_hole_tokens(ts)):
            return True
        for rule in ("forStmt", "whileStmt", "loopStmt", "lambda"):
            for n in find_all(body, rule):
                nts = tokens(n)
                if nts and (nts[0].line, nts[0].col) <= at <= (nts[-1].line, nts[-1].col):
                    return True
                if rule == "lambda" and any(t.kind == "LOWER" and t.text == root for t in with_hole_tokens(nts)):
                    return True
        return False

    def ownership_marker(self, path: str, t: Type, tok: Token, loan_root: bool, prefer_copy: bool = False) -> Optional[str]:
        """The marker an owned position's correction inserts before a bare place (7.5; D-1895, D-2012): `move ` for a
        local not used again, else `copy ` where the type allows and the function is not `noalloc` (a copy of an
        ownership-bearing value allocates), else none; `prefer_copy` tries `copy ` first. A parameter (`loan_root`)
        holds a loan and owns nothing to move (fortis-types `ownership_marker`)."""
        noalloc = self.head_sig is not None and "noalloc" in self.expanded_mods(self.head_sig)
        copy = "copy " if self.dc.is_copyable(strip(t)) and not noalloc else None
        if prefer_copy and copy is not None:
            return copy
        if not loan_root and not self.moved_local_reused(root_of(path), tok):
            return "move "
        return copy

    def make_try(self):
        """The correction of E-ERR-001: `try ` inserted into the head of the function being typed, before `recovers` or
        `func` (10.1; the Rust checker's `insert_modifier`, D-1895): a hook woven into a target is typed in the target's
        body, so its head is the target's (11.8). None in a lambda, whose head has no modifier position, or outside a
        function body, and none where making the function `try` would break another use of it (D-2012)."""
        if self.head_sig is not None and "lambda" not in self.ctx and not self.try_breaks_a_use(self.head_sig):
            at = self.modifier_site(self.head_sig, ("recovers", "coercion", "func"))
            if at is not None and self.records:
                self.records[-1]["correction"] = {"kind": "make the function `try`", "edits": [{
                    "file": self.dc.file, "line": at.line, "column": at.col, "end_line": at.line, "end_column": at.col,
                    "replacement": "try "}]}

    def declare_effect(self, at: Optional[Token], text: str):
        """The correction of a missing effect modifier: `text` inserted before `at` (11.2; the Rust checker's
        `insert_modifier`, D-1667)."""
        if at is None or not self.records:
            return
        self.records[-1]["correction"] = {"kind": "declare the effect", "edits": [{
            "file": self.dc.file, "line": at.line, "column": at.col, "end_line": at.line, "end_column": at.col,
            "replacement": text}]}

    # ---- aspects (11.8) ---------------------------------------------------------------
    def asp_err(self, msg: str, tok: Token, expected: str, actual: str, span: str):
        self.typ("E-TYP-150", msg, tok, expected, actual, span, "LANG-11-09")

    def aspect_args(self, al, env: Env) -> list:
        """[(label or None, expr node, is_rest, env)] of an application or specialisation argument list."""
        out = []
        if al is None:
            return out
        for a in [c for c in children(al) if name(c) == "arg"]:
            ats = direct_tokens(a)
            e = find(a, "expr")
            if ats and ats[0].text == "...":
                out.append((ats[1].text, None, True, env))
            elif len(ats) > 1 and ats[1].text == ":":
                out.append((ats[0].text, e, False, env))
            else:
                out.append((None, e, False, env))
        return out

    def resolve_aspect(self, d: Decl, args: list, tok: Token, seen: Set[str], ret: Optional[Type] = None):
        """Bind an application's arguments to an aspect's parameters, following specialisations to the base
        aspect; `...rest` forwards the remaining named arguments unchanged (11.8). `ret` is the target's success type:
        at every level the aspect's own type parameter `R` stands for it, in the level's parameters and so in the
        names it passes on, before any argument is judged (X-1334; fortis-types `resolve_aspect`)."""
        a = d.aspect
        tp = a.get("type_param")
        params = [(pn, self.subst(pt, {tp: ret}), hd) for pn, pt, hd in a["params"]] if tp and ret is not None else a["params"]
        names_ = [p[0] for p in params]
        bound: Dict[str, tuple] = {}
        extra = []
        positional = False
        for lbl, e, rest, env in args:
            if rest:
                self.asp_err(f"`...{lbl}` forwards arguments only inside a specialisation `aspect x(...) = base(...)`", tok, "named arguments", "...rest", d.name)
                continue
            if lbl is None:
                if positional or not params:
                    self.asp_err(f"@{d.name}: only the first declared parameter may be passed positionally", tokens(e)[0], f"a named argument of {names_}", "positional", d.name)
                    continue
                bound[names_[0]] = (e, env)
                positional = True
            elif lbl in names_:
                bound[lbl] = (e, env)
            elif a["rest"]:
                extra.append((lbl, e, False, env))
            else:
                self.asp_err(f"@{d.name} has no parameter `{lbl}`", tokens(e)[0] if e is not None else tok, f"one of {names_}", lbl, d.name)
        for pn, pt, has_default in params:
            if pn not in bound and not has_default:
                self.asp_err(f"@{d.name}: argument `{pn}` is required", tok, pn, "absent", d.name)
        level = Env()
        for pn, pt, _ in params:
            level.set(pn, pt, kind="let")
        if a["base"] is None:
            if extra:
                self.asp_err(f"@{d.name} has no parameter `{extra[0][0]}`", tok, f"one of {names_}", extra[0][0], d.name)
            return d, bound
        bname, bal, btok = a["base"]
        bd = a.get("base_decl") or self.table.get(bname)
        if bd is None or bd.kind != "aspect" or bname in seen:
            self.asp_err(f"aspect {d.name} specialises `{bname}`, which is not a declared aspect", btok, "an aspect", bname, d.name)
            return None, {}
        # a specialisation's own parameters are parameters like the base's: each argument bound to one has its type
        # (11.8; X-1320, D-2082), whether the application wrote it or a specialisation above passed it on
        for pn, pt, _ in params:
            if pn in bound:
                if isinstance(self._peel_expected(pt), FnT):
                    self.aspect_callback(d, pn, pt, bound[pn][0], bound[pn][1])
                else:
                    self.type_aspect_arg(pn, pt, bound[pn][0], bound[pn][1], d.name)
        fargs = []
        for lbl, e, rest, env in self.aspect_args(bal, level):
            if rest:
                fargs.extend(extra)
            else:
                fargs.append((lbl, e, False, level))
        # the fixed arguments may name this level's parameters: type them with the application's values
        self.level_values = getattr(self, "level_values", [])
        self.level_values.append(bound)
        base, bbound = self.resolve_aspect(bd, fargs, tok, seen | {d.name}, ret)
        self.level_values.pop()
        return base, bbound

    def aspect_callback(self, d: Decl, pn: str, pt: Type, e, env: Env):
        """A specialisation's own callback parameter (`aspect via(g: fn() Int) = call(f: g)`): its argument, the
        application's function or a name a specialisation above passes on, has the parameter's type, as the base's
        callback argument has (`callback ... has type`, E-TYP-150), so a `fn() String` is never passed on as a
        `fn() Int` (11.8; X-1334; fortis-types `aspect_callback`)."""
        if e is None:
            return
        actual = self.infer(e, env, expected=self._peel_expected(pt))
        if known(actual) and not self.has_free(pt) and assignable(self.dc, actual, pt)[0] is not True:
            self.asp_err(f"@{d.name}: callback `{pn}` has type {actual.show()}, expected {pt.show()}", tokens(e)[0], pt.show(), actual.show(), pn)

    def type_aspect_arg(self, pn: str, pt: Type, e, env: Env, aspect: str, kit_param: Optional[str] = None):
        """An aspect's argument against its parameter's type (11.8). `kit_param` names the parameter when the aspect
        is the HTTP kit's own `http` (Platform 4.1), whose `failures:`, `lenient:`, `fallback:` and `auth:` forms and
        `responses:` statuses the kit's validator checks (checker/http.py); every other aspect's argument has its
        parameter's type, whatever that type is (X-1182; D-1661)."""
        if e is None:
            return
        ts = tokens(e)
        schema_type = strip(pt)
        optional_schema = isinstance(schema_type, OptionalT)
        if optional_schema:
            schema_type = strip(schema_type.inner)
        if isinstance(schema_type, Named) and schema_type.name == "ObservationSchema" and not schema_type.package:
            if optional_schema and len(ts) == 1 and ts[0].text == "null":
                return
            d = self.table.get(ts[0].text) if len(ts) == 1 and ts[0].kind == "UPPER" else None
            if d is not None and d.kind == "unknown":
                self.schema_unknown = True              # a schema from a package outside the corpus: frame checks suspended
                return
            if d is None or d.kind != "observation":
                self.asp_err(f"@{aspect}: `{pn}` names an observation schema; `{' '.join(t.text for t in ts)}` is not one", ts[0], "an observation declaration", ts[0].text, pn)
            else:
                self.schema = d
            return
        if len(ts) == 1 and ts[0].kind == "LOWER" and env.lookup(ts[0].text) is not None:
            if kit_param is None:                        # a forwarded parameter of a specialisation
                self.forwarded_aspect_arg(pn, pt, env.get(ts[0].text), ts[0])
            return
        if kit_param is not None and len(ts) == 1 and ts[0].kind == "UPPER" and self.table.get(ts[0].text) is not None:
            return                                       # the HTTP kit's own forms name declarations; its validator judges them
        if kit_param == "scopes":
            return                                       # a list of scope literals, which the kit's validator judges (X-1417)
        # Any other aspect's argument is a value of its parameter's type, so a declaration name is typed as every value
        # is: a variant or a constructor where the type expects one, and a type name is E-TYP-040 (D-1678, X-1313)
        call = self.nonconstant_call(e)
        if call is not None:
            self.asp_err(f"@{aspect}: the argument `{pn}` makes a call (`{call.text}`); aspect arguments are compile-time constants, evaluated by no code (11.8)", call, "a compile-time constant", "a call", pn)
            return
        from checker.http import limit_record
        if limit_record(self, pt, e, env, aspect):
            return
        self.last_closure = None
        self.kit_argument = kit_param          # the kit's own `responses:` and `failures:` maps (X-1173, X-1182)
        try:
            t = self.infer(e, env, expected=pt)
        finally:
            self.kit_argument = None
        if self.last_closure is not None and self.last_closure.get("captures"):
            self.asp_err(f"@{aspect}: the `fn` argument `{pn}` captures; aspect arguments are compile-time constants", ts[0], "a capture-free fn literal", "a closure with captures", pn)
        s = strip(pt)
        if not known(t) or self.has_free(pt):
            return
        if isinstance(self._peel_expected(pt), FnT):
            return                             # a callback's type is the aspect rule's (`callback ... has type`, E-TYP-150)
        if kit_param is None or (isinstance(s, Named) and not s.args and not (s.name == "VariantMap" and not s.package) and not isinstance(pt, (OptionalT, FnT, DynamicT))):
            start = len(self.records)
            self.expect(t, pt, ts[0], f"aspect argument `{pn}`")
            produced = self.records[start:]
            del self.records[start:]
            for record in produced:
                if record["code"] == "E-TYP-040":
                    record["code"], record["rule"] = "E-TYP-150", "LANG-11-09"
                # Reused specialisations share the argument site: retain the ordinary record identity.
                if not any(r["code"] == record["code"] and r["line"] == record["line"] and r["message"] == record["message"] for r in self.records):
                    self.records.append(record)

    def forwarded_aspect_arg(self, pn: str, pt: Type, t: Type, tok: Token):
        """A parameter a specialisation passes on to its base (`aspect wide(m: Int<0..100>) = lim(n: m)`): an argument of
        the base's parameter like any other, judged by its written type, interval and count included, since that type is
        all the forwarded value is known to hold: a type mismatch is the aspect rule's E-TYP-150 and an interval or count
        not within the parameter's E-REF-001, as for a literal argument, at the forwarded name (11.8; X-1320, D-2082).
        fortis-types' `forwarded_aspect_arg`."""
        if not known(t) or not known(pt) or self.has_free(pt) or self.has_free(t):
            return
        if isinstance(self._peel_expected(pt), FnT):
            return                             # a callback's type is the aspect rule's (`callback ... has type`, E-TYP-150), forwarded or not
        start = len(self.records)
        self.expect(t, pt, tok, f"aspect argument `{pn}`")
        produced = self.records[start:]
        del self.records[start:]
        for record in produced:
            if record["code"] == "E-TYP-040":
                record["code"], record["rule"] = "E-TYP-150", "LANG-11-09"
            if not any(r["code"] == record["code"] and r["line"] == record["line"] and r["message"] == record["message"] for r in self.records):
                self.records.append(record)
        if produced:
            return
        outside = declared_outside(t, pt)
        if outside:
            self.asp_err(f"aspect argument `{pn}` is the forwarded parameter `{tok.text}` of type {strip(t).show()}: {outside}, and its written type is all it is known to hold (11.8)",
                         tok, strip(pt).show(), strip(t).show(), pn)

    def aspect_hook(self, base, blk, env: Env, ret: Type, in_try: bool, what: str, owned: Optional[str] = None, tok: Optional[Token] = None, frame: Optional[dict] = None) -> Summary:
        """A hook of the aspect `base`: the hook is written in the aspect's declaration, so only the aspect's own type
        parameter (`R`, the target's result) is in scope, never the target's (a class the aspect names `T` is that
        class); an associated call on `R` is E-TYP-170 like one on any type parameter (X-180)."""
        saved_names = self.table, self.aliases
        if base.module != self.module:
            home, _ = self.effect_module(base)
            if home is not None:
                # The target's receiver retains its identity; ordinary names belong to the aspect.
                self.dc.table = self.table = copy.copy(self.table)
                self.table.decls = DeclMap(dict(saved_names[0].decls, **home.table.decls))
                self.table.module_of = dict(saved_names[0].module_of, **home.table.module_of)
                lm = home.lib.modules.get(base.module)
                self.aliases = dict(self.aliases, **{i["alias"] or i["path"][-1]: ".".join(i["path"])
                                                   for i in tree_mod.imports(lm.tree) if i["members"] is None})
        tp = base.aspect.get("type_param")
        saved_scope = (self.tparams_in_scope, self.where_in_scope)
        self.tparams_in_scope, self.where_in_scope = ({tp} if tp else set()), []
        saved_tp, self.dc.type_params = self.dc.type_params, set(self.tparams_in_scope)   # the hook's annotations name only `R` (D-52.7)
        try:
            return self.hook(blk, env, ret, in_try, what, owned, tok, frame)
        finally:
            self.dc.type_params = saved_tp
            self.tparams_in_scope, self.where_in_scope = saved_scope
            self.table, self.aliases = saved_names
            self.dc.table = self.table

    def hook(self, blk, env: Env, ret: Type, in_try: bool, what: str, owned: Optional[str] = None, tok: Optional[Token] = None, frame: Optional[dict] = None) -> Summary:
        """Type one hook block in the elaborated outer function: its own ownership state, the function's summary. Its
        `return` and `fail` are exits of the activation, judged against `frame`, the fields the body has captured on
        every path that reaches the hook (13; D-1448)."""
        saved = (self.own, self.facts, self.ret_type, self.in_try, self.ctx, self.depth, self.eff, self.guards)
        self.own, self.facts, self.ret_type, self.in_try, self.ctx, self.depth, self.guards = Owners(), Facts(), ret, in_try, ["function", "hook"], 0, []
        self.own.captured = dict(frame or {})
        self.eff = Summary()
        # Needs names and target names are paths to one loan, never two loans.
        for pn, b in env.vars.items():
            if b.hook_place is not None and b.kind in ("param", "editable") and b.hook_place not in self.own.holders:
                self.own.add_loan(b.hook_place, "editable" if b.kind == "editable" else "alias", b.hook_place, 0, tokens(blk)[0].line)
        for pn, b in env.vars.items():
            if b.hook_place is not None and b.hook_place != pn:
                target = self.own.holders.get(b.hook_place)
                if target is not None:
                    self.own.holders[pn] = target
        if owned is not None:
            self.own.obligations[owned] = (tok or tokens(blk)[0], 0)
        self.walk_block(blk, env)
        if ret != VOID and not self.terminates(blk):
            self.typ("E-TYP-110", f"the {what} must end every path in `return` or `fail`", tokens(blk)[0], ret.show(), "fall-through", what, "LANG-11-09")
        elif owned is not None and not self.terminates(blk):
            self.report_open(0, f"at the end of the {what}")
        out = self.eff
        self.own, self.facts, self.ret_type, self.in_try, self.ctx, self.depth, self.eff, self.guards = saved
        self.eff.imports(out)
        for k, v in out.sites.items():
            if not k.startswith("fail "):       # a hook's failure enters the function at its `@name` (apply_aspects; D-2325)
                self.eff.sites.setdefault(k, v)
        self.eff.footprint |= out.footprint
        return out

    @staticmethod
    def aspect_tokens(block):
        """Hook tokens including nested interpolation expressions, where moves also count."""
        out = []
        def visit(ts):
            for t in ts:
                out.append(t)
                for source, *_ in t.interps:
                    visit(lex(source))
        visit(tokens(block))
        return out

    def aspect_params(self, sig):
        params = list(sig.params)
        if sig.receiver is not None and self.self_type is not None:
            params.insert(0, ('self', self.self_type, sig.receiver.replace(' self', '') if sig.receiver != 'self' else ''))
        return params

    def prepare_aspects(self, sig: Sig, label: str):
        """Resolve arguments and schemas before typing the body; retain the chain for its summary."""
        uses = self.current_aspects
        if not uses:
            return []
        chain = []
        for use in uses:
            uts = direct_tokens(use)
            nm = uts[1]
            d = self.table.get(nm.text)
            if d is None or d.kind != "aspect":
                self.asp_err(f"`@{nm.text}` is not a declared aspect", nm, "an aspect", nm.text, nm.text)
                continue
            base, bound = self.resolve_aspect(d, self.aspect_args(find(use, "argList"), Env()), nm, set(), sig.ret)
            if base is None:
                continue
            tp = base.aspect.get("type_param")
            kit = base.name == "http" and base.module == http_kit.KIT
            for pn, pt, _ in base.aspect["params"]:
                if pn in bound:
                    if tp and (not kit or self.variant_map_expected(pt) is not None):
                        # the aspect's type parameter is the target's result (11.8): a `responses:` map is checked
                        # against that enum's variants (6.9; X-1173, D-1643), and a user aspect's argument against
                        # its parameter's type with that result (X-1182; D-1661)
                        pt = self.subst(pt, {tp: sig.ret})
                    self.type_aspect_arg(pn, pt, bound[pn][0], bound[pn][1], nm.text, pn if kit else None)
            a = base.aspect
            blocks = list(a['before']) + ([a['after'][2]] if a['after'] else []) + ([a['on_failure'][2]] if a['on_failure'] else [])
            uses_self = any(t.text == 'self' for b in blocks for t in self.aspect_tokens(b))
            if uses_self and sig.receiver is None:
                self.asp_err(f"@{nm.text}: a hook using self needs a method receiver", nm, "a method with self", "no receiver", nm.text)
            bindings = {}
            for n2, ty, mode in a["needs"]:
                matches = [(pn, pm) for pn, pt, pm in self.aspect_params(sig) if self.dc.same_type(base_type(pt), base_type(ty))]
                if len(matches) == 0:
                    self.asp_err(f"@{nm.text} needs a parameter of type {ty.show()} ({n2}); {label} has none", nm, ty.show(), "no such parameter", n2)
                elif len(matches) > 1:
                    self.asp_err(f"@{nm.text} needs exactly one parameter of type {ty.show()}; {label} has {' and '.join(m[0] for m in matches)}", nm, f"one {ty.show()} parameter", ", ".join(m[0] for m in matches), n2)
                elif mode == "editable" and matches[0][1].lstrip(".") != "editable":
                    self.asp_err(f"@{nm.text} needs `{n2}: editable {ty.show()}`; parameter `{matches[0][0]}` is not editable", nm, f"editable {ty.show()}", matches[0][1] or "read loan", n2)
                if len(matches) == 1:
                    if matches[0][1].lstrip(".") == "owned" and (a['after'] is not None or a['on_failure'] is not None):
                        self.asp_err(f"@{nm.text}: after/on failure needs `{n2}` binds owned parameter `{matches[0][0]}`, which ends with the body", nm, "a loaned parameter or before-only hooks", "owned parameter after body", n2)
                    bindings[n2] = matches[0]
            self.aspect_bindings[(nm.line, nm.col)] = bindings
            for c in a["needs_contracts"]:
                if c not in sig.contracts:
                    self.asp_err(f"@{nm.text} needs contract {c} on its target; {label} does not carry it", nm, c, "absent", c)
            if label.startswith("method ") and (a["before"] or a["after"] is not None or a["on_failure"] is not None):
                params = self.aspect_params(sig)
                owned = {pn for pn, pt, pm in params if pm == 'owned'}
                if (owned and (a['after'] is not None or a['on_failure'] is not None)) or any(pm == 'owned' and self.is_linear(pt) for _, pt, pm in params):
                    self.asp_err(f"@{nm.text}: method hooks cannot consume target parameters, wrap an owned linear parameter, or run after/on failure with owned parameters yet", nm, "loan-only hooks; owned non-linear parameters with before hooks only", "unsupported ownership across method hooks", nm.text)
            if base.name == "http" and base.module == http_kit.KIT:
                http_kit.check_endpoint(self, sig, label, use, nm, base, bound)
            elif base.module == "fortis.jobs" and base.name in ("job", "schedule"):
                from checker import jobs as job_kit
                job_kit.check_job(self, sig, label, use, nm, base, bound)      # the job kit's rules (Platform 5.5; X-1410)
            chain.append((base, bound, nm))
        return chain

    def apply_aspects(self, sig: Sig, head_tok: Token, label: str, chain):
        target_try = "try" in self.expanded_mods(sig)
        if not chain:
            return
        def hook_env(base, bound, nm):
            e = self.params_env(sig, Env())
            for pn, pt, mode in self.aspect_params(sig):
                if pn == "self":
                    e.set(pn, pt, kind={"editable": "editable", "owned": "owned"}.get(mode, "param"))
                e.lookup(pn).hook_place = pn
                e.lookup(pn).hook_borrow_only = True
            targets = dict(e.vars)
            hook_scope(e)
            for pn, pt, has_default in base.aspect["params"]:
                pt = self.subst(pt, {"R": sig.ret})
                absent = False
                if isinstance(self._peel_expected(pt), FnT) and pn not in bound and has_default:
                    params = find(base.node, "aspectParams")
                    parameter = next((p for p in children(params) if name(p) == "param" and direct_tokens(p)[0].text == pn), None)
                    default = find(parameter, "constExpr") if parameter is not None else None
                    absent = default is not None and [t.text for t in tokens(default) if t.text not in ("(", ")")] == ["null"]
                if isinstance(self._peel_expected(pt), FnT) and pn in bound:
                    expression, context = bound[pn]
                    if expression is not None:
                        actual = self.infer(expression, context, expected=self._peel_expected(pt))
                        absent = [t.text for t in tokens(expression) if t.text not in ("(", ")")] == ["null"]
                        if assignable(self.dc, actual, pt)[0] is not True:
                            self.asp_err(f"@{base.name}: callback `{pn}` has type {actual.show()}, expected {pt.show()}", tokens(expression)[0], pt.show(), actual.show(), pn)
                        elif isinstance(self._peel_expected(actual), FnT):
                            # LR 11.8 elaborates constant arguments before effect checking.
                            pt = OptionalT(actual) if isinstance(pt, OptionalT) and not isinstance(actual, OptionalT) else actual
                e.set(pn, pt, kind="let")
                e.lookup(pn).absent_callable = absent
            for n2, (pn, mode) in self.aspect_bindings.get((nm.line, nm.col), {}).items():
                target = targets.get(pn)
                if target is not None:
                    e.vars[n2] = copy.copy(target)
            return e
        escaping = self.eff.failures
        handler_above = False
        before_names, after_names, handler_names = [], [], []
        # 13 (D-1448): the frame a hook's exits are judged against. A before hook runs before the body, so it has no
        # captured field; an after hook has the body's success exits'; a failure handler those of every failure it may
        # handle: the body's, a failing before hook's (none) and a failing after hook's
        success_frame = self.frame_meet(self.body_exits["success"])
        failure_frames = list(self.body_exits["failure"])
        for base, bound, nm in chain:
            a = base.aspect
            if a["on_failure"] is not None:
                handler_above = True
            for blk in a["before"]:
                out = self.aspect_hook(base, blk, hook_env(base, bound, nm), VOID, target_try or handler_above, f"before hook of @{nm.text}")
                for pn, pt, mode in self.aspect_params(sig):
                    if mode.lstrip(".") == "owned":
                        self.live_at_cancellation(pt, head_tok, pn, nm, "before hook", (out.cancels, out.cancel_params))
                escaping = escaping.join(out.failures)
                self.eff.fail_sites(out.failures, nm)
                if "fail" in out.effects:
                    failure_frames.append({})
                before_names.append(nm.text)
        handler_at_or_above = [any(c[0].aspect["on_failure"] is not None for c in chain[:i + 1]) for i in range(len(chain))]
        for i in range(len(chain) - 1, -1, -1):
            base, bound, nm = chain[i]
            a = base.aspect
            if a["after"] is not None:
                rn, rt, blk = a["after"]
                e = hook_env(base, bound, nm)
                e.set(rn, sig.ret, mutable=False, kind="param")
                out = self.aspect_hook(base, blk, e, VOID, target_try or handler_at_or_above[i], f"after hook of @{nm.text}", frame=success_frame)
                self.live_at_cancellation(sig.ret, head_tok, rn, nm, "after hook", (out.cancels, out.cancel_params))
                escaping = escaping.join(out.failures)
                self.eff.fail_sites(out.failures, nm)
                if "fail" in out.effects and self.body_exits["success"]:
                    failure_frames.append(success_frame)
                if "fail" in out.effects and self.is_linear(sig.ret):
                    self.obl_err("E-OBL-008", f"the after hook of @{nm.text} may fail, but the result type {sig.ret.show()} is linear: a failing `after` would leave the result with no consumer (11.8)", out.sites.get("fail", nm), f"{nm.line}:{nm.col}", rn, "LANG-11-09")
                after_names.append(nm.text)
        for i in range(len(chain) - 1, -1, -1):
            base, bound, nm = chain[i]
            a = base.aspect
            if a["on_failure"] is not None:
                fn, rt, blk, ftok = a["on_failure"]
                e = hook_env(base, bound, nm)
                e.set(fn, replace(FAILURE, failures=escaping), mutable=False, kind="owned")
                out = self.aspect_hook(base, blk, e, sig.ret, True, f"failure handler of @{nm.text}", owned=fn, tok=ftok, frame=self.frame_meet(failure_frames))
                self.eff.fail_sites(out.failures, nm)
                escaping = out.failures if escaping.open or escaping.identities else FailureSet()
                handler_names.append(nm.text)
        self.eff.failures = escaping
        if not target_try and not escaping.open and not escaping.identities:
            self.eff.remove("fail")
        self.elaborations.append(f"{label}: before {before_names} -> body -> after {after_names}; on failure {handler_names} (innermost first)")

    def check_aspect_decl(self, d: Decl):
        a = d.aspect
        if a["rest"] and a["base"] is None:
            self.asp_err(f"aspect {d.name} declares `...rest` but is not a specialisation", self.dc.tok_of(d), "aspect x(...) = base(...)", "a full declaration with ...rest", d.name)
        if a["base"] is not None:
            bd = a.get("base_decl") or self.table.get(a["base"][0])
            if bd is None or bd.kind != "aspect":
                self.asp_err(f"aspect {d.name} specialises `{a['base'][0]}`, which is not a declared aspect", a["base"][2], "an aspect", a["base"][0], d.name)

    # ---- observation (13) -------------------------------------------------------------
    def obs_err(self, code: str, msg: str, tok: Token, fld: str, exit_path: str, rule: str = "LANG-13-02"):
        self.rec(code, msg, rule, tok, {"frame_field": fld, "exit_path": exit_path})

    def pure_snapshot(self, e, env: Env, expected: Optional[Type], what: str, tok: Token, fld: str) -> Type:
        """A `capture` or `record` expression is pure (13): every effect it causes counts, its temporaries' destruction
        included, so it is typed as a statement of its own whose temporaries are destroyed, and charged, before the
        effects it added are measured (7.9, 11.3; R28, X-862; v0.2.0-rc.3 A1)."""
        before = set(self.eff.effects)
        outer_tag = self.begin_statement()
        t = self.infer(e, env, expected=expected)
        self.end_statement(outer_tag)
        new = set(self.eff.effects) - before
        bad = sorted(new & {"io", "mutate", "nondet", "suspend", "fail", "block"})
        if bad:
            self.obs_err("E-OBS-012", f"the {what} expression has the {', '.join(bad)} effect; it must be pure, infallible and non-suspending (13)", tok, fld, "statement", "LANG-13-01")
        return t

    def capture_stmt(self, inner, env: Env):
        ts = direct_tokens(inner)
        fld, e = ts[1], find(inner, "expr")
        if "lambda" in self.ctx:
            self.obs_err("E-OBS-012", "`capture` is not allowed inside a closure; bind the closure's result in the observed function or method body, then `capture` that value (13)", fld, fld.text, "statement", "LANG-13-01")
            self.pure_snapshot(e, env, None, "capture", fld, fld.text)
            return
        if "hook" in self.ctx:
            self.obs_err("E-OBS-012", "`capture` belongs to the observed function or method body, not an aspect hook; use `record` with a schema (13)", fld, fld.text, "statement", "LANG-13-01")
            self.pure_snapshot(e, env, None, "capture", fld, fld.text)
            return
        if self.schema is None:
            if not self.schema_unknown:
                self.obs_err("E-OBS-012", f"`capture {fld.text}` needs an observation schema attached with @observe(Schema) (13)", fld, fld.text, "statement", "LANG-13-01")
            self.pure_snapshot(e, env, None, "capture", fld, fld.text)
            return
        if fld.text not in self.schema.obs_fields:
            self.obs_err("E-OBS-012", f"`{fld.text}` is not a field of observation schema {self.schema.name}", fld, fld.text, "statement", "LANG-13-01")
            self.infer(e, env)
            return
        ft, req = self.schema.obs_fields[fld.text]
        if isinstance(ft, Refined) and isinstance(ft.base, Named) and not ft.base.package and ft.base.name == "String":
            ft = ft.base                                 # the scalar bound is a frame bound (truncation), not a refinement (13)
        if "loop" in self.ctx:
            self.obs_err("E-OBS-011", f"`capture {fld.text}` inside a loop body; a repeated measurement is `record` (13)", fld, fld.text, "loop body")
        elif fld.text in self.own.captured:
            self.obs_err("E-OBS-010", f"`{fld.text}` is captured a second time on this path", fld, fld.text, "statement")
            first, last = direct_tokens(inner)[0], [x for x in tokens(inner) if x.kind != "NL"][-1]
            if first.line == last.line:              # fortisc's correction (D-1895)
                self.records[-1]["correction"] = {"kind": "remove the second capture", "edits": [{
                    "file": self.dc.file, "line": first.line, "column": first.col, "end_line": last.line,
                    "end_column": last.col + len(last.text), "replacement": ""}]}
        t = self.pure_snapshot(e, env, ft, "capture", fld, fld.text)
        if known(t) and known(ft):
            self.expect(t, ft, tokens(e)[0], f"capture {fld.text}")
        self.own.captured[fld.text] = "all"
        self.capture_tokens[fld.text] = fld

    @staticmethod
    def frame_meet(states):
        """The frame on joining paths: a field is captured on every path when every state has it so (13)."""
        out = {}
        for s in states:
            for f in s:
                out[f] = "all" if all(x.get(f) == "all" for x in states) else "some"
        return out

    def frame_at_exit(self, min_depth: int) -> dict:
        """The frame's fields at an exit that leaves every block deeper than `min_depth`: those captured on the path, then
        those the deferred blocks that run there capture (12.1, 13; D-1449). A field both capture is captured a second
        time on the path (`E-OBS-010`, at the deferred `capture`)."""
        captured = dict(self.own.captured)
        for depth, blk in reversed(self.defer_bodies):
            if depth >= min_depth:
                self.merge_deferred_captures(captured, blk)
        return captured

    def merge_deferred_captures(self, captured: dict, blk) -> None:
        for f, (state, ctok) in self.defer_captures.get(id(blk), {}).items():
            if f in captured and ctok is not None and (ctok.line, ctok.col) not in self.second_captures:
                self.second_captures.add((ctok.line, ctok.col))
                self.obs_err("E-OBS-010", f"`{f}` is captured a second time on this path: the deferred block captures it again where it runs (12.1)", ctok, f, "statement")
            captured[f] = "all" if state == "all" or captured.get(f) == "all" else "some"

    def record_stmt(self, inner, env: Env):
        if fx.lowering_allocates("diagnostic_event"):
            self.eff.add("alloc", "proved", tokens(inner)[0])
        ts = direct_tokens(inner)
        nm = ts[1]
        d = self.table.get(nm.text)
        al = find(inner, "argList")
        if d is None or d.kind != "observation":
            self.obs_err("E-OBS-012", f"`record {nm.text}` names no observation schema", nm, nm.text, "statement", "LANG-13-01")
            if al is not None:
                self.infer(al, env)
            return
        given = set()
        for lbl, e, rest, _ in self.aspect_args(al, env):
            if lbl is None or lbl not in d.obs_fields:
                self.obs_err("E-OBS-012", f"`record {nm.text}`: `{lbl or 'positional'}` is not a field of the schema", tokens(e)[0] if e is not None else nm, lbl or "", "statement", "LANG-13-01")
                if e is not None:
                    self.infer(e, env)
                continue
            if lbl in given:
                # each field once, as a call binds each parameter once (5.8, 13; D-1137)
                self.typ("E-TYP-130", f"field `{lbl}` of {d.name} is given twice", tokens(e)[0] if e is not None else nm, "each field once", lbl, lbl, "LANG-05-09")
            given.add(lbl)
            ft, _ = d.obs_fields[lbl]
            t = self.pure_snapshot(e, env, ft, "record", tokens(e)[0], lbl)
            if known(t) and known(ft):
                self.expect(self.fine_type(e, t), ft, tokens(e)[0], f"record field {lbl}")

    def obs_exit(self, kind: str, tok: Token, where: str):
        """A success or failure exit of the activation: every applicable required field is definitely captured (13)."""
        if self.schema is None or "lambda" in self.ctx:
            return
        # a hook's frame is the body's at the exits that reach the hook (apply_aspects); the body's own exits record theirs
        captured = self.own.captured if "hook" in self.ctx else self.frame_at_exit(0)
        if "hook" not in self.ctx and kind in self.body_exits:
            self.body_exits[kind].append(dict(captured))
        for fld, (ft, req) in self.schema.obs_fields.items():
            if req == "all" or req == kind:            # a cancellation edge applies the `all` class only (13)
                if captured.get(fld) != "all":
                    self.obs_err("E-OBS-001", f"required field `{fld}` ({req}) is not captured on every path before {where}", tok, fld, where)

    def asy_err(self, msg: str, tok: Token, statement: str):
        self.rec("E-ASY-003", msg, "LANG-12-05", tok, {"offending_statement": statement, "rule_reference": "12.7"})

    def cancellation(self, cancels, parameters, mapping, tok):
        pending = set()
        for parameter in parameters:
            if parameter.startswith('$method:'):
                _, owner, method = parameter.split(':', 2)
                actual = mapping.get('$argument:' + owner)
                if actual is None:
                    pending.add(parameter)
                elif isinstance(strip(actual), (DynamicT, TypeParam)):
                    cancels = True
                else:
                    operation = self.operation_summary(actual, method, tok)
                    cancels |= operation.cancels
                    pending |= operation.cancel_params
                continue
            actual = mapping.get(parameter)
            if isinstance(actual, FnT) and actual.deferred is not None:
                cancels |= actual.deferred.poll.cancels
                pending |= actual.deferred.poll.cancel_params
            elif actual is None:
                pending.add(parameter)
            else:
                cancels = True
        return cancels, frozenset(pending)

    def check_cancellation_guards(self, guards, mapping, tok):
        pending = set()
        for live, definite, callbacks in guards:
            definite, callbacks = self.cancellation(definite, callbacks, mapping, tok)
            live = self.subst(live, mapping)
            if not (definite or callbacks) or not self.is_linear(live) or (not self.has_free(live) and self.dc.implements(strip(live), "Abandonable")):
                continue
            if self.has_free(live):
                pending.add((live, definite, callbacks))
            else:
                self.obl_err("E-OBL-005", f"the callee may hold a linear {live.show()} across a cancellation point, and its type is not Abandonable (12.4)", tok, f"{tok.line}:{tok.col}", "callee obligation", "LANG-06-09")
        return pending

    def pool_value(self, t: Type, seen=None) -> bool:
        """Prove the whole moved environment Shareable, including closure captures (12.5)."""
        return self.pool_proof(t, seen) == frozenset()

    def pool_proof(self, t: Type, seen=None) -> Optional[frozenset]:
        """The proof that a value may cross a pool launch: None where it is not Shareable without loans, else the
        parameter values (`$callable:p`, `$future:p`) whose own proofs it still waits on, which a call settles with
        the arguments it binds to them (12.5; D-1612). An empty set is a whole proof."""
        if t == NEVER or is_strlit(t):
            return frozenset()
        if isinstance(t, OptionalT):
            return self.pool_proof(t.inner, seen)
        if isinstance(t, FnT):
            return self.env_proof(t)
        if not self.dc.is_shareable(t):
            return None
        if isinstance(t, DynamicT):
            return frozenset()  # Shareable on the interface constrains every implementation (X-889)
        if isinstance(t, (LoanT, TypeParam, Unknown)) or futures.is_future(t):
            return None
        def every(parts, seen):
            out = frozenset()
            for x in parts:
                proof = self.pool_proof(x, seen)
                if proof is None:
                    return None
                out |= proof
            return out
        if isinstance(t, TupleT):
            return every(t.items, seen)
        if isinstance(t, RecordT):
            return every([x for _, x in t.fields], seen)
        if isinstance(t, Named):
            args = every(t.args, seen)
            if args is None:
                return None
            d = self.decl_of(t)
            if d is not None and d.kind in ("class", "enum"):
                key = (d.module, d.name)
                seen = set() if seen is None else set(seen)
                if key in seen:
                    return args
                seen.add(key)
                mapping = dict(zip(d.type_params, t.args))
                parts = [ft for ft, _, _ in d.fields.values()] + [pt for payload in d.variants.values() for _, pt in payload]
                rest = every([self.subst(x, mapping) for x in parts], seen)
                return None if rest is None else args | rest
            return args
        return frozenset()

    @staticmethod
    def env_proof(t: Type) -> Optional[frozenset]:
        """The environment proof a closure or a future carries (12.5; D-1612): None where it is not proved Shareable
        without loans, else the parameter values it still waits on."""
        t = strip(t)
        if isinstance(t, FnT) and t.kind == "fn mut":
            return None
        if (isinstance(t, FnT) or futures.is_future(t)) and t.deferred is not None and t.deferred.pool_safe:
            return frozenset(t.deferred.pool_params)
        return None

    def check_pool_launch(self, m: str, al, env: Env, tok: Token):
        """12.5/12.7: only Shareable environments cross a pool launch; no loan crosses one. launchParallel takes a
        future whose arguments are shareable values (copied or moved); launchBlocking a `fn once` whose captures
        are copy/move of shareables."""
        args = [a for a in children(al) if name(a) == "arg"] if al is not None else []
        if not args:
            return
        e = find(args[0], "expr")
        if e is None:
            return
        lam = find(e, "lambda")
        if m == "launchBlocking" or lam is not None:
            if lam is None:
                self.asy_err("launchBlocking takes a synchronous `fn once` closure (12.5)", tokens(e)[0], m)
                return
            pool_placement.note_launch(self, m, tok, e, self.pool_captures(lam, env))
            words = [t.text for t in direct_tokens(lam)]
            if "mut" in words:
                self.asy_err("a `fn mut` closure is not Shareable and cannot cross a pool launch (12.7)", tokens(lam)[0], m)
            cl = tree_mod.child(lam, "captureList")
            for cap in ([c for c in children(cl) if name(c) == "capture"] if cl is not None else []):
                ck = children(cap)
                if isinstance(ck[0], Token):
                    continue                                   # a bare name: a trivial value, copied
                marker = tokens(ck[0])[0].text
                root = tokens(ck[1])[0].text
                b = env.lookup(root)
                if marker in ("alias", "editable"):
                    self.asy_err(f"the closure captures a loan of `{root}` (`{marker}`): loans never cross a pool launch (12.5)", tokens(ck[0])[0], m)
                elif b is not None and known(strip(b.type)) and not self.pool_value(strip(b.type)):
                    self.asy_err(f"the closure captures `{root}` of type {strip(b.type).show()}, which is not Shareable (12.7)", tokens(ck[0])[0], m)
            return
        # launchParallel(future): the async call's arguments
        pool_placement.note_launch(self, m, tok, e, [])
        inner_al = find(e, "argList")
        for a in ([c for c in children(inner_al) if name(c) == "arg"] if inner_al is not None else []):
            ae = find(a, "expr")
            if ae is None:
                continue
            mk = find(ae, "markerExpr")
            pl = self.path_of_expr(ae)
            if mk is not None and tokens(mk)[0].text in ("alias", "editable"):
                self.asy_err(f"`{tokens(mk)[0].text} {pl}` is a loan: loans never cross a pool launch (12.5)", tokens(ae)[0], m)
                continue
            if pl is not None:
                b = env.lookup(root_of(pl))
                if find(ae, "place") is not None:
                    t = strip(self.declared_type(find(ae, "place"), env))
                elif b is not None and "." not in pl:
                    t = strip(b.type)
                else:
                    continue
                if b is not None and b.kind in ("param", "editable") and mk is None and self.is_bearing(t):
                    self.asy_err(f"`{pl}` is a loan parameter: loans never cross a pool launch (12.5)", tokens(ae)[0], m)
                elif mk is None and self.is_bearing(t):           # an unmarked bearing place is a read loan (7.5)
                    self.asy_err(f"`{pl}` is passed by loan: a pool task may not borrow; write `copy {pl}` or `move {pl}` of a Shareable value (12.5)", tokens(ae)[0], m)
                elif known(t) and not self.dc.is_shareable(t):
                    self.asy_err(f"`{pl}` has type {t.show()}, which is not Shareable (12.7)", tokens(ae)[0], m)

    def pool_captures(self, lam, env: Env):
        """The written captures of a lambda at a pool launch, as (name, marker, type): a bare name, a trivial value
        copied, has neither (pool_placement.py)."""
        cl = tree_mod.child(lam, "captureList")
        out = []
        for cap in ([c for c in children(cl) if name(c) == "capture"] if cl is not None else []):
            ck = children(cap)
            if isinstance(ck[0], Token):
                continue
            # a field path (`copy h.n`) captures the field's value, judged by its own type (review findings of 11 December)
            path = [t.text for t in tokens(ck[1]) if t.text != "."]
            b = env.lookup(path[0])
            root = strip(b.type) if b is not None else None
            t = root
            for field in path[1:]:
                d = self.decl_of(t) if isinstance(t, Named) else None
                if d is None or d.kind != "class" or field not in d.fields:
                    # through a record, a tuple or a `Shared` handle the build captures the whole root: judged so (M3)
                    t = root
                    break
                subst = dict(zip(d.type_params, t.args))
                t = strip(self.subst(d.fields[field][0], subst) if subst else d.fields[field][0])
            out.append((".".join(path), tokens(ck[0])[0].text, t))
        return out

    def check_blocking_work(self, arg_types, tok: Token):
        """12.5, 12.7 (D-1612): the pool judges the value that is the blocking work, not only a lambda found inside its
        argument. A lambda written at the launch has its captures judged where it is written (check_pool_launch);
        any other work, a wrapper's result, is proved by the environment proof its value carries through bindings
        and calls: a function that returns a parameter's value, or a closure over it, passes on its argument's."""
        for _, t, e in arg_types:
            core = self.core_expr(e) if e is not None else None
            if core is None or isinstance(core, Token) or name(core) == "lambda" or find(e, "lambda") is None:
                continue                                   # the literal is judged by its captures; no lambda is refused there
            if self.env_proof(t) != frozenset():
                self.asy_err(f"`{self.source_text(e)}` is not the lambda written at the launch, and the environment of the work it gives is not proved Shareable without loans: write the lambda at the launch, with Shareable `move` or `copy` captures (12.5, 12.7)", tokens(e)[0], "launchBlocking")

    def scope_here(self, sname: Optional[str], env: Env) -> Optional[Tuple[str, int]]:
        """The `scope` block of this function that `sname` names, as (name, depth), or None: a scope handle taken as a
        parameter, or a name a later binding shadows, is not one (12.5; X-956)."""
        if sname is None or "." in sname:
            return None
        b = env.lookup(sname)
        t = strip(b.type) if b is not None else None
        if not (isinstance(t, Named) and not t.package and t.name == "Scope" and b.kind == "mut"):
            return None
        depth = next((d for s, d in reversed(self.scope_depths) if s == sname), None)
        return (sname, depth) if depth is not None else None

    def launch_form(self, e, env: Env):
        """`S.launch(…)` or `S.launchBlocking(…)` written whole as `e` on a scope block `S` of this function: (the scope as
        `scope_here` gives it, the method's token, its argument), or None (12.5; X-956)."""
        n = self.core_expr(e) if e is not None else None
        if n is None or isinstance(n, Token) or name(n) != "postfixExpr":
            return None
        kids = children(n)
        if len(kids) != 2 or isinstance(kids[1], Token) or name(kids[1]) != "postfix" or not children(kids[1]):
            return None
        pts, mc = children(kids[0]), children(kids[1])[0]
        if len(pts) != 1 or not isinstance(pts[0], Token) or pts[0].kind != "LOWER" or isinstance(mc, Token) or name(mc) != "methodCall":
            return None
        mtok = tokens(find(mc, "memberName"))[0]
        al = find(mc, "argList")
        args = [c for c in children(al) if name(c) == "arg"] if al is not None else []
        scope = self.scope_here(pts[0].text, env)
        if mtok.text not in ("launch", "launchBlocking") or len(args) != 1 or scope is None:
            return None
        return scope, mtok, find(args[0], "expr")

    def hides_loan(self, t: Type, seen: Optional[Set[str]] = None) -> bool:
        """Can a value of type `t` hold a loan its type does not show (12.5; X-956)? What a future or a task borrows is not
        part of its type, nor what a closure, a `dynamic` value or a type parameter's value holds; a value holding one of
        them anywhere, or a loan, may hold one too."""
        s = strip(t)
        if isinstance(s, Refined):
            return self.hides_loan(s.base, seen)
        if isinstance(s, (LoanT, FnT, DynamicT, TypeParam, Unknown)):
            return True
        if isinstance(s, OptionalT):
            return self.hides_loan(s.inner, seen)
        if isinstance(s, TupleT):
            return any(self.hides_loan(x, seen) for x in s.items)
        if isinstance(s, RecordT):
            return any(self.hides_loan(x, seen) for _, x in s.fields)
        if not isinstance(s, Named):
            return False
        if (not s.package and s.name in ("Future", "Task")) or self.loan_carrying_or_cursor(s) or any(self.hides_loan(a, seen) for a in s.args):
            return True
        d = self.decl_of(s)
        if d is None or d.kind not in ("class", "enum"):
            return False
        seen = set() if seen is None else seen
        if f"{d.module}.{d.name}" in seen:
            return False
        seen.add(f"{d.module}.{d.name}")
        m = dict(zip(d.type_params, s.args))
        parts = [ft for ft, _, _ in d.fields.values()] + [pt for payload in d.variants.values() for _, pt in payload]
        return any(self.hides_loan(self.subst(p, m), seen) for p in parts)

    def launch_problem(self, method: str, arg, env: Env) -> Optional[str]:
        """Why what a launched task's future borrows is not seen at its launch, or None (12.5; X-956). `launch` takes a
        call written there, of a declared function or method, that moves or copies in no value whose type can hide a
        loan; `launchBlocking` takes a lambda written there, whose captures the pool rule already judges (12.7)."""
        core = self.core_expr(arg) if arg is not None else None
        if core is None or isinstance(core, Token):
            return "its argument is not written there"
        if method == "launchBlocking":
            return None if name(core) == "lambda" else f"`{self.source_text(arg)}` is not a lambda written there"
        if call_name_token(arg) is None:
            return f"`{self.source_text(arg)}` is not a call written there"
        for pf in find_all(core, "postfixExpr"):
            ks = children(pf)
            if len(ks) < 2 or isinstance(ks[0], Token) or name(ks[0]) != "primaryExpr" or isinstance(ks[1], Token) or not children(ks[1]):
                continue
            pts, first = children(ks[0]), children(ks[1])[0]
            if len(pts) == 1 and isinstance(pts[0], Token) and pts[0].kind == "LOWER" and isinstance(first, Token) and first.text == "(" \
                    and env.lookup(pts[0].text) is not None:
                return f"it calls `{pts[0].text}`, a function value"
            b = env.lookup(pts[0].text) if len(pts) == 1 and isinstance(pts[0], Token) else None
            if b is not None and isinstance(strip(b.type), Named) and strip(b.type).name == "Scope" and not strip(b.type).package and not isinstance(first, Token) \
                    and name(first) == "methodCall" and tokens(find(first, "memberName"))[0].text in ("launch", "launchParallel", "launchBlocking"):
                return f"it takes a task launched on `{pts[0].text}`, which the scope bounds"
        moved = []
        for mk in find_all(core, "markerExpr"):
            pl = find(mk, "place")
            if pl is not None and tokens(mk)[0].text in ("move", "copy"):
                moved.append((tokens(mk)[0].text, tokens(pl)[0].text))
        for cap in find_all(core, "capture"):
            ck = children(cap)
            if len(ck) >= 2 and not isinstance(ck[0], Token) and tokens(ck[0])[0].text in ("move", "copy"):
                moved.append((tokens(ck[0])[0].text, tokens(ck[1])[0].text))
        for word, root in moved:
            b = env.lookup(root)
            if b is not None and self.hides_loan(b.type):
                return f"it {'moves' if word == 'move' else 'copies'} `{root}` ({strip(b.type).show()}), and what that holds is not seen here"
        return None

    def check_detach(self, al, env: Env, receiver: Optional[str]):
        """12.5 (D-1123; X-956): `detach` takes a task out of the scope that bounds the loans its future holds, so the
        task outlives them: a detached task's future holds no loan, as a pool launch's does not. What a future borrows is
        not part of its type, so `detach` takes a task where it is launched, for its future to be seen: the launch
        written there, or an immutable `let` that one initialised on the same scope; anything else is E-ASY-003. A
        capability is the one loan allowed: only the entry `main` has a `Supervisor`, and its activation joins its
        detached tasks before it ends, so a capability outlives every task that borrows it (4.6, 11.6; X-955)."""
        args = [c for c in children(al) if name(c) == "arg"] if al is not None else []
        e = find(args[0], "expr") if args else None
        if e is None:
            return
        here = self.scope_here(receiver, env)
        form = self.launch_form(e, env)
        task, loans = None, []
        if form is not None:
            scope, mtok, arg = form
            problem = f"it is launched on another scope than `{receiver}`" if scope != here else self.launch_problem(mtok.text, arg, env)
            loans = self.launch_loans.get((mtok.line, mtok.col), [])
        else:
            core = self.core_expr(e)
            path = self.path_of_expr(e)
            moved = core is not None and not isinstance(core, Token) and name(core) == "markerExpr" and tokens(core)[0].text == "move"
            b = env.lookup(path) if moved and path is not None and "." not in path else None
            launched = b.launched if b is not None and b.kind == "let" else None
            if launched is None:
                problem = f"`{self.source_text(e)}` is neither a launch written there nor an immutable `let` that one initialised"
            elif launched[0] != here:
                problem = f"`{path}` was launched on another scope than `{receiver}`"
            else:
                problem, task = launched[1], path
                loans = [l for l in self.own.loans if l.holder == path]
        if problem is not None:
            self.asy_err(f"detach a task where it is launched, so what its future borrows is seen: {problem} (12.5)", tokens(e)[0], "detach")
            return
        def capability(name: str) -> bool:
            b = env.lookup(name)
            t = strip(b.type) if b is not None else None
            return isinstance(t, Named) and not t.package and t.name in CAPABILITY_TYPES
        held = sorted({root_of(l.owner) for l in loans if root_of(l.owner) != task and not capability(root_of(l.owner))})
        if held:
            names = ", ".join(f"`{h}`" for h in held)
            what = f"`{task}`" if task is not None else "the task"
            self.asy_err(f"{what} is detached, so it leaves its scope and may outlive what its future borrows ({names}): a detached task's future holds no loan; pass it owned values, a `Shared` handle by `retain()` (12.5)", tokens(e)[0], "detach")

    def shape_err(self, msg: str, tok: Token, shape: str, alternative: str):
        """7.10 / C.2: an ownership shape with no safe lowering is rejected, never lowered with unsafe or erasure."""
        self.rec("E-OWN-090", f"{msg}; alternative: {alternative} (C.2)", "LANG-07-09", tok, {"lowering_row": f"C.2: {shape}"})

    def check_shared_shape(self, args_types, al, env: Env, tok: Token, what: str):
        """`Shared.create` / `Mutex.create`: a loan, a view or a `fn mut` closure cannot be stored (C.2)."""
        for t, e in args_types:
            self.check_stored_type(t, tokens(e)[0], True)
            if isinstance(strip(t), FnT) and strip(t).kind == "fn mut":
                self.shape_err(f"a `fn mut` closure escapes into {what}", tokens(e)[0], f"fn mut in {what}", "a Mutex around the state and a `fn` closure")

    def def_err(self, code: str, msg: str, tok: Token, statement: str, rule: str = "LANG-12-01"):
        self.rec(code, msg, rule, tok, {"offending_statement": statement, "rule_reference": "12.1"})

    def defer_stmt(self, inner, env: Env):
        """12.1: a deferred block is typed at registration with `return`/`fail`/`give`/`break`/`continue`/`await`
        rejected (E-DEF-001); the places it names must stay initialised until the block exits (E-DEF-002)."""
        blk = find(inner, "block")
        roots = {n for n in lower_names(tokens(blk)) if env.lookup(n) is not None}   # the bindings the defer names, in holes too
        tok = direct_tokens(inner)[0]
        for r in sorted(roots):
            b = env.lookup(r)
            h = self.own.holders.get(r)
            if b is None or getattr(b, "depth", None) != self.depth:
                continue
            # a binding of this block that holds a loan, whole (`let r = alias p`, a `from` result) or inside an optional,
            # a tuple or a record (`let t = xs.get(0)`): the loan has ended when the deferred block runs (12.1; D-364)
            whole = h is not None and h.holder == r
            if whole or self.holds_loan(b.type) or any(l.holder == r for l in self.own.loans):
                self.own_err("E-OWN-052", f"`{r}` holds a loan that ends when this block exits, before its deferred block runs; the defer may not use it (12.1)", tok, r, "loan ended before the defer", "LANG-07-04")
        self.deferred.append((self.depth, roots, tok))
        self.defer_bodies.append((self.depth, blk))
        # D-75: the body runs at every exit of the enclosing block, after any of the statements that follow. It is
        # checked from the registration state without the facts of every place those statements (later defers included)
        # assign or loan exclusively, and its own effects do not happen here: they happen at the block's exit.
        rest = list(self.block_rest)
        saved_facts = self.facts
        self.facts = saved_facts.copy()
        for st in rest:
            for p in self.assigned_places(st):
                self.facts.invalidate(p)
        self.defer_depth += 1
        saved_try = self.in_try
        saved_own = self.own
        self.own = saved_own.copy()
        self.own.end_block(self.depth)          # the block's own loans end before its defers (12.1, X-754)
        self.in_try = True                     # `fail` forms are E-DEF-001 here, not E-ERR-001
        prior_cancel = self.eff.cancels, self.eff.cancel_params
        self.eff.cancels, self.eff.cancel_params = False, set()
        try:
            self.walk_block(blk, env)
            self.defer_cancellations[id(blk)] = (self.eff.cancels, frozenset(self.eff.cancel_params))
            # its captures happen where it runs, at the exits of the block, not here (12.1, 13; D-1449)
            self.defer_captures[id(blk)] = {f: (state, self.capture_tokens.get(f)) for f, state in self.own.captured.items() if f not in saved_own.captured}
        finally:
            self.eff.cancels |= prior_cancel[0]
            self.eff.cancel_params |= prior_cancel[1]
            self.in_try = saved_try
            self.defer_depth -= 1
            self.facts = saved_facts
            self.own = saved_own

    def live_at_cancellation(self, t, origin, path, tok, what, cancellation):
        """A value owned by the enclosing activation while a defer or hook runs."""
        definite, parameters = cancellation
        if not (definite or parameters) or not self.is_linear(t):
            return
        if self.has_free(t):
            self.eff.cancel_guards.add((t, definite, frozenset(parameters)))
        elif not self.dc.implements(strip(t), "Abandonable"):
            self.obl_err("E-OBL-005", f"the linear value in `{path}` is live across `{what}`, which may unwind the function, and its type is not Abandonable", tok, f"{origin.line}:{origin.col}", path, "LANG-06-09")

    def deferred_cancellation(self, min_depth, tok, env, result=None):
        """Judge each registered defer against the exit state, including the outgoing value."""
        for depth, blk in reversed(self.defer_bodies):
            if depth < min_depth:
                continue
            cancellation = self.defer_cancellations.get(id(blk), (False, frozenset()))
            if not any(cancellation):
                continue
            for path, (origin, _) in self.own.obligations.items():
                t = env.get(path)
                if t is not None:
                    self.live_at_cancellation(t, origin, path, tok, "defer", cancellation)
            if result is not None:
                self.live_at_cancellation(result, tok, "exit value", tok, "defer", cancellation)

    def obl_err(self, code: str, msg: str, tok: Token, origin: str, path: str, rule: str = "LANG-10-01"):
        self.rec(code, msg, rule, tok, {"obligation_origin": origin, "unconsumed_path": path})

    def interface_argument(self, m: str, iface: str, s: Type, al, env: Env, mtok: Token, where: str):
        """A written `equals`, `compare`, `hash`, `display` or `encode` that the receiver has by derivation or by a
        built-in implementation is its interface's method, and its argument is judged by that method's declared
        parameter, as any call's are (5.8, 6.10): one argument, under the parameter's label where one is written
        (E-TYP-130, as any call), of the parameter's type with `Self` the receiver's own (`Box[Int].equals(123)` compared
        a box with an integer on two backends and did not build natively; D-3063), with the marker its mode asks
        (`editable b` for `display`'s builder). `p.display(1, 2, 3)` and `p.equals(bogusName: q)` failed at run time
        (D-3101)."""
        idecl = self.dc.interface_decl(iface)
        isig = idecl.methods.get(m) if idecl is not None else None
        args = self.arg_nodes(al)
        if isig is None or len(isig.params) != 1:
            self.infer(al, env) if al is not None else None
            return
        pname, ptype, pmode = isig.params[0]
        want = self.subst(ptype, {"Self": s})
        e = self.arg_expr(args[0]) if len(args) == 1 else None
        if e is None:
            shown = diagnostic_types(want)[0]
            self.typ("E-TYP-040", f"`{m}` takes one argument, `{pname}: {'editable ' if pmode == 'editable' else ''}{shown}`; this call passes {len(args)}", mtok, shown, str(len(args)), m)
            self.infer(al, env) if al is not None else None
            return
        ts = direct_tokens(args[0])
        if ts and ts[0].kind == "LOWER" and len(ts) > 1 and ts[1].text == ":" and ts[0].text != pname:
            self.typ("E-TYP-130", f"{where} has no parameter `{ts[0].text}`", ts[0], pname, ts[0].text, ts[0].text, "LANG-05-09")
            self.infer(e, env)
            return
        self.arg_mode = pmode
        t = self.infer(e, env, want)
        self.arg_mode = None
        self.lending = not self.moved_place(e)      # an argument lent for the call, as any read parameter's (X-883)
        self.lending_place = self.lending and self.path_of_expr(e) is not None
        self.expect(t, want, tokens(e)[0], f"argument `{pname}`")
        self.lending = self.lending_place = False
        self.check_arg_marker(e, pname, pmode, t, tokens(e)[0], env)

    def check_list_at_copy(self, elem: Type, tok: Token):
        """D-2980 (6.11): `List.at` hands back an owned copy of an element it only reads, as `Array.filled` copies its
        value, so the element type is Copyable: never linear, never `dynamic I`, never a type parameter without
        `T implements Copyable`. Reading by loan is `get(i)`, or an index proved in range (6.7)."""
        if self.is_linear(elem) or not self.dc.is_copyable(strip(elem)):
            shown = diagnostic_types(elem)[0]
            self.typ("E-TYP-090", f"List.at hands back a copy of the element, so the element type must be Copyable; {shown} is not (6.11): "
                     "read the element by loan with `get(i)`, or with an index `xs[i]` proved in range (6.7)", tok, "Copyable", shown, "List.at", "LANG-06-10")

    def is_linear(self, t: Type) -> bool:
        s = strip(t) if not isinstance(t, LoanT) else None
        if s is None:
            return False
        if isinstance(s, TypeParam):
            return self.dc.is_linear(s)     # a `T` its signature declares `T: linear` (6.12); `known` is false for a type parameter
        return self.dc.is_linear(s)

    def obligate(self, path: str, tok: Token):
        self.own.obligations[path] = (tok, self.depth)

    def optional_consume(self, path):
        for obligations, tok in self.optional_scopes:
            if path in obligations and self.own.obligations.get(path) == obligations[path]:
                origin = obligations[path][0]
                self.obl_err("E-OBL-001", "an argument of `?.` must not consume an existing obligation: test the receiver for null (`if c != null` or `if let present(x) = c`) and call in the present branch", tok, f"{origin.line}:{origin.col}", path)

    def consume(self, path: Optional[str]):
        if path is not None:
            self.optional_consume(path)
            self.own.obligations.pop(path, None)

    # ---- cleanup charged at the exits that may still own it (R5, X-822) ----------------------------------------
    INERT_WORDS = frozenset({"let", "mut", "return", "move", "if", "else", "give", "null", "present", "true", "false"})
    INERT_PUNCT = frozenset({"(", ")", ",", ":", "{", "}", "="})

    def defer_drop(self, name_: str, t: Type, tok: Token, depth: int):
        """An owned binding of the function body: its cleanup is charged at the end of the function, and only when an
        exit, an unwind or a statement that may run code or unwind is reached while it may still be owned. Bindings of
        lambdas, deferred blocks, hooks and every other activation are charged where they are made, as before."""
        if self.drops is None or self.lambda_kind or self.defer_depth or "hook" in self.ctx:
            self.charge_drop(t, tok)
            return
        key = (name_, tok.line, tok.col) if tok is not None else (name_, 0, 0)
        self.drops["pending"][key] = (t, tok)
        if self.drop_runs_code(t):
            self.drops["runs"].add(key)
        self.report_drop_overflow(tok)
        self.own.cleanups[name_] = (key, depth)

    def drop_risk(self, _node):
        """Every binding that may still be owned here may be dropped here, and so may every value an enclosing
        statement has moved into a temporary it has not handed on yet."""
        if self.drops is not None:
            for key, _ in self.own.cleanups.values():
                self.drops["hit"].add(key)
            for keys in self.drops["stack"]:
                self.drops["hit"].update(keys)

    def drop_exit(self, min_depth: int):
        """An exit drops the bindings of the blocks it leaves that may still be owned. A destroyed value's cleanup
        is code too: when one may run, every other owned binding and value in flight may be dropped by an unwind."""
        if self.drops is None:
            return
        runs = False
        for p, (key, d) in list(self.own.cleanups.items()):
            if d >= min_depth:
                self.drops["hit"].add(key)
                runs = runs or key in self.drops["runs"]
                del self.own.cleanups[p]
        if runs:
            self.drop_risk(None)

    def drop_runs_code(self, t: Type, seen=frozenset()) -> bool:
        """Whether destroying a value of type `t` may run code: a cleanup, an environment or a future of its own, or
        a type the analysis cannot see into (a `dynamic I` value's class is one; D-956)."""
        if isinstance(t, LoanT):
            return False
        if not seen:
            try:
                hit = self.drop_code_cache.get(t)
            except TypeError:
                hit = None
            if hit is not None:
                self.drop_overflows.extend(self.drop_overflow_of.get(t, ()))   # each use reports it (D-2562)
                return hit
            before = len(self.drop_overflows)
            r = self.drop_runs_code(t, frozenset({None}))
            try:
                self.drop_code_cache[t] = r
                self.drop_overflow_of[t] = list(self.drop_overflows[before:])
            except TypeError:
                pass
            return r
        s = strip(t)
        if isinstance(s, (TypeParam, FnT, DynamicT)) or futures.is_future(s) or not known(s):
            return True
        if isinstance(s, OptionalT):
            return self.drop_runs_code(s.inner, seen)
        if isinstance(s, TupleT):
            return any(self.drop_runs_code(x, seen) for x in s.items)
        if isinstance(s, RecordT):
            return any(self.drop_runs_code(x, seen) for _, x in s.fields)
        if not isinstance(s, Named) or s in seen:
            return False
        if past_budget(s, seen):
            self.drop_overflows.append((s, "destroying"))      # reported where a token is (D-2562); it may run code, unseen
            return True
        seen = seen | {s}
        if any(self.drop_runs_code(x, seen) for x in s.args):
            return True
        cd = self.decl_of(s)
        if cd is None:
            return False
        if cd.has_cleanup or (cd.module == "fortis.host" and cd.name == "File"):
            return True
        sub = self.dc.type_substitution(cd, s)
        parts = [ft for ft, _, _ in cd.fields.values()] + [ft for fields in cd.variants.values() for _, ft in fields]
        if cd.alias is not None:
            parts.append(cd.alias)
        return any(self.drop_runs_code(self.subst(ft, sub), seen) for ft in parts)

    def settle_drops(self):
        """Charge, in registration order, the cleanup of every binding some exit may have dropped (X-822)."""
        frame, self.drops = self.drops, None
        if frame is None:
            return
        for key, _ in self.own.cleanups.values():
            frame["hit"].add(key)
        for key, (t, tok) in frame["pending"].items():
            if key in frame["hit"]:
                self.charge_drop(t, tok)

    def inert_tokens(self, ts) -> bool:
        """The tokens run no code and cannot unwind: local names, plain literals, `move`, `if`, `return`, simple `let`
        statements and constructors of classes whose construction runs nothing but the given values (X-822). Anything
        else (a call, an operator, a member, an interpolation, a pattern) may run user code, which may reach
        `checkpoint()` and unwind (12.4), or may bind parts its owner was charged for."""
        for i, t in enumerate(ts):
            if t.kind in ("NL", "INT", "FLOAT"):
                continue
            if t.kind == "LOWER":
                if self.table.get(t.text) is not None:
                    return False              # a module-level name, not a local binding
                continue
            if t.kind == "STR":
                if "${" in t.text:
                    return False
                continue
            if t.kind == "KW":
                if t.text not in self.INERT_WORDS:
                    return False
                if t.text == "let" and i > 0 and ts[i - 1].kind != "NL" and ts[i - 1].text != "{":
                    return False              # `if let`: a pattern binding, not a statement of its own
                continue
            if t.kind == "UPPER":
                continue
            if t.kind == "PUNCT" and t.text in self.INERT_PUNCT:
                if t.text == "(" and i > 0:
                    prev = ts[i - 1]
                    if prev.kind == "KW" and prev.text == "present":
                        continue
                    if prev.kind == "UPPER" and not (i > 1 and ts[i - 2].text == ".") and self.inert_constructor(prev.text):
                        continue
                    if prev.kind == "PUNCT" and prev.text in ("(", ",", "=", ":"):
                        continue
                    if prev.kind == "KW" and prev.text in ("return", "give", "move", "if"):
                        continue
                    return False
                continue
            return False
        return True

    def inert_constructor(self, cname: str) -> bool:
        d = self.table.get(cname)
        if d is None or d.kind != "class" or d.requires or "validate" in d.methods:
            return False
        return not any(has_default for _, _, has_default in d.fields.values())

    def inert_statement(self, st) -> bool:
        ts = tokens(st)
        words = [t for t in ts if t.kind != "NL"]
        if not words:
            return True
        head = words[0].text
        if head == "let":
            rest = words[2:] if len(words) > 1 and words[1].text == "mut" else words[1:]
            if len(rest) < 2 or rest[0].kind != "LOWER" or rest[1].text not in ("=", ":"):
                return False                  # a pattern binds parts whose cleanup its owner was charged for
        elif head == "if":
            if len(words) > 1 and words[1].text == "let":
                return False
        elif head not in ("return", "give"):
            return False
        return self.inert_tokens(ts)

    def report_open(self, min_depth: int, where: str):
        """Every obligation at or below min_depth that is still open when the block (or function) exits."""
        self.drop_exit(min_depth)
        for p, (tok, d) in list(self.own.obligations.items()):
            if p in self.catch_bound and min_depth == 0:
                self.discharges.append({"line": tok.line, "kind": "catch left by return/fail/Never"})   # discharged (10.4)
                self.eff.add("recovers", "proved", tok)
                del self.own.obligations[p]
                continue
            if d >= min_depth:
                self.obl_err("E-OBL-001", f"the linear value in `{p}` is dropped {where} without being consumed (or fail, or recover, catch, match, report, move)", tok, f"{tok.line}:{tok.col}", p)
                del self.own.obligations[p]

    def linear_loop_exit(self, min_depth: int, tok: Token, what: str, unwind: bool = False):
        for depth, item in self.linear_loops:
            if depth >= min_depth:
                self.obl_err("E-OBL-005" if unwind else "E-OBL-001",
                             f"`{what}` may leave unvisited linear elements in the consuming loop binding `{item.text}`; finish the loop and consume every item (5.3)",
                             tok, f"{item.line}:{item.col}", f"remainder of {item.text}", "LANG-06-09" if unwind else "LANG-10-01")

    def consume_caught(self, p: str, what: str) -> str:
        """The correction for a caught failure still live at `what` (E-OBL-005). A `pure` function cannot `report`
        (io, 11.2), and a chained `annotate` keeps the caught failure's identities, which a closed `fails` may not
        list (E-EFF-060), so there the failure is consumed by matching it, the new `fail` in the arm (10.5; D-926)."""
        if self.current_pure and what in ("fail", "or fail"):
            return f"a `pure` function cannot `report {p}`, so consume it with `match move {p} {{ otherwise => ... }}` and write the `{what}` in that arm, in a function declared `recovers` (the arm discharges it; D-979)"
        return f"write `report {p}` before the `{what}`, or chain it with `fail annotate(move {p}, \"...\")`"

    def unwind_point(self, tok: Token, what: str, env: Env, keep: Optional[str] = None, cancellation=None):
        """A point the function may leave by unwinding (`or fail`, `fail`, cancellation at `await`, 12.4): an
        open linear value is abandoned when Abandonable, otherwise it has no consumer (E-OBL-005)."""
        loops = self.linear_loops
        if cancellation is not None:
            self.linear_loops = []
            for depth, item in loops:
                t = env.get(item.text)
                if t is not None and self.has_free(t):
                    self.eff.cancel_guards.add((Named("List", (t,)), cancellation[0], cancellation[1]))
                else:
                    self.linear_loops.append((depth, item))
        self.linear_loop_exit(0, tok, what, unwind=True)
        self.linear_loops = loops
        self.drop_risk(None)                  # unwinding drops every owned binding (X-822)
        if cancellation is not None or what == "await":
            definite, parameters = cancellation if cancellation is not None else (True, frozenset())
            for t, _origin, _depth, linear, _core, tag in self.in_flight:
                if linear and self.has_free(t) and not self.typing_failed(tag):
                    self.eff.cancel_guards.add((t, definite, parameters))
        self.leave_flight(tok, what, env, unwind=True)   # and every fresh operand not handed on yet (11.3; D-881, D-933)
        for p, (tok0, d) in list(self.own.obligations.items()):
            if p == keep:
                continue
            if p in self.catch_bound:
                # a caught failure is consumed by `report`, `fail`, `move` or `match` (10.4): leaving the handler by
                # another failure would lose it, as a match arm's failure binding would (12.4, D-904)
                self.obl_err("E-OBL-005", f"the failure caught in `{p}` is live at `{what}`, which may leave the handler without consuming it: {self.consume_caught(p, what)} (10.4)", tok, f"{tok0.line}:{tok0.col}", p, "LANG-06-09")
                continue
            t = env.get(p) if "." not in p else None
            if (cancellation is not None or what == "await") and t is not None and self.has_free(t):
                definite, parameters = cancellation if cancellation is not None else (True, frozenset())
                self.eff.cancel_guards.add((t, definite, parameters))
                continue
            if t is not None and known(strip(t)) and self.dc.implements(strip(t), "Abandonable"):
                continue                      # abandoned on the unwind path; a normal exit must still consume it
            if what == "await":
                self.obl_err("E-OBL-005", f"the linear value in `{p}` is live across `await`, a cancellation point, and its type is not Abandonable", tok, f"{tok0.line}:{tok0.col}", p, "LANG-06-09")
            else:
                self.obl_err("E-OBL-005", f"the linear value in `{p}` is live across `{what}`, which may unwind the function, and its type is not Abandonable", tok, f"{tok0.line}:{tok0.col}", p, "LANG-06-09")

    def report_half(self):
        for p, tok in self.own.half:
            self.obl_err("E-OBL-001", f"the linear value in `{p}` is consumed on one path only; every path must consume it", tok, f"{tok.line}:{tok.col}", p)
        self.own.half = []

    def join_conditional(self, skip: Owners):
        """A conditional operand may not run: the right of `&&` / `||` / `??`, or an `or recover` / `catch`
        handler (LR 5.7, 10.2). Join its ownership with the path that skips it and report a consume that
        happened on only one of them (LR 7.4, 10.1). The operand was typed in the post-left state, so a
        second move is still seen. Reservations belong to the call being typed, not to this path join.
        `Owners.join` drops an earlier half, so this reports immediately: a later `if` or `match` must not
        be the only place a one-sided consume is noticed, and must not report it twice."""
        reservations = self.own.reservations
        self.own = skip.join(self.own)
        self.own.reservations = reservations
        self.report_half()

    def holder_chain(self, path: str) -> Set[str]:
        """The loan-holding bindings a path goes through: the binding itself and the parents it is a path to."""
        chain, cur = set(), root_of(path)
        while cur and cur not in chain:
            chain.add(cur)
            h = self.own.holders.get(cur)
            cur = (h.parent or root_of(h.owner)) if h is not None and (h.parent or root_of(h.owner)) != cur else None
        return chain

    def foreign_loans(self, path: str) -> List:
        """The active loans of `path`'s owner held by other bindings. A loan drawn through a read path (an item a
        cursor's `next()` lent, 7.6) is the owner's, not the path's: using the path itself leaves it alone (D-348)."""
        chain = self.holder_chain(path)
        return [l for l in self.own.active(path) if l.holder is not None and l.holder not in chain and l.via not in chain]

    def mutation_receiver(self, typ):
        """Resolve a field receiver, independently of how a write obtained its place (X-992)."""
        typ = self.subst(typ, self.storage_substitution)
        seen = set()
        while True:
            if isinstance(typ, (OptionalT, LoanT)):
                typ = typ.inner
            elif isinstance(typ, Refined):
                typ = typ.base
            elif isinstance(typ, Named) and not typ.package and typ.name == "Shared" and typ.args:
                typ = typ.args[0]
            else:
                decl = self.decl_of(typ)
                if decl is None or decl.kind != "type" or decl.alias is None:
                    return typ
                key = (decl.type_identity or decl.module, decl.name)
                if key in seen: return typ
                seen.add(key)
                typ = self.subst(decl.alias, self.recv_subst(typ, decl))

    def field_write_forbidden(self, typ, member, tok):
        """Bounds do not promise writable fields; never treat an abstract receiver as permission."""
        decl = self.decl_of(typ)
        if decl is not None and decl.model_key == member:
            model = decl.name
            message = f"model {model} key `{member}` is fixed at construction and cannot be assigned, lent editable or moved out"
        elif decl is None or member not in decl.fields:
            model = typ.show()
            message = f"field `{member}` of {model} is not proved writable: an abstract or unresolved receiver may hold a model key; use a bound's method with a checked implementation"
        else:
            return False
        self.rec("E-DATA-007", message, "PLAT-05-01", tok, {"model": model, "entry": member, "candidates": []})
        return True

    def model_key_write(self, path, tok, env):
        """Every field on a mutating place is checked on its resolved receiver (X-992)."""
        parts = path.split(".")
        binding = env.lookup(parts[0])
        typ = self.self_type if parts[0] == "self" else binding.type if binding else None
        for part in parts[1:]:
            if typ is None: return False  # an earlier name/type diagnostic owns this invalid path
            typ = self.mutation_receiver(typ)
            if part.startswith("["):
                if isinstance(typ, TupleT) and part[1:-1].isdigit() and int(part[1:-1]) < len(typ.items):
                    typ = typ.items[int(part[1:-1])]
                elif isinstance(typ, Named) and not typ.package and typ.name in ("List", "Array", "FixedList", "ListView") and typ.args:
                    typ = typ.args[0]
                elif isinstance(typ, Named) and not typ.package and typ.name in ("Map", "OrderedMap", "FixedMap") and len(typ.args) >= 2:
                    typ = typ.args[1]
                else:
                    typ = Unknown("element")
                continue
            if isinstance(typ, RecordT):
                typ = dict(typ.fields).get(part)
                continue
            if self.field_write_forbidden(typ, part, tok): return True
            decl = self.decl_of(typ) if typ is not None else None
            if decl is None: return False
            field = decl.fields.get(part)
            typ = self.subst(field[0], self.recv_subst(typ, decl)) if field else None
        return False

    def use_place(self, path: str, tok: Token, how: str, env: Env):
        """A use of a place: how in read | write | move | alias | editable | copy. Sets use_ok."""
        self.use_ok = True
        if path is None:
            return
        binding = env.lookup(root_of(path))
        if how == "move" and binding is not None and binding.hook_borrow_only:
            self.asp_err("an aspect hook cannot consume its target parameter", tok,
                         "a loan of the target parameter", "consumption", binding.hook_place)
            self.use_ok = False
            return
        if how in ("write", "editable", "move") and self.model_key_write(path, tok, env):
            self.use_ok = False
            return
        if self.own.is_moved(path) and not (how == "write" and "." not in path):
            self.own_err("E-OWN-020", f"`{path}` was moved and is used again ({how})", tok, path, "use after move")
            self.use_ok = False
            return
        if how == "move":
            self.optional_consume(path)
        kind = self.binding_kind(path, env)
        if kind == "capture-probe":
            self.capture_uses.append((path, how, tok))
        if how in ("read", "copy"):
            l = next((x for x in self.foreign_loans(path) if x.mode == "editable"), None)
            if l is not None:
                self.own_err("E-OWN-011", f"`{path}` is suspended while `{l.holder}` holds an exclusive loan of `{l.owner}`", tok, path, f"exclusive loan held by {l.holder}", "LANG-07-05", f"until the end of {l.holder}'s block")
                self.use_ok = False
            return
        if how == "alias":
            l = next((x for x in self.foreign_loans(path) if x.mode == "editable"), None)
            if l is not None:
                self.own_err("E-OWN-010", f"read loan of `{path}` while `{l.holder}` holds an exclusive loan of `{l.owner}`, which freezes the owner", tok, path, f"exclusive loan held by {l.holder}", "LANG-07-05", f"until the end of {l.holder}'s block")
                self.use_ok = False
            return
        if how == "editable":
            if not self.editable_root(path, env):
                self.own_err("E-OWN-001", f"`editable {path}` needs a root that is a `let mut`, an `editable` parameter or an exclusive loan", tok, path, "editable on an immutable root", "LANG-07-01")
                self.use_ok = False
                return
            for l in self.foreign_loans(path):
                self.own_err("E-OWN-010", f"exclusive loan of `{path}` while `{l.holder}` holds a {l.mode} loan of `{l.owner}`", tok, path, f"{l.mode} loan held by {l.holder}", "LANG-07-05", f"until the end of {l.holder}'s block")
                self.use_ok = False
                return
            return
        if how == "write":
            # a view binding that an assignment gave its loan is given another view: what it lends is its owner's, so
            # the write replaces the binding's value and writes nothing it lends (D-3070)
            replaced = "." not in path and root_of(path) in self.assigned_views and root_of(path) in self.own.holders
            for l in [] if replaced else self.foreign_loans(path):
                self.own_err("E-OWN-011", f"`{path}` is assigned while `{l.holder}` holds a {l.mode} loan of `{l.owner}`", tok, path, f"{l.mode} loan held by {l.holder}", "LANG-07-05", f"until the end of {l.holder}'s block")
                self.use_ok = False
                return
            if root_of(path) in self.own.holders and "." not in path and kind not in ("param", "editable", "owned"):
                # a binding that holds a standard cursor owns the cursor value (7.7), so it may be reassigned: the
                # old cursor's stored loan ends on this path (7.9) and the assignment attaches the new value's loan
                # to the binding (D-401)
                # so may a view binding whose loan an assignment gave it (D-3070): it held no loan before, and assigning
                # it again was accepted then
                if not self.cursor_type(env.get(root_of(path))) and root_of(path) not in self.assigned_views:
                    self.own_err("E-OWN-011", f"`{path}` holds a loan and cannot be reassigned", tok, path, "loan-holding binding", "LANG-07-05")
                    self.use_ok = False
            return
        if how == "move":
            for d_depth, roots, dtok in self.deferred:
                if root_of(path) in roots and d_depth <= self.depth:
                    self.def_err("E-DEF-002", f"`{path}` is moved out after the defer at line {dtok.line} names it; a deferred block's places must be initialised at every exit (12.1)", tok, f"move {path}")
            if "." in path and root_of(path) not in self.own.holders and kind not in (None,):
                self.own_err("E-OWN-040", f"partial move of `{path}` out of `{root_of(path)}`, which still owns the rest; move the whole binding or restructure", tok, path, "partial move", "LANG-07-01")
                self.use_ok = False
                return
            if kind in ("param", "editable") and root_of(path) in self.own.holders:
                # a field of the loan too: the parameter owns nothing, so nothing in it can be moved out (D-33)
                self.own_err("E-OWN-001", f"`move {path}`: a plain or editable parameter holds a loan and owns nothing to move; take it `owned`", tok, path, "move of a loan-holding parameter", "LANG-07-06")
                self.use_ok = False
                return
            if kind == "capture-move" and self.lambda_kind and self.lambda_kind[-1] != "fn once":
                self.rec("E-FUN-010", f"this `{self.lambda_kind[-1]}` lambda moves its capture `{root_of(path)}` out: declare it `fn once`", "LANG-08-02", tok, {"violation": "move out of a capture", "capture_span": root_of(path), "use_span": path})
                if self.lambda_fn_toks:               # fortisc's correction (D-1895): `fn mut` becomes `fn once`
                    fnt, mutt = self.lambda_fn_toks[-1]
                    at, text = (mutt, "once") if mutt is not None else (fnt, "fn once")
                    self.records[-1]["correction"] = {"kind": "strengthen the closure kind", "edits": [{
                        "file": self.dc.file, "line": at.line, "column": at.col, "end_line": at.line,
                        "end_column": at.col + len(at.text), "replacement": text}]}
                self.use_ok = False
                return
            if kind in ("capture-alias", "capture-editable"):
                self.own_err("E-OWN-001", f"`move {path}`: an `{kind[8:]}` capture is a loan and owns nothing to move", tok, path, "move of a loan capture", "LANG-08-02")
                self.use_ok = False
                return
            if kind in ("pattern-loan", "for") and root_of(path) in self.own.holders:
                written = self.if_let_loans.get(root_of(path)) if kind == "pattern-loan" else None
                if written is not None:
                    form, x, place = written
                    self.own_err("E-OWN-001", f"`move {path}`: a binding of `{form} present({x}) = {place}` is a read loan; use `{form} present({x}) = move {place}` to own it (5.2)", tok, path, "move of a loaned binding", "LANG-09-06")
                else:
                    self.own_err("E-OWN-001", f"`move {path}`: a binding of `match p` or `for x in p` is a read loan; use `match move p` / `for x in move p` to own it (9.8)", tok, path, "move of a loaned binding", "LANG-09-06")
                self.use_ok = False
                return
            for l in self.foreign_loans(path):
                self.own_err("E-OWN-011", f"`{path}` is moved while `{l.holder}` holds a {l.mode} loan of `{l.owner}`", tok, path, f"{l.mode} loan held by {l.holder}", "LANG-07-05", f"until the end of {l.holder}'s block")
                self.use_ok = False
                return
            return

    def reserve(self, path: str, mode: str, tok: Token):
        """5.7 step 1: a marked or implicitly loaned argument reserves its place; a later argument that moves,
        assigns or exclusively loans a reserved place breaks the reservation (E-OWN-012)."""
        owner = self.own.owner_path(path)
        if mode in ("move", "editable"):
            for rp, rm in self.own.reservations + [r for level in self.res_stack for r in level]:
                reserved_owner = self.own.owner_path(rp)
                if overlaps(reserved_owner, owner) or overlaps(owner, reserved_owner):
                    self.own_err("E-OWN-012", f"argument `{mode} {path}` breaks the reservation of `{rp}` ({rm}) taken by an earlier argument of this call", tok, path, f"reservation of {rp}", "LANG-07-04")
                    return
        # Activation must retain the actual holder: moving a loan-bearing value
        # does not move its owner, and a cursor's editable loan is of the cursor.
        self.own.reservations.append((path, mode))

    def activate(self, tok: Token, carries: bool, env: Env, keep: Optional[Dict[int, str]] = None):
        """5.7 step 2: reservations become loans at once; conflicts among them or with active loans are reported.
        Step 4: the loans end when the call returns unless the result carries them. A result that holds a loan inside
        an optional, a tuple or a record (`(alias T from self)?`) keeps, for each reservation `keep` names (the
        argument it is `from`), a loan of the mode it declares, carried `nested` to the binding that receives it (D-348)."""
        res, self.own.reservations = self.own.reservations, []
        added = []
        kept = []
        for i, (path, mode) in enumerate(res):
            if mode == "move":
                self.own.move(path)
                continue
            lmode = "editable" if mode == "editable" else "alias"
            for other, omode in res:
                if other is not path and (overlaps(other, path) or overlaps(path, other)) and (lmode == "editable" or omode in ("editable", "move")):
                    self.own_err("E-OWN-010", f"the call takes a {lmode} loan of `{path}` and a {omode} of `{other}` at once", tok, path, f"{omode} of {other}", "LANG-07-05")
            added.append(self.own.add_loan(path, lmode, None, self.depth, tok.line))
            if keep and i in keep:
                kept.append((path, keep[i]))
        if carries:
            self.carried += added
            return
        for l in added:
            if l in self.own.loans:
                self.own.loans.remove(l)
        for path, mode in kept:
            # the kept loan has the mode the result declares (7.6): `editable cursor.next()` lends a read loan, drawn
            # from what the cursor lends, so advancing the cursor leaves it alone; so does any use of a read path
            root = root_of(path)
            h = self.own.holders.get(root)
            rt = env.get(root)
            rt = strip(rt.inner if isinstance(rt, LoanT) else rt) if rt is not None else None
            cursor = isinstance(rt, Named) and not rt.package and rt.name in ("StringView", "BytesView", "ListView", "ListCursor")
            l = self.own.add_loan(path, mode, None, self.depth, tok.line)
            l.nested = True
            l.via = root if cursor or (h is not None and h.mode == "alias") else None
            self.carried.append(l)

    def result_carries(self, sig: Sig) -> bool:
        r = strip(sig.ret) if not isinstance(sig.ret, LoanT) else sig.ret
        return isinstance(sig.ret, LoanT) or (isinstance(r, Named) and not r.package and r.name in ("StringView", "BytesView", "ListView", "Future")) or "async" in sig.modifiers

    def lends_from_self(self, sig: Sig) -> bool:
        """Whether a method's result lends from its receiver: a loan `from self`, whole or inside an optional, a tuple or
        a record (`(alias T from self)?`, `ListCursor[T] from self`)."""
        r = sig.ret
        if isinstance(r, LoanT):
            return r.origin == "self"
        return "self" in self.nested_origins(r)

    @staticmethod
    def cursor_type(t: Optional[Type]) -> bool:
        """Whether `t` is a standard cursor type (5.3), seen through any loan or optional around it. A binding that
        holds a cursor owns the value (7.7), so a `let mut` cursor binding may be reassigned; the loan the old cursor
        stored ends with it (7.9; D-401)."""
        if t is None:
            return False
        s = strip(t)
        while isinstance(s, OptionalT):
            s = s.inner
        return isinstance(s, Named) and not s.package and s.name == "ListCursor"

    def loan_carrying_or_cursor(self, t: Type) -> bool:
        """A loan-carrying value (7.7), the standard cursors included: it is owned by its binding, and what it lends is
        its origin's, so a loan drawn through it outlives the value itself (7.9)."""
        return self.loan_carrying(t) or self.cursor_type(t)

    @staticmethod
    def nested_origins(t: Type, top: bool = True) -> Dict[str, str]:
        """The origins of the loans a result holds inside an optional, a tuple or a record, with the mode each
        declares: `(alias T from self)?` gives {"self": "alias"} (D-348). A result that is itself a loan carries its
        loan whole (`result_carries`), so it gives none."""
        if isinstance(t, FnT):
            return dict(((t.origin, "alias"),) if t.origin else ()) | dict(t.capture_origins)
        if isinstance(t, LoanT):
            return {} if top else {t.origin: t.mode}
        if isinstance(t, OptionalT):
            return Typer.nested_origins(t.inner, False)
        out: Dict[str, str] = {}
        if isinstance(t, TupleT):
            for x in t.items:
                out.update(Typer.nested_origins(x, False))
        elif isinstance(t, RecordT):
            for _, x in t.fields:
                out.update(Typer.nested_origins(x, False))
        return out

    @staticmethod
    def captured_loans(t: Type) -> Dict[str, str]:
        if isinstance(t, FnT): return dict(t.capture_origins)
        if isinstance(t, (LoanT, OptionalT)): return Typer.captured_loans(t.inner)
        parts = t.args if isinstance(t, Named) else t.items if isinstance(t, TupleT) else [x for _, x in t.fields] if isinstance(t, RecordT) else ()
        return {o: m for x in parts for o, m in Typer.captured_loans(x).items()}

    def holds_guard(self, t: Type) -> bool:
        """Does a value of type `t` hold a `MutexGuard`, itself or at any depth: inside an optional, a tuple, a record, an
        outcome or a collection (12.3; D-1157)? Such a value holds the lock as the guard does, so it may not be live
        across an `await` either. A future or a task does not hold it yet: its lock is taken when it completes."""
        s = strip(t)
        if isinstance(s, OptionalT):
            return self.holds_guard(s.inner)
        if isinstance(s, TupleT):
            return any(self.holds_guard(x) for x in s.items)
        if isinstance(s, RecordT):
            return any(self.holds_guard(x) for _, x in s.fields)
        if isinstance(s, Named) and not s.package and s.name == "MutexGuard":
            return True
        if isinstance(s, Named) and not (not s.package and s.name in ("Future", "Task")):
            return any(self.holds_guard(a) for a in s.args)
        return False

    def note_guards(self, names, env: Env, tok: Token) -> List[Tuple[str, int, Token]]:
        """Register as guards the bindings among `names` that hold a `MutexGuard` (12.3; D-1157): a pattern that takes a
        guard out of a tuple, a record or an outcome binds one. Returns the entries added."""
        added = []
        for b in names:
            bt = env.get(b)
            if bt is not None and self.holds_guard(bt):
                added.append((b, self.depth, tok))
        self.guards += added
        return added

    def holds_loan(self, t: Type) -> bool:
        """Whether a value of type `t` holds a loan of an ownership-bearing value: a loan, or one inside an optional,
        a tuple or a record, at any depth (D-348). A loan of a trivial value is that value, and holds nothing."""
        if isinstance(t, LoanT):
            return self.is_bearing(t.inner) or self.holds_loan(t.inner)
        if isinstance(t, OptionalT):
            return self.holds_loan(t.inner)
        if isinstance(t, TupleT):
            return any(self.holds_loan(x) for x in t.items)
        if isinstance(t, RecordT):
            return any(self.holds_loan(x) for _, x in t.fields)
        if isinstance(t, Named) and not t.package and t.name == "Outcome" and t.args:
            return self.holds_loan(t.args[0])      # a `try` call's result holds what its success value holds (D-394)
        return self.loan_carrying_or_cursor(t)   # views carry a loan even though their representation is trivial (D-606)

    def keep_nested(self, holder: str, depth: int, t: Type, e) -> List[Loan]:
        """A binding receives a value of type `t` from expression `e` (D-348). When `t` holds a loan of an
        ownership-bearing value, the binding holds, until the end of its block, the loans the value carries inside it:
        those of the calls in `e` (`xs.get(0)`, `(xs.get(0), 1)`, `xs.get(0) ?? alias d`) and those of the bindings `e`
        reads (`move t`, `t ?? u`). Otherwise those loans end with the statement. Returns the loans it holds."""
        keep = self.holds_loan(t)
        rest, held = [], []
        for l in self.carried:
            if keep and (isinstance(t, (OptionalT, TupleT, RecordT)) or isinstance(t, Named) and not t.package and t.name == "Outcome"):
                l.nested = True  # optional injection keeps the call's loan inside the result (D-606)
            if not l.nested:
                rest.append(l)
            elif keep:
                l.holder, l.depth = holder, depth
                held.append(l)
            elif l in self.own.loans:
                self.own.loans.remove(l)
        self.carried = rest
        if keep and e is not None:
            names = {tk.text for tk in tokens(e) if tk.kind == "LOWER"}
            guards = self.guard_reads(e)
            for l in list(self.own.loans):
                # a parameter's loan of its own argument is the caller's and outlives the function: not passed on
                if l.holder in names and l.holder not in guards and l.holder != holder and root_of(l.owner) != l.holder:
                    via = l.via if l.via is not None else (l.holder if l.mode == "alias" else None)
                    c = Loan(l.owner, l.mode, holder, depth, l.line, True, via, parent=l.parent)
                    self.own.loans.append(c)
                    held.append(c)
            line = tokens(e)[0].line if tokens(e) else 0
            for h in sorted((names & self.part_owners) | guards):
                if h != holder:
                    # the binding read owns a part of what it holds (a `??` fallback, a tuple's own element), or is a
                    # guard, which owns its lock: a loan drawn from it is a loan of that binding, and ends with it
                    # (7.9, 12.7; D-369, D-388, D-1132)
                    c = Loan(h, "alias", holder, depth, line, True, None)
                    self.own.loans.append(c)
                    held.append(c)
        return held

    def carries_onward(self, t: Type) -> bool:
        """Whether a value of type `t` can carry a loan onward: a future, a task or a loan, also inside an optional, an
        outcome or a tuple (D-31)."""
        if self.loan_carrying(t):
            return True
        s = strip(t)
        if isinstance(s, (Unknown, TypeParam)):
            return True                         # an unresolved result cannot prove that its loans end
        if isinstance(s, OptionalT):
            return self.carries_onward(s.inner)
        if isinstance(s, Named):
            if not s.package and s.name in ("Future", "Task"):
                return True
            return any(self.carries_onward(a) for a in s.args)
        if isinstance(s, TupleT):
            return any(self.carries_onward(x) for x in s.items)
        if isinstance(s, RecordT):
            return any(self.carries_onward(x) for _, x in s.fields)
        return False

    @staticmethod
    def default_is_temporary(decl, pname: str) -> bool:
        """Whether a parameter's default makes a new value at each call (anything but a literal string, 5.8)."""
        for p in find_all(decl, "param"):
            ts = [t for t in direct_tokens(p) if t.kind == "LOWER"]
            if ts and ts[0].text == pname:
                d = find(p, "constExpr")
                if d is None:
                    return False
                dts = [t for t in tokens(d) if t.text not in ("(", ")")]
                if len(dts) == 1 and (dts[0].text == "null" or (dts[0].kind == "STR" and "${" not in dts[0].text)):
                    return False                            # `null` and a literal string lend nothing that expires
                return True
        return False

    def lends_temporary(self, e, t: Type) -> bool:
        """An argument that is a temporary of a type a read parameter lends (not a place, not a trivial value, not a
        literal string, which is static): a future keeps the loan (12.3; D-31)."""
        ts = [t for t in tokens(e) if t.text != "("]
        copied = find(e, "markerExpr") is not None and ts and ts[0].text == "copy"
        if self.path_of_expr(e) is not None and not copied:
            return False
        s = strip(t)
        return self.is_bearing(t) or s == INTERP

    def check_arg_marker(self, e, p_name: str, mode: str, t: Type, tok: Token, env: Env):
        """A bare ownership-bearing place where the parameter mode needs a marker (7.5)."""
        core = self.core_expr(e)
        lent_marked = name(core) == "markerExpr" and len(tokens(core)) > 0 and tokens(core)[0].text in ("alias", "editable")
        if mode.lstrip(".") in ("owned", "payload") and not lent_marked:      # a written `alias` is E-OWN-001 at its marker
            self.loan_into_owned(t, None, tok, f"`{p_name}`")
        path = self.path_of_expr(e)
        if path is None and find(e, "markerExpr") is None and (ep := self.element_place(e)) is not None:
            # a list's element at a literal index is a place (7.2): an `owned` or `editable` parameter asks the marker of
            # it that it asks of a field path (7.5; D-2369)
            m = mode[3:] if mode.startswith("...") else mode
            if m in ("owned", "payload") and self.unmarked_element(e, t) is not None:
                self.element_marker(e, ep, t, f"argument `{p_name}` is an `owned` parameter")
                return
            if m == "editable":
                shown = self.written_place(e) if "[*]" in ep else ep.replace(".[", "[")
                self.own_err("E-OWN-001", f"argument `{p_name}` is an `editable` parameter: write `editable {shown}`", tok, ep, "editable marker required", "LANG-07-01")
                if self.editable_root(ep, env):       # on an immutable root `editable` is E-OWN-001 again (D-2012)
                    self.insert_marker(tok, "editable ", e, ep)
                return
        if path is None:
            lit = tokens(core)
            static_literal = len(lit) == 1 and lit[0].kind == "STR" and "${" not in lit[0].text   # `StringView from static` (6.6)
            if mode == "from" and find(e, "markerExpr") is None and not static_literal:
                self.own_err("E-OWN-051", f"the result borrows from `{p_name}`, so its argument must be a place, not a temporary (7.6)", tok, p_name, "loan of a temporary", "LANG-07-06")
            # a temporary lent for the call stays a statement temporary, destroyed with the statement (7.9, 11.3; D-393, R28)
            if mode.lstrip(".") in ("owned", "payload"):
                self.coalesced_marker(e, t, f"`{p_name}:`")   # an owned argument or field of `p ?? v` (D-357)
                self.hand_later(e)
            return
        if mode.startswith("..."):
            mode = mode[3:]
        if mode == "" and isinstance(strip(t), FnT) and strip(t).kind == "fn mut":
            if not self.editable_root(path, env) or (lent_marked and tokens(core)[0].text == "alias"):
                self.own_err("E-OWN-001", f"callback `{p_name}` needs an exclusive loan of `{path}` (8.4)", tok, path, "mutable callback required", "LANG-08-04")
            elif not lent_marked:
                self.reserve(path, "editable", tok)
            return
        if not self.is_bearing(t):
            if mode in ("editable",) and find(e, "markerExpr") is None:
                self.own_err("E-OWN-001", f"argument `{p_name}` is an `editable` parameter: write `editable {path}`", tok, path, "editable marker required", "LANG-07-01")
            return
        if name(core) == "markerExpr" and len(tokens(core)) > 0 and tokens(core)[0].text in ("copy", "alias", "move", "editable"):
            return
        # each record carries the marker as its correction, as fortisc's does (7.5; D-1895)
        if mode == "owned":
            choice = f"`move {path}`" + (f" or `copy {path}`" if self.dc.is_copyable(strip(t)) else "")
            self.own_err("E-OWN-001", f"argument `{p_name}` is an `owned` parameter: write {choice}", tok, path, "move or copy required", "LANG-07-01")
            # a plain or editable parameter holds a loan and owns nothing to move: copy it, when the type allows
            loan_root = self.binding_kind(path, env) in ("param", "editable") and "." not in path
            marker = self.ownership_marker(path, t, tok, loan_root)
            if marker is not None:
                self.insert_marker(tok, marker, e, path)
        elif mode == "editable":
            self.own_err("E-OWN-001", f"argument `{p_name}` is an `editable` parameter: write `editable {path}`", tok, path, "editable marker required", "LANG-07-01")
            if self.editable_root(path, env):       # on an immutable root `editable` is E-OWN-001 again (D-2012)
                self.insert_marker(tok, "editable ", e, path)
        elif mode == "from":
            self.own_err("E-OWN-001", f"the result borrows from `{p_name}`: write `alias {path}` (or `editable {path}`) so the kept loan shows at the call", tok, path, "alias marker required", "LANG-07-06")
            self.insert_marker(tok, "alias ", e, path)
            return
        elif mode == "loan":
            self.own_err("E-OWN-001", f"`{p_name}` stores a loan: write `alias {path}` or `editable {path}`", tok, path, "alias marker required", "LANG-07-06")
            self.insert_marker(tok, "alias ", e, path)
        else:
            self.reserve(path, "alias", tok)       # implicit read loan for the call

    # ---- generics ---------------------------------------------------------------------
    def recv_subst(self, recv: Type, d: Decl) -> Dict[str, Type]:
        recv = strip(recv)
        if isinstance(recv, Refined): recv = recv.base
        m: Dict[str, Type] = {"Self": recv}
        if isinstance(recv, Named):
            for p, a in zip(d.type_params, recv.args):
                m[p] = a
        return m

    def unify(self, pattern: Type, actual: Type, m: Dict[str, Type], pin_empty: bool = True):
        actual = futures.forget_local_cleanup(actual)
        if isinstance(pattern, TypeParam):
            if pattern.name in m:
                widened = self.dynamic_widening(m[pattern.name], actual)
                if widened is not None:
                    m[pattern.name] = widened       # DQ2: `List.of(Plain(...), dyn())` is a `List[dynamic I]` in any order
                    return
                m[pattern.name] = carry_failures(self.with_closure(m[pattern.name], actual), actual, join=True)
            # an argument of the body's own type parameter fixes the callee's: `label(x)` with `x: U` binds T to U, whose
            # bounds are then the body's (D-171)
            # An unresolved parameter cannot fix itself. Distinct parameters still substitute when lowering
            # reads an already checked generic call without a source-body scope.
            if pattern.name not in m and ((known(actual) and actual != pattern) or (isinstance(actual, TypeParam) and actual.name in self.tparams_in_scope)):
                a = actual if isinstance(actual, LoanT) and actual.origin == "static" else concrete_parts(strip(actual))
                lent = self.lent(a)
                if lent is not None and self.dc.is_trivial(lent) and not (isinstance(a, LoanT) and a.origin == "static"):
                    a = lent  # a loan of a trivial value is that value (7.6), including optional wrappers
                if isinstance(a, Refined) and a.kind == "exact": a = a.base
                if a == NEVER:
                    return                  # `null` (the absent case of any `T?`) fixes nothing (6.8, 6.10, X-513; D-52.3)
                # a declared function (empty identity, optional and loan wrappers included) must not pin T when a
                # pending lambda can constrain that parameter (8.4). The lambda pins the closure; the declared
                # function is then a second closure at that position. No shared parameter, and it still pins.
                if not pin_empty and self._empty_declared_fn(a):
                    return
                m[pattern.name] = a
            return
        if isinstance(pattern, Named) and pattern.name in m and not pattern.args:
            return
        actual = strip(actual)
        if isinstance(pattern, Refined):
            self.unify(pattern.base, actual.base if isinstance(actual, Refined) else actual, m, pin_empty)
            return
        if isinstance(pattern, DynamicT):
            # Complete instantiated identities keep two implementations of I distinct (X-1137).
            candidates = []
            def visit(iface, seen=()):
                if iface in seen:
                    return
                if (iface.name, iface.package, iface.origin) == (pattern.iface.name, pattern.iface.package, pattern.iface.origin):
                    trial = dict(m)
                    self.unify(pattern.iface, iface, trial, pin_empty)
                    if self.subst(pattern.iface, trial) == iface:
                        candidates.append(trial)
                    return
                d = self.dc.resolve_type(iface)
                if d is not None and d.kind == "interface":
                    sub = dict(zip(d.type_params, iface.args))
                    for required in d.requires:
                        visit(self.subst(required, sub), seen + (iface,))
            if isinstance(actual, DynamicT):
                visit(actual.iface)
            elif isinstance(actual, TypeParam):
                for tp, bound in self.where_in_scope:
                    if tp == actual.name:
                        visit(bound)
            elif isinstance(actual, Named):
                d = self.decl_of(actual)
                sub = dict(zip(d.type_params, actual.args)) if d is not None else {}
                declared = list(d.implements if d is not None else []) + [i for i, tt, _, _ in self.table.implement_blocks
                            if (tt.name, tt.package, tt.origin) == (actual.name, actual.package, actual.origin)]
                for iface in declared:
                    visit(self.subst(iface, sub))
            if candidates:
                for tp in self.tparams_of(pattern):
                    values = [candidate.get(tp) for candidate in candidates]
                    if values[0] is not None and all(value == values[0] for value in values):
                        m[tp] = values[0]
                    elif tp not in m:
                        m["$ambiguous:" + tp] = Unknown("dynamic instantiations")
            return
        if isinstance(pattern, Named) and isinstance(actual, Refined):
            # A value's refinement leaves its base's type arguments intact (LR 6.3).
            actual = actual.base
        if isinstance(pattern, Named) and isinstance(actual, Named) and ((pattern.name == actual.name and pattern.package == actual.package and pattern.origin == actual.origin) or (not actual.package and not pattern.package and (actual.name, pattern.name) in VIEW_OF)):
            # an owned value fixes the parameters of the view taken of it: `List[Int]` fixes `ListView[T]` (6.6, 6.7; D-52.8)
            for pa, aa in zip(pattern.args, actual.args):
                self.unify(pa, aa, m, pin_empty)
        elif isinstance(pattern, OptionalT):
            self.unify(pattern.inner, actual.inner if isinstance(actual, OptionalT) else actual, m, pin_empty)
        elif isinstance(pattern, LoanT):
            self.unify(pattern.inner, actual, m, pin_empty)
        elif isinstance(pattern, FnT) and isinstance(actual, FnT):
            for pp, ap in zip(pattern.params, actual.params):
                self.unify(pp, ap, m, pin_empty)
            self.unify(pattern.ret, actual.ret, m, pin_empty)
        elif isinstance(pattern, TupleT) and isinstance(actual, TupleT):
            for pp, ap in zip(pattern.items, actual.items):
                self.unify(pp, ap, m, pin_empty)
        elif isinstance(pattern, RecordT) and isinstance(actual, RecordT):
            fields = dict(actual.fields)
            for key, pt in pattern.fields:
                if key in fields:
                    self.unify(pt, fields[key], m, pin_empty)

    def known_key_rule(self, where: str, m: Dict[str, Type], arg_types, tok: Token):
        """`Map.of` and `OrderedMap.of` judged at the call (6.7; X-1160, X-1400): a key the checker can see written twice
        is E-TYP-070 at the second, naming the first; at a linear value every entry is a tuple written in the call
        whose key the checker can see, else E-OBL-003 at that argument, since one entry could displace another. A
        computed key at any other value may repeat, and the last value wins. fortis-types judges them the same way."""
        entries = known_keys.BUILDERS[where]
        tp = "V" if entries else "T"
        value = m.get(tp)
        linear = value is not None and self.is_linear(value)
        if not entries and linear:
            self.obl_err("E-OBL-003", f"{where} cannot be instantiated with the linear type {value.show()} for `{tp}`: a linear member's equality is the program's own `equals`, which the checker does not run, so one member could displace another: build the set with `replace`, which hands a displaced member back (6.7, 10.7)",
                         tok, f"{tok.line}:{tok.col}", tp, "LANG-10-02")
            return
        noun = "key" if entries else "item"
        first: Dict[str, Token] = {}
        for p, _t, e in arg_types:
            if e is None or not p[2].startswith("..."):
                continue
            node = known_keys.entry_key(e)[1] if entries else e
            key = None
            if node is not None:
                key = known_keys.key_of_tokens(tokens(node), self.known_key_const, lambda parts: self.known_key_variant(parts, m.get("K" if entries else "T")))
            at = tokens(node)[0] if node is not None else tokens(e)[0]
            if key is None:
                if linear:
                    self.obl_err("E-OBL-003", f"{where} at the linear type {value.show()} for `{tp}` takes only entries written as a tuple whose key the checker can see (a literal, a `const` of one or an enum variant without a payload), so that no entry displaces another: put an entry under a computed key with `add` or `replace` (6.7, 10.7)",
                                 tokens(e)[0], f"{tokens(e)[0].line}:{tokens(e)[0].col}", tp, "LANG-10-02")
                continue
            if key in first:
                was = first[key]
                written = "".join(t.text for t in tokens(node) if t.kind != "NL")
                self.typ("E-TYP-070", f"the {noun} `{written}` is written twice in this {where}, first at {was.line}:{was.col}: each {noun} is given once (6.7)",
                         at, "distinct keys", written, where, "LANG-06-06")
            else:
                first[key] = at

    def add_value_rule(self, where: str, m: Dict[str, Type], tok: Token):
        """A map's `add` (6.7; X-1160, X-1400) fails `collection.duplicate_key` for a key already present, and a failure
        carries no value back (10.3), so the value is disposed of by its type's rule: destroyed when it is not linear,
        abandoned when it is linear and Abandonable, and an outcome of a value that is not linear gives its failure as
        the cause (10.6). Any other linear value type has no such rule: E-OBL-003, naming `replace`. fortis-types'
        `add_value_rule` is the same rule."""
        v = m.get("V")
        if v is None or not self.is_linear(v) or self.disposed_on_failure(v):
            return
        self.obl_err("E-OBL-003", f"{where} cannot be instantiated with the linear type {v.show()} for `V`: a key already present fails `collection.duplicate_key`, which cannot hand the value back, and {v.show()} has no rule to dispose of it (it is neither Abandonable nor an outcome of a value that is not linear); `replace` hands a displaced value back, as in `match m.replace(k, v) {{ present(old) => ..., null => {{}} }}` (6.7, 10.7)",
                     tok, f"{tok.line}:{tok.col}", "V", "LANG-10-02")

    def disposed_on_failure(self, v: Type) -> bool:
        """Whether a linear value of type `v` has a rule for a failed `add` (6.7): it is Abandonable, or it is an
        `Outcome[T]` whose `T` is not linear, whose failure becomes the cause of `collection.duplicate_key`."""
        s = strip(v)
        if isinstance(s, Named) and not s.package and s.name == "Outcome" and len(s.args) == 1:
            return known(strip(s.args[0])) and not self.is_linear(s.args[0])
        return known(s) and not self.has_free(s) and self.dc.implements(s, "Abandonable")

    def known_key_const(self, key: str) -> Optional[list]:
        """The initialiser tokens of the `const` named `key` (this module's, or `alias.name` of an import), or None."""
        d = self.dc.table.decls.get(key) or self.dc.pending_heads.get(key)
        if d is None or d.kind != "const" or d.node is None:
            return None
        ce = next((c for c in children(d.node) if name(c) == "constExpr"), None)
        return None if ce is None else tokens(ce)

    def known_key_variant(self, parts: List[str], key_type: Optional[Type] = None) -> Optional[str]:
        """The canonical name of the payload-free variant `Type.Variant` (or `alias.Type.Variant`), or of a bare
        `Variant` of the key type when that is an enum (9.7; D-2584), or None."""
        if len(parts) == 1:
            d = self.decl_of(key_type) if key_type is not None and known(strip(key_type)) else None
        else:
            d = self.dc.table.decls.get(".".join(parts[:-1])) or self.dc.pending_heads.get(".".join(parts[:-1]))
        if d is None or d.kind != "enum" or parts[-1] not in d.variants or d.variants[parts[-1]]:
            return None
        return f"{d.module}.{d.name}.{parts[-1]}"

    def dynamic_widening(self, bound: Type, actual: Type) -> Optional[Type]:
        """DQ2 (X-889, X-894; D-1004) for a type argument fixed by several values: a class that converts to a later value's
        `dynamic I`, or a `dynamic J` whose J requires it, widens to that `dynamic I`; each value then converts where it
        is passed. None when nothing widens."""
        b, a = strip(bound), strip(actual)
        if not isinstance(a, DynamicT) or b == a:
            return None
        if isinstance(b, DynamicT):
            return a if self.grants(b.iface, a.iface) and not self.grants(a.iface, b.iface) else None
        if isinstance(b, (Named, Refined)) and self.converts(b, a):
            return a
        return None

    def outcome_callback(self, p, t: Type, e, m: Dict[str, Type], where: str) -> Type:
        """A callback parameter whose result is an outcome (`tryMap`, `tryEach`, `tryFold`, 6.7) given a function that
        returns something else: the mismatch is named, with the outcome the callback must return, rather than left to
        an unfixed type argument (`E-TYP-160`; D-536). The argument then types as unknown, so nothing else is said of it."""
        want, have = strip(p[1]), strip(t)
        if not (isinstance(want, FnT) and isinstance(have, FnT)):
            return t
        wr, hr = strip(want.ret), strip(have.ret)
        if not (isinstance(wr, Named) and not wr.package and wr.name == "Outcome" and known(hr)):
            return t
        if (isinstance(hr, Named) and not hr.package and hr.name == "Outcome") or hr == NEVER:
            return t
        shown, actual = diagnostic_types(self.subst(want.ret, m), hr)
        self.typ("E-TYP-040", f"argument `{p[0]}` of {where} must return an outcome, {shown}; the callback returns {actual} (a `try` method stops at the first failure, 6.7)", tokens(e)[0], shown, actual, f"argument `{p[0]}`", "LANG-06-16")
        for tp in self.tparams_of(wr):
            if tp not in m:
                m[tp] = Unknown("callback")
        return Unknown("callback")

    @staticmethod
    def _empty_declared_fn(t: Type) -> bool:
        """A non-dynamic function type with no closure identity: a declared function, not a lambda (8.4)."""
        while isinstance(t, (OptionalT, LoanT)):
            t = t.inner
        return isinstance(t, FnT) and not t.dynamic and not t.identity

    def subst(self, t: Type, m: Dict[str, Type]) -> Type:
        return self.dc.subst(t, m)

    def result_of(self, sig: Sig, m: Dict[str, Type], unknown_args: bool = False, failures=None) -> Type:
        r = self.subst(sig.ret, m)
        if self.has_free(r) and not self.free_names(r) <= self.tparams_in_scope:
            # an uninferred type argument is one the call leaves unbound; a parameter bound to an enclosing generic's
            # own parameter (a generic body) is not one, and neither is one an unknown argument left unbound. A result
            # that names only the body's own parameters is typed by them, so a loan of `T` stays a loan (6.12; D-352)
            unbound = self.free_names(sig.ret) - set(m)
            return Unknown("generic result" if unbound and not unknown_args else "generic body")
        if "try" in sig.modifiers:
            r = Named("Outcome", (r,), failures=failures)
        if "async" in sig.modifiers:
            r = Named("Future", (r,))
        return r

    def free_names(self, t: Type) -> Set[str]:
        """The type parameters a type mentions."""
        if isinstance(t, TypeParam): return {t.name}
        if isinstance(t, Named): return set().union(*[self.free_names(a) for a in t.args]) if t.args else set()
        if isinstance(t, (OptionalT, LoanT)): return self.free_names(t.inner)
        if isinstance(t, TupleT): return set().union(*[self.free_names(x) for x in t.items]) if t.items else set()
        if isinstance(t, FnT): return set().union(self.free_names(t.ret), *[self.free_names(x) for x in t.params])
        if isinstance(t, RecordT): return set().union(*[self.free_names(x) for _, x in t.fields]) if t.fields else set()
        return set()

    def judged_now(self, declared: Type, bound: Dict[str, Type], want: Type) -> bool:
        """Can a value be judged against `want`, which is `declared` with `bound` applied (6.12; D-1135)? A parameter the
        call or the constructor has not bound is not known yet. One bound to this body's own type parameter is known: it
        is rigid, and a value is judged against it as against any type, so `(Int, A)` refuses a `String` and
        `Hold[(dynamic Tag, A)]` refuses a `Hold[(Pending, A)]`, since a type argument is no conversion position (9.5)."""
        if not self.has_free(want):
            return True
        return self.free_names(declared) <= set(bound) and self.free_names(want) <= self.tparams_in_scope

    def rejudged(self, declared: Type, bound: Dict[str, Type]) -> Tuple[Type, bool]:
        """`declared` once this value has bound its parameters, and whether it can be judged: `let b = Box(item: move h)`
        fixes `A` from `h` and still refuses a `Hold[(Pending, Int)]` as a `Hold[(dynamic Tag, A)]`. A literal's own type
        bound to a parameter is no type to judge against; the binding it reaches decides (D-1135)."""
        now = self.subst(declared, bound)
        return now, self.judged_now(declared, bound, now) and not self.holds_literal(now)

    @staticmethod
    def holds_literal(t: Type) -> bool:
        """Does a type mention a string literal's own type, which only a literal has (6.6)?"""
        s = strip(t)
        if is_strlit(s) or s == INTERP:
            return True
        if isinstance(s, OptionalT):
            return Typer.holds_literal(s.inner)
        if isinstance(s, TupleT):
            return any(Typer.holds_literal(x) for x in s.items)
        if isinstance(s, RecordT):
            return any(Typer.holds_literal(x) for _, x in s.fields)
        if isinstance(s, Named):
            return any(Typer.holds_literal(x) for x in s.args)
        return False

    def expected_of(self, declared: Type, bound: Dict[str, Type]) -> Type:
        """The type an argument or field is inferred against: `declared` with `bound` applied. A parameter still unbound
        that is spelt as one of this body's own is renamed for the inference, so a value nested in the argument does not
        read it as the body's rigid one (D-1135)."""
        clash = (self.free_names(declared) - set(bound)) & self.tparams_in_scope
        if not clash:
            return self.subst(declared, bound)
        return self.subst(declared, {**bound, **{n: TypeParam(n + "'") for n in clash}})

    def tparams_of(self, t: Type) -> Set[str]:
        if isinstance(t, TypeParam): return {t.name}
        if isinstance(t, DynamicT): return self.tparams_of(t.iface)
        if isinstance(t, Named): return set().union(*[self.tparams_of(a) for a in t.args])
        if isinstance(t, (OptionalT, LoanT, Refined)): return self.tparams_of(t.inner if not isinstance(t, Refined) else t.base)
        if isinstance(t, TupleT): return set().union(*[self.tparams_of(x) for x in t.items])
        if isinstance(t, FnT): return set().union(*[self.tparams_of(x) for x in t.params], self.tparams_of(t.ret))
        if isinstance(t, RecordT): return set().union(*[self.tparams_of(x) for _, x in t.fields])
        return set()

    def holds_by_value(self, t: Type, tp: str, result: bool = False) -> bool:
        """Whether a type holds `tp` by value in the sense that needs `T: linear` (6.12, X-519): the parameter itself,
        or a structure whose linearity depends on `tp` (`T?`, `List[T]`). A lent `T` or an `(alias T from x)?` leaves
        the value with the caller, and a type that is linear whatever `tp` is (`Future[tp]`, `Task[tp]`, `fn once`) is
        one the obligation machinery holds at every instantiation, so neither needs the bound. The declaration's own
        linearity is judged with every type parameter non-linear, so a caller's own `T: linear` never masks it.
        Results (including callback results) do not get the always-linear-wrapper exemption: otherwise a wrapper
        returning Outcome[List[T]] could hide a call that drops T on a failure path (D-596)."""
        if isinstance(t, LoanT):
            return False
        s = strip(t)
        if isinstance(s, TypeParam):
            return s.name == tp
        if not result and known(s) and self.dc.is_linear_apart_from_params(s):
            return False
        if isinstance(s, OptionalT):
            return self.holds_by_value(s.inner, tp, result)
        return tp in self.tparams_of(s)

    def linear_holders(self, sig, m: Dict[str, Type], where: str, tok: Token, owner=None):
        """E-OBL-003 where an instantiation fixes a linear type for a type parameter the signature holds by value
        without declaring it `T: linear` (6.12, 10.7): a call, and a generic function used as a value, alike (D-1890).
        A member's generic owner's type parameters are judged as the member's own (D-2010), explicit
        (`Wiper[Outcome[Int]].wipe(…)`) or inferred (`Wiper.wipe(…)`), against the owner's own `T: linear`."""
        self.owner_linear_holders(sig, m, tok, owner)
        for tp in sig.type_params:
            if tp in sig.linear:
                continue
            a = strip(m[tp]) if tp in m else None
            if a is None or not self.is_linear(a):
                continue
            held = self.held_by(sig, tp)
            if held == "":
                self.obl_err("E-OBL-003", f"{where} cannot be instantiated with the linear type {a.show()} for `{tp}`: it holds `{tp}` by value and does not declare `{tp}: linear` (6.12)", tok, f"{tok.line}:{tok.col}", tp, "LANG-10-02")
            elif held is not None:
                self.obl_err("E-OBL-003", f"{where} cannot be instantiated with the linear type {a.show()} for `{tp}`: its editable parameter `{held}` holds `{tp}` by value, so its body may drop one, and it does not declare `{tp}: linear` (10.7)", tok, f"{tok.line}:{tok.col}", tp, "LANG-10-02")

    def owner_linear_holders(self, sig, m: Dict[str, Type], tok: Token, owner):
        """The owner's half of `linear_holders` (6.12, 10.7; D-2010): a type parameter of the generic class, enum or type
        that declares the member, which the member holds by value (a by-value result, as a constructor's or a variant's
        is, an `owned` parameter, a callback's result, an `editable` holder), fixed at a linear type the owner does not
        declare `T: linear`, refuses the owner's instantiation, with 6.12's record. A member that only lends `T`, or
        never names it, leaves the owner's instantiation to the value that holds one."""
        if owner is None or not getattr(owner, "type_params", ()) or not self.dc.judges_linear_arguments(owner):
            return
        for tp in owner.type_params:
            if tp in owner.linear or tp in sig.type_params:
                continue
            a = strip(m[tp]) if tp in m else None
            if a is None or not self.is_linear(a):
                continue
            held = self.held_by(sig, tp)
            if held is None:
                continue
            instance = owner.as_named(tuple(m.get(p, TypeParam(p)) for p in owner.type_params))
            if held == "":
                self.dc.linear_instantiation_record(instance, tp, a, tok)
            else:
                self.obl_err("E-OBL-003", f"{instance.show()}.{sig.name} cannot be instantiated with the linear type {a.show()} for `{tp}`: its editable parameter `{held}` holds `{tp}` by value, so its body may drop one, and {owner.name} does not declare `{tp}: linear` (10.7)", tok, f"{tok.line}:{tok.col}", tp, "LANG-10-02")

    def held_by(self, sig, tp: str) -> Optional[str]:
        """Where a generic signature holds its own type parameter `tp` by value, so that instantiating it at a linear
        type needs `tp: linear` (6.12, 10.7): "" for a by-value result, an `owned` parameter or a callback's result
        (X-519, D-596), the parameter's name for an `editable` one (D-1890), None when it holds none. An `editable`
        parameter holding `tp` (`editable List[T]`, `editable OrderedMap[K, V]`, a class field, `List[List[T]]`) lets
        the body drop an element by `clear`, an index write, `set` or a discarded `pop` while `tp` is unconstrained,
        so the judgement is made here, at the instantiation, for every shape alike. A bare `editable T` (or `T?`) is not
        such a holder: a parameter is never reassigned (7.2), so the body can change the value only through its own
        methods, which judge their own contents."""
        if self.holds_by_value(sig.ret, tp, result=True) or any(
                (p[2].lstrip(".").startswith("owned") and self.holds_by_value(p[1], tp)) or
                (isinstance(strip(p[1]), FnT) and self.holds_by_value(strip(p[1]).ret, tp, result=True)) for p in sig.params):
            return ""

        def bare(t: Type) -> bool:
            s = strip(t)
            return isinstance(s, TypeParam) or (isinstance(s, OptionalT) and bare(s.inner))
        return next((p[0] for p in sig.params if p[2].lstrip(".").startswith("editable") and not bare(p[1]) and self.holds_by_value(p[1], tp)), None)

    def grants(self, have: Named, want: Named, seen: tuple = ()) -> bool:
        """Does the bound `implements have` grant `implements want`: the same interface with the same arguments, or one
        it requires (6.10)."""
        if have.name == want.name and have.package == want.package and have.origin == want.origin:
            return not want.args or tuple(have.args) == tuple(want.args)
        if have.interface_key() in seen:
            return False
        hd = self.dc.resolve_type(have)
        if hd is None or hd.kind != "interface":
            return False
        sub = dict(zip(hd.type_params, have.args))        # `J[Int] requires I[T]` grants I[Int]
        return any(self.grants(self.subst(r, sub), want, seen + (have.interface_key(),)) for r in hd.requires)

    def bound_holds(self, a: Type, want: Named) -> Optional[bool]:
        """Does `a` satisfy `implements want` (6.10)? None while a type variable of the call is unsolved. A type
        parameter of the body being typed satisfies only what its `where` bounds grant; an applied interface needs a
        declared implementation with the same arguments, and its own bounds hold for them (D-171)."""
        if isinstance(a, Unknown) or any(p not in self.tparams_in_scope for p in self.tparams_of(a) | self.tparams_of(want)):
            return None
        # Structural values support copying by 6.11, but satisfy no interface bound (6.9; X-802).
        if isinstance(a, (TupleT, RecordT)):
            return False
        if not want.package and want.name in ("Copyable", "Shareable"):
            return self.dc.implements(a, want.interface_key())
        if isinstance(a, TypeParam):
            return any(self.grants(b, want) for tp, b in self.where_in_scope if tp == a.name)
        if want.name == "Connection" and want.origin == "fortis.data" and not want.package:
            # A connection is an explicit marker, not the bundle of all authorities. Keep
            # full interface identity here, including the standard module (X-986).
            d = self.decl_of(a)
            declared = list(d.implements if d is not None else [])
            if isinstance(a, Named):
                declared += [i for i, tt, _, _ in self.table.implement_blocks
                             if (tt.name, tt.package, tt.origin) == (a.name, a.package, a.origin)]
            return any(self.grants(i, want) for i in declared)
        if not self.dc.proves_interface(a, want.interface_key()):
            return False
        idecl = self.dc.resolve_type(want)
        if idecl is not None and want.args:
            sub = dict(zip(idecl.type_params, want.args))
            for tp2, b2 in getattr(idecl, "where", []) or []:
                if tp2 in sub and self.bound_holds(strip(sub[tp2]), self.subst(b2, sub)) is False:
                    return False
        if want.args and isinstance(a, Named):
            d = self.decl_of(a)
            declared = list(d.implements if d is not None else []) + [i for i, tt, _, _ in self.table.implement_blocks if tt.name == a.name and tt.package == a.package and tt.origin == a.origin]
            same = [i for i in declared if i.name == want.name and i.package == want.package and i.origin == want.origin]
            if same:
                sub = dict(zip(d.type_params, a.args)) if d is not None else {}
                return any(tuple(self.subst(i, sub).args) == tuple(want.args) for i in same)
        return True

    def has_free(self, t: Type) -> bool:
        if isinstance(t, TypeParam): return True
        if isinstance(t, Named): return any(self.has_free(a) for a in t.args)
        if isinstance(t, (OptionalT, LoanT)): return self.has_free(t.inner)
        if isinstance(t, TupleT): return any(self.has_free(x) for x in t.items)
        if isinstance(t, FnT): return any(self.has_free(x) for x in t.params) or self.has_free(t.ret)
        if isinstance(t, RecordT): return any(self.has_free(x) for _, x in t.fields)
        return False

    # ---- calls (5.8) --------------------------------------------------------------------
    def check_call(self, sig: Sig, al, env: Env, m: Dict[str, Type], where: str, tok: Token) -> Type:
        saved_optional = self.optional_arguments
        expected, self.pending_call_expected = self.pending_call_expected, None
        receiver_borrows, self.temporary_borrows = self.temporary_borrows, []
        self.call_depth += 1
        try:
            return self.check_call_at(sig, al, env, m, where, tok, expected)
        finally:
            self.optional_arguments = saved_optional
            self.call_depth -= 1
            if self.lends_from_self(sig):
                self.temporary_borrows = receiver_borrows + self.temporary_borrows
            self.call_sigs[(tok.line, tok.col)] = sig      # the callee at its name token, for `@ignorable` statements (5.5)

    def retain_async_argument(self, e, t: Type):
        """Retain an argument's loans in the future environment, whatever its shape (D-1591, D-1594, D-1840): a place
        read unmarked is lent to the future, and the loans held by every binding the argument reads go with it, a
        `move`d aggregate's included. A `copy` is owned and holds none (7.5)."""
        if not self.holds_loan(t):
            return
        core = self.core_expr(e)
        path = self.path_of_expr(e)
        marker = tokens(core)[0].text if name(core) == "markerExpr" and tokens(core) else None
        if path is not None and not self.is_bearing(t) and marker is None:
            self.reserve(path, "alias", tokens(e)[0])
        elif path is None and name(core) == "tupleLit" and isinstance(t, TupleT):
            for value, item in zip([c for c in children(core) if name(c) == "expr"], t.items):
                self.retain_async_argument(value, item)
        elif path is None and name(core) == "recordLit" and isinstance(t, RecordT):
            for value, (_, item) in zip([c for c in children(core) if name(c) == "expr"], t.fields):
                self.retain_async_argument(value, item)
        names = {tk.text for tk in tokens(e) if tk.kind == "LOWER"}
        line = tokens(e)[0].line if tokens(e) else 0
        # a moved value takes the parts it owns with it: only what it lends stays the owner's
        self.retain_future_loans(names, self.guard_reads(e), line, parts=marker != "move")

    def retain_receiver_loans(self, recv: Type, rp: Optional[str], span: Optional[List[Token]], tok: Token):
        """An async method's future holds the loans its receiver carries, whatever the receiver expression is: a place,
        a tuple's element, a chain on a bound loan (`v.lent().show()`), a call's result (12.3, 12.5; D-1593, D-1595).
        A `copy` receiver is owned and holds none; a `move`d one takes the parts it owns with it."""
        rmk = self.receiver[1] if self.receiver is not None else None
        if rmk == "copy":
            return
        rpath = self.receiver[0] if self.receiver is not None else rp
        names = {root_of(rpath)} if rpath is not None else {tk.text for tk in (span or []) if tk.kind == "LOWER"}
        live = {g for g, _, _ in self.guards}
        guards = names & live if rpath is not None and rpath == root_of(rpath) and rmk != "move" else set()
        self.retain_future_loans(names, guards, tok.line, parts=rmk != "move")

    def check_call_at(self, sig: Sig, al, env: Env, m: Dict[str, Type], where: str, tok: Token, expected: Optional[Type] = None) -> Type:
        """Bind arguments to parameters, type them, infer method type parameters, return the result type."""
        call_loans = len(self.carried)
        for key in m: m[key] = futures.forget_local_cleanup(m[key])
        optional, self.optional_arguments = self.optional_arguments, False
        call_decl, call_label = self.call_decl, self.call_label   # the callee of this call; argument typing may call others
        entry_coll_path = self.coll_path                          # the receiver's place, before an argument's chain resets it
        limit, self.call_args_limit = self.call_args_limit, None
        args = self.arg_nodes(al)[:limit] if limit is not None else self.arg_nodes(al)   # a `Logger` call's message only (X-907)
        has_lambda = any(self.is_lambda(self.arg_expr(a)) for a in args)
        if expected is not None:
            # the expected result fixes type arguments before the arguments are typed (6.10). A function binding is
            # dropped only when a lambda is pending, so the lambda can pin the closure (8.4); `seed_dynamic_fn`
            # then puts a `dynamic fn` back. `List.of` does this too, and doing it again here is the same map.
            fn_seeds = self.seed_expected_result(sig.ret, expected, m, has_lambda)
            self.seed_dynamic_fn(sig.ret, expected, m)   # `List[dynamic fn]` fixes T before a lambda argument pins it (8.4)
        else:
            fn_seeds = {}
        # a declared `fn` type that fixed a parameter before the call (the receiver's, or `List.of`'s expected type)
        fn_seeds.update({k: v for k, v in m.items() if k not in fn_seeds and isinstance(v, Type) and declared_fn_in(v)})
        fixed = set(m)          # fixed before the arguments by the receiver or the expected type: the arguments are checked against them
        params = list(sig.params)
        bound: Dict[str, object] = {}
        seen_named = False
        unknown_named = False
        pairs: List[Tuple[Tuple[str, Type, str], object]] = []
        for i, a in enumerate(args):
            ts = direct_tokens(a)
            e = self.arg_expr(a)
            if ts and ts[0].text == "...":
                continue
            pun = pun_name(a) if seen_named else None       # `wanted` after a named argument is `wanted: wanted` (5.8, X-345)
            if pun is not None:
                ts = [pun, Token("PUNCT", ":", pun.line, pun.col)]
                self.punned.add((pun.line, pun.col))
            if ts and ts[0].kind == "LOWER" and len(ts) > 1 and ts[1].text == ":":
                seen_named = True
                p = next((p for p in params if p[0] == ts[0].text), None)
                if p is None:
                    why = f" (`{ts[0].text}` after a named argument stands for `{ts[0].text}: {ts[0].text}`)" if pun is not None else ""
                    self.typ("E-TYP-130", f"{where} has no parameter `{ts[0].text}`{why}", ts[0], ", ".join(p[0] for p in params), ts[0].text, ts[0].text, "LANG-05-09")
                    self.infer(e, env)
                    unknown_named = True          # the misnamed argument is the record; the parameter it leaves unbound is not a second one
                    continue
                if p[0] in bound:
                    self.typ("E-TYP-130", f"parameter `{p[0]}` of {where} is bound twice", ts[0], "each parameter once", p[0], p[0], "LANG-05-09")
                    continue
            else:
                if seen_named:
                    self.typ("E-TYP-130", f"positional argument after a named argument in {where}", tokens(a)[0], "named arguments last", "positional", where, "LANG-05-09")
                    self.infer(e, env)
                    continue
                if params and params[-1][2].startswith("...") and i >= len(params) - 1:
                    p = params[-1]
                elif i < len(params):
                    p = params[i]
                else:
                    self.typ("E-TYP-130", f"{where} takes {len(params)} argument{'s' if len(params) != 1 else ''}, {len(args)} given", tokens(a)[0], f"{len(params)} arguments", f"{len(args)}", where, "LANG-05-09")
                    self.infer(e, env)
                    continue
            if not p[2].startswith("..."):
                bound[p[0]] = a
            pairs.append((p, e))
        # two passes: non-lambda arguments fix the type parameters, then lambdas are typed with expectations
        arg_types: List[Tuple[Tuple[str, Type, str], Type, object]] = []
        deferred = []
        saved_res, self.own.reservations = self.own.reservations, []
        self.res_stack.append(saved_res)
        recv = self.receiver
        self.receiver = None
        spans: Dict[str, Tuple[int, int]] = {}         # the reservations each argument made, by parameter (D-348)
        if recv is not None:
            self.reserve(recv[0], recv[1] if recv[1] != "alias" else "alias", tok)
            spans["self"] = (0, len(self.own.reservations))
        origin = sig.ret.origin if isinstance(sig.ret, LoanT) else None
        temps: List[Token] = []
        # A pending lambda suppresses an empty-function pin only for a type parameter it can
        # constrain. `foo(move id, fn ...)` passes the lambda to a concrete `fn`; `id` still fixes `T` (8.4).
        pending_names: Set[str] = set()
        for p, e in pairs:
            if self.is_lambda(e):
                pending_names |= self.tparams_of(p[1])
        n_hand = len(self.handing)
        for p, e in pairs:
            if self.is_lambda(e):
                deferred.append((p, e))
                continue
            pmode = "from" if origin == p[0] else ("loan" if isinstance(p[1], LoanT) else p[2])
            self.arg_mode = pmode
            n0 = len(self.own.reservations)
            previous_borrows = len(self.temporary_borrows)
            if optional:
                self.optional_scopes.append((self.own.obligations.copy(), tokens(e)[0]))
            t = self.infer(e, env, expected=self.expected_of(p[1], m))
            if origin != p[0] and p[0] not in self.nested_origins(sig.ret) and "async" not in sig.modifiers:
                del self.temporary_borrows[previous_borrows:]
            self.arg_mode = None
            self.check_arg_marker(e, p[0], pmode, t, tokens(e)[0], env)
            if "async" in sig.modifiers:
                self.retain_async_argument(e, t)
            if optional:
                self.optional_scopes.pop()
            spans[p[0]] = (n0, len(self.own.reservations))
            if "async" in sig.modifiers and pmode in ("", "loan") and self.lends_temporary(e, t):
                temps.append(tokens(e)[0])
            shared = self.tparams_of(p[1]) & pending_names
            self.join_pin(p[1], t, m, fixed)
            self.unify(p[1], t, m, pin_empty=not any(tp not in m for tp in shared))
            t = self.outcome_callback(p, t, e, m, where)
            arg_types.append((p, t, e))
        self.hand_over(n_hand)                          # the call takes its owned operands (D-881)
        # an omitted parameter's default that is evaluated afresh (not a literal string) is a temporary too (D-31)
        if "async" in sig.modifiers and sig.node is not None:
            for pn, pt, pm in sig.params:
                if pn not in bound and pm == "" and self.is_bearing(pt) and self.default_is_temporary(sig.node, pn):
                    temps.append(tok)
        self.carried_temps += [(tk, self.call_depth) for tk in temps]
        carries = self.result_carries(sig)
        def ambiguity_blocked(pair):
            p, e = pair
            want = strip(self.subst(p[1], m))
            lp = tree_mod.child(find(e, "lambda"), "lambdaParams")
            return isinstance(want, FnT) and lp is not None and any(
                find(part, "paramType") is None and i < len(want.params) and any(
                    tp not in m and "$ambiguous:" + tp in m for tp in self.tparams_of(want.params[i]))
                for i, part in enumerate(find_all(lp, "lambdaParam")))
        # Another callback can supply the missing type. Type it before one that needs that type,
        # so no skipped body can become part of an accepted call after a later callback binds T.
        deferred.sort(key=ambiguity_blocked)
        for p, e in deferred:
            # An ambiguous contextual parameter cannot type an unannotated lambda. The call's
            # ambiguity is reported below; do not invent ownership or result errors for its body.
            if ambiguity_blocked((p, e)):
                arg_types.append((p, Unknown("ambiguous inference"), e))
                continue
            if p[0] in self.nested_origins(sig.ret) and p[2].lstrip(".") != "owned":
                self.own_err("E-OWN-051", f"the result borrows from callback `{p[0]}`, a temporary that ends with the call: bind the closure first (8.3)", tokens(e)[0], p[0], "loan of a temporary callback", "LANG-07-06")
            n_carried = len(self.carried)
            previous_infer = self.infer_capture_node
            self.infer_capture_node = id(find(e, "lambda")) if p[2].lstrip(".") != "owned" and isinstance(strip(self.subst(p[1], m)), FnT) else None
            if optional:
                self.optional_scopes.append((self.own.obligations.copy(), tokens(e)[0]))
            t = self.infer(e, env, expected=self.subst(p[1], m))
            self.infer_capture_node = previous_infer
            if p[2].lstrip(".") in ("owned", "payload"):
                self.hand_on(e)                         # an `owned` callback parameter takes the closure (R28)
            if optional:
                self.optional_scopes.pop()
            if not carries and p[2].lstrip(".") != "owned":
                # a lambda lent to a plain callback parameter: the callee holds a read loan of the closure for the call, so
                # the loans its captures hold end with the call, as the call's own do (8.3)
                for l in self.carried[n_carried:]:
                    if l in self.own.loans:
                        self.own.loans.remove(l)
                del self.carried[n_carried:]
            self.unify(p[1], t, m)
            t = self.outcome_callback(p, t, e, m, where)
            arg_types.append((p, t, e))
        keep = {i: mode for o, mode in ({} if carries else self.nested_origins(sig.ret)).items() for i in range(*spans.get(o, (0, 0)))}
        self.activate(tok, carries, env, keep)
        self.res_stack.pop()
        self.own.reservations = saved_res
        self.call_decl, self.call_label = call_decl, call_label
        callee = self.callee_summary(call_decl, sig, call_label)
        # A blocking launch executes this literal's body, not an opaque callback supplied by another caller.
        # Retain its exact authority summary so PublicApi can exclude RawSql without excluding all pool I/O.
        if call_decl is not None and call_decl.module == "fortis.prelude" and call_decl.name == "Scope" and sig.name == "launchBlocking":
            for _, t, e in arg_types:
                lam = find(e, "lambda") if e is not None else None
                ft = strip(t)
                fn = next((x for x in direct_tokens(lam) if x.text == "fn"), None) if lam is not None else None
                info = self.closure_info.get(id(lam), {})
                if isinstance(ft, FnT) and not ft.dynamic and fn is not None and ft.identity == f"{self.module}:{fn.line}:{fn.col}" and info.get("eff") is not None:
                    authority = Summary()
                    authority.imports(info["eff"])
                    authority.imports(self.future_operation(ft, "destroy"))
                    callee = dataclasses.replace(callee, authorities=authority.authorities, authority_exclusions=authority.authority_exclusions)
        if "$effect_receiver" in m:
            dependent = Summary(footprint=set(callee.footprint), terms={key: dict(claims) for key, claims in callee.terms.items()},
                                authorities=set(callee.authorities), authority_exclusions=None if callee.authority_exclusions is None else set(callee.authority_exclusions))
            for effect in ("fail", "suspend", "recovers"):
                if effect in callee.effects:
                    dependent.add(effect)
            dependent.cancels = callee.cancels
            dependent.failures = callee.failures
            dependent.term(m["$effect_receiver"].name, sig.name)
            callee = dependent
        arg_places = [(p[0], self.path_of_expr(e)) for p, t, e in arg_types if self.path_of_expr(e) is not None and p[2].lstrip(".") == "editable"]
        cb_types = [t for p, t, e in arg_types if isinstance(strip(t), FnT) and self.path_of_expr(e) is None]
        future_mapping = dict(m)
        for p, t, _ in arg_types:
            future_mapping["$argument:" + p[0]] = t
            futures.bind_parameters(self.with_closure(self.subst(p[1], m), t), p[0], future_mapping)
        receiver_path = recv[0] if recv is not None else self.coll_path
        if call_decl is not None and call_decl.kind == "interface" and receiver_path is not None:
            binding = env.lookup(receiver_path)
            if binding is not None and binding.kind in ("param", "editable", "owned"):
                callee = replace(callee, cancels=False, cancel_params={f"$method:{receiver_path}:{sig.name}"})
        cancels, parameters = self.cancellation(callee.cancels, callee.cancel_params, future_mapping, tok)
        guards = self.check_cancellation_guards(callee.cancel_guards, future_mapping, tok)
        callee = replace(callee, cancels=cancels, cancel_params=set(parameters), cancel_guards=guards)
        self.eff.cancel_guards.update(guards)  # generic construction retains static body requirements
        deferred = None
        self.call_sites[(tok.line, tok.col)] = "async" in sig.modifiers     # what made a future that is dropped (D-987)
        pool_placement.note_call(self, call_decl, sig, arg_types, tok, m)
        if "async" in sig.modifiers:
            poll = self.resolve_future_summary(callee, future_mapping, tok, receiver_path, arg_places, env)
            saved_effects, self.eff = self.eff, Summary()
            try:
                for p, t, _ in arg_types:
                    if p[2].lstrip('.') == 'owned':
                        self.charge_drop(t, tok)
                if sig.receiver == 'owned self' and call_decl is not None:
                    self.charge_drop(self.subst(call_decl.as_named(), m), tok)
                pool_safe = not self.carried[call_loans:] and all(self.pool_value(strip(t)) for _, t, _ in arg_types)
                if call_decl is not None and sig.receiver is not None:
                    # the receiver's type with its class's type parameters given the call's arguments, as fortis-types
                    # judges it (`named_of_decl`): `Box[Int]`, not a `Box` whose `T` is unknown (re-check of 11 December)
                    held = call_decl.as_named(tuple(TypeParam(p) for p in call_decl.type_params))
                    pool_safe &= self.pool_value(self.subst(held, m))
                deferred = Deferred(poll, self.eff, pool_safe)
                # the future owns what its call took `owned`: a linear one makes it a future that may not be dropped
                # unpolled (12.3; D-978); a cold future handed on is itself droppable unpolled, so it does not count
                if any(p[2].lstrip('.') == 'owned' and self.is_linear(t) and not (e is not None and self.cold_future(e, strip(t))) for p, t, e in arg_types) or \
                        (sig.receiver == 'owned self' and call_decl is not None and self.is_linear(self.subst(call_decl.as_named(), m))):
                    self.linear_futures.add((tok.line, tok.col))
            finally:
                self.eff = saved_effects
        else:
            prior_cancels, self.eff.cancels = self.eff.cancels, False
            self.import_call(callee, tok, receiver_path, arg_places, env, False, [strip(t) for t in cb_types])
            self.instantiate_terms(callee, future_mapping, tok)
            reached = self.eff.cancels
            self.eff.cancels |= prior_cancels
            if reached or parameters:
                self.unwind_point(tok, sig.name, env, cancellation=(reached, parameters))
        launching = call_decl is not None and call_decl.module == 'fortis.prelude' and call_decl.name == 'Scope' and sig.name in ('launch', 'launchParallel')
        launched = None
        if call_decl is not None and call_decl.module == 'fortis.prelude' and call_decl.name == 'Scope' and sig.name == 'launchBlocking':
            launched = Deferred(futures.flat(callee), Summary())
            self.check_blocking_work(arg_types, tok)
        if launching:
            for p, t, _ in arg_types:
                if p[0] == 'work' and futures.is_future(strip(t)):
                    self.import_future(strip(t), tok, pool=sig.name == 'launchParallel')
                    poll = self.future_operation(strip(t), 'poll')
                    if sig.name == 'launchParallel':
                        poll.effects.pop('block', None)
                        poll.uncertain.pop('block', None)
                    if sig.name == 'launchParallel' and self.env_proof(strip(t)) != frozenset():
                        self.asy_err("the future's environment is not proved Shareable without loans: loans never cross a pool launch (12.5)", tok, sig.name)
                    launched = Deferred(poll, self.future_operation(strip(t), 'destroy'), strip(t).deferred.pool_safe if strip(t).deferred is not None else False)
        # the library's `Shared` and `Mutex`, by identity: a program's own class of either name is checked as any other (D-3024)
        if self.call_label in ("method Shared.create", "method Mutex.create") and library_decl(call_decl):
            self.check_shared_shape([(t, e) for p, t, e in arg_types], al, env, tok, self.call_label.split(".")[0].split()[-1])
        if self.call_label == "method Array.filled" and call_decl is not None and call_decl.module == "fortis.prelude" and known(m.get("T", Unknown())):
            # D-1007 (X-894): `filled` makes N copies of a value it only reads, so the element type is Copyable (6.11), which
            # no linear type and no `dynamic I` is
            elem = m["T"]
            if not self.is_linear(elem) and not self.dc.is_copyable(strip(elem)):    # a linear one is E-OBL-001 already
                shown = diagnostic_types(elem)[0]
                self.typ("E-TYP-090", f"Array.filled copies its value into every element, so the element type must be Copyable; {shown} is not (6.11)", tok, "Copyable", shown, "Array.filled", "LANG-06-10")
        if self.call_label == "method List.at" and call_decl is not None and call_decl.module == "fortis.prelude" and known(m.get("T", Unknown())):
            self.check_list_at_copy(m["T"], tok)
        if self.call_label == "function reveal" and call_decl is not None and call_decl.module == "fortis.host" and known(m.get("T", Unknown())):
            # D-2984: `reveal` hands back a copy of a secret it only reads, as `List.at` does (6.11)
            elem = m["T"]
            if self.is_linear(elem) or not self.dc.is_copyable(strip(elem)):
                shown = diagnostic_types(elem)[0]
                self.typ("E-TYP-090", f"reveal hands back a copy of the secret's value, so its type must be Copyable; {shown} is not (6.11): "
                         "keep a Copyable value in the secret, or add `where T implements Copyable`", tok, "Copyable", shown, "reveal", "LANG-06-10")
        from checker import web_sessions
        web_sessions.check_call(self, call_decl, where, tok, m, arg_types)
        if call_decl is not None and library_decl(call_decl) and call_decl.module == "fortis.prelude" and call_decl.name in ("List", "Map"):
            # 8.4 lets a `List` or `Map` of a declared `fn` element type hold different lambdas, `List.of(f, g)` and
            # `[f, g]` among them; another generic call's parameter still takes one closure (D-2572)
            self.declared_fn_join(fn_seeds, arg_types, m)
        self.check_test_kit_call(call_decl, sig, tok)
        for p, t, e in arg_types:
            want = self.subst(p[1], m)
            moved = self.moved_place(e)
            if self.judged_now(p[1], m, want):
                # a declared function against a lambda-pinned parameter is the same clash as two lambdas (8.4).
                # `expect` would accept it: an empty identity is not a `closure_conflict`. One record, not both.
                if declared_vs_lambda(t, want):
                    shown, wanted = diagnostic_types(t, want)
                    self.typ("E-TYP-040", f"argument `{p[0]}` has type {shown}, expected {wanted}: {CLOSURE_WHY}", tokens(e)[0], wanted, shown, f"argument `{p[0]}`", "LANG-08-04")
                else:
                    # a loan (X-883); a value moved into a read or `editable` parameter is not lent but given up, so it
                    # is a temporary of the statement and every conversion check applies to it (7.6, DQ4; X-894)
                    self.lending = p[2] != "payload" and not p[2].lstrip(".").startswith("owned") and not moved
                    self.lending_place = self.lending and self.path_of_expr(e) is not None
                    self.expect_value(self.fine_type(e, t), want, e, f"argument `{p[0]}`")
                    self.lending = self.lending_place = False
            else:
                self.charge_boxing(t, want, tokens(e)[0])       # D-1102
                lent = p[2] != "payload" and not p[2].lstrip(".").startswith("owned") and not moved
                self.free_dynamic_checks(t, want, tokens(e)[0], f"argument `{p[0]}`", lent)   # D-1135
            reads = p[2] != "payload" and not p[2].lstrip(".").startswith("owned")
            temporary = (self.path_of_expr(e) is None and find(e, "markerExpr") is None) or moved
            if moved and dynamic_positions(t, want):
                temporary = False       # the conversion has judged it: a linear value never becomes `dynamic` (E-OBL-003)
            if self.is_linear(t) and temporary and reads and assignable(self.dc, converted(t, want) if dynamic_positions(t, want) else t, want)[0] is not False:
                self.obl_err("E-OBL-001", f"the linear value passed to `{p[0]}` is only loaned for the call and dropped afterwards; the parameter must be `owned`", tokens(e)[0], f"{tokens(e)[0].line}:{tokens(e)[0].col}", f"argument {p[0]}")
                self.temps_reported.add((tokens(e)[0].line, tokens(e)[0].col))   # the temporary's loss, reported once (X-862)
        # the callee's `where` bounds, and a generic owner's, hold for the type arguments the call fixes (6.10):
        # `MutexGuard[T].get` needs a Copyable T (D-171)
        owner_where, self.pending_owner_where = self.pending_owner_where, ()
        # These prelude signatures cannot discharge a linear payload on their dropping/short-circuit path. Every
        # collection operation that replaces or removes an element is here (10.7; X-1177, X-1181, D-1660): `set`
        # drops the value it replaces and the key it does not keep, `remove` drops the stored key (or member), `add`
        # drops a member already present, and a failed `push` or `set` drops what it was given.
        if where == "Array.set" and call_decl is not None and call_decl.module == "fortis.prelude" and "N" in m:
            # `Array.set` replaces in place and cannot fail, so its index needs the proof `a[i] = v` needs (6.7; D-1891)
            index = next(((t, e) for p, t, e in arg_types if p[0] == "index"), None)
            if index is not None:
                saved_coll, self.coll_path = self.coll_path, recv[0] if recv is not None else entry_coll_path
                try:
                    self.index_proof(Named("Array", (m.get("T", Unknown()), m["N"])), Named("Array", (m.get("T", Unknown()), m["N"])), index[0], index[1], tokens(index[1])[0], setting=True)
                finally:
                    self.coll_path = saved_coll
        dropping = DROPPING_TYPE_PARAMS.get(where, ()) if call_decl is not None and call_decl.module == "fortis.prelude" else ()
        for tp in dropping:
            if tp in m and self.is_linear(m[tp]):
                self.obl_err("E-OBL-003", dropping_message(where, tp, m[tp].show()), tok, f"{tok.line}:{tok.col}", tp, "LANG-10-02")
        if where in known_keys.BUILDERS and call_decl is not None and call_decl.module == "fortis.prelude":
            self.known_key_rule(where, m, arg_types, tok)
        if where in ("Map.add", "OrderedMap.add") and call_decl is not None and call_decl.module == "fortis.prelude":
            self.add_value_rule(where, m, tok)
        for tp, iface in list(owner_where) + list(sig.where):
            a = strip(m[tp]) if tp in m else None
            if a is None:
                continue
            want = self.subst(iface, m)
            if self.bound_holds(a, want) is False:
                display_0, display_1 = diagnostic_types(want, a)
                self.typ("E-TYP-090", f"{where} needs `{tp}` to implement {display_0}; {display_1} does not (6.10)", tok, display_0, display_1, where, "LANG-06-10")
        # a callee holding one of its own type parameters by value (an `owned` argument that is the parameter or a
        # structure whose linearity depends on it) cannot be instantiated at a linear type unless it declares that
        # parameter `T: linear` (6.12, 10.7; X-519); a generic owner's type parameters are judged as the callee's own,
        # against the owner's `T: linear` (D-2010). A by-value result or callback result also holds the parameter, even
        # inside Outcome (D-596), and so does an `editable` parameter that holds it by value, whose body may drop one (D-1890).
        self.linear_holders(sig, m, where, tok, call_decl)
        for p in params:
            if p[0] not in bound and not p[2].startswith("...") and not self.has_default(sig, p[0]) and not unknown_named:
                self.typ("E-TYP-050", f"{where} needs argument `{p[0]}`", tok, p[0], "absent", where, "LANG-05-09")
        for tp in sig.type_params:
            if tp not in m and "$ambiguous:" + tp in m:
                self.typ("E-TYP-160", f"type argument `{tp}` of {where} is ambiguous between dynamic interface instantiations: annotate an argument or the receiving binding (6.10)", tok, "one interface instantiation", "ambiguous interface instantiations", tok.text, "LANG-06-11")
                m[tp] = Unknown("ambiguous inference")
        unknown_args = any(not known(strip(t)) for _, t, _ in arg_types)
        if not unknown_args and not self.has_free(self.subst(sig.ret, m)):
            # a type parameter the result does not name is fixed by the arguments alone: `null` fixes nothing, so
            # `label(null, …)` leaves `T` unfixed (6.10, X-513); one the result names is reported where the result is used
            for tp in sig.type_params:
                if tp not in m:
                    self.typ("E-TYP-160", f"type argument `{tp}` of {where} is fixed by none of the arguments (`null` fixes nothing): pass a value of a typed optional (6.10)", tok, "an argument that fixes it", "an unfixed type argument", tok.text, "LANG-06-11")
                    break
        for p, t, e in arg_types:
            want = self.subst(p[1], m)
            if call_decl is not None and call_decl.kind in ("enum", "type") and not library_decl(call_decl) and not self.dc.view_newtype(call_decl.as_named()):
                self.check_stored_type(self.with_closure(want, t), tokens(e)[0], True)
            if p[2].lstrip(".") == "owned" and not (call_decl is not None and library_decl(call_decl)):
                for hs, ws in self.closure_values(t, want):
                    roots = set(self.captured_loans(hs))
                    path = self.path_of_expr(e)
                    if hs.origin and not roots:
                        roots = {l.owner for l in self.own.loans if path is not None and l.holder == root_of(path)} or {hs.origin}
                    if any(r != "static" for r in roots):
                        if not ws.origin:
                            self.own_err("E-OWN-053", f"owned callback `{p[0]}` holds captured loans but its parameter type names no region (8.3)", tokens(e)[0], p[0], "loan-carrying callback without an origin", "LANG-07-06")
                        else:
                            source = next((self.path_of_expr(ae) for ap, _, ae in arg_types if ap[0] == ws.origin), None)
                            source = recv[0] if source is None and ws.origin == "self" and recv is not None else source
                            allowed = root_of(self.own.owner_path(source)) if source is not None else ws.origin
                            if any(r != "static" and root_of(r) != allowed for r in roots):
                                self.own_err("E-OWN-050", f"owned callback `{p[0]}` borrows outside its declared region `{ws.origin}` (8.3)", tokens(e)[0], p[0], "callback capture from a different origin", "LANG-07-06")
        storage = dict(m)
        for p, t, _ in arg_types:
            if p[2].lstrip(".") in ("owned", "payload"):
                self.storage_bind(p[1], t, storage)
            elif isinstance(p[1], FnT) and isinstance(strip(t), FnT):
                self.storage_bind(p[1].ret, strip(t).ret, storage)
        storage_result = self.subst(sig.ret, storage)
        self.check_stored_type(storage_result, tok)
        if call_decl is not None and call_decl.kind in ("class", "enum"):
            self.check_stored_type(call_decl.as_named(tuple(storage.get(p, TypeParam(p)) for p in call_decl.type_params)), tok)
        self.check_storage_call(sig, storage, call_decl, where, tok)
        result = self.result_of(sig, self.widened_args(sig.ret, m, fixed), unknown_args=unknown_args, failures=callee.failures)
        if call_decl is not None and call_decl.module == "fortis.prelude":
            if call_decl.kind == "func" and call_decl.name == "annotate":
                arg = next((t for p, t, _ in arg_types if p[0] == sig.params[0][0]), FAILURE)
                result = with_failures(result, failure_set(arg))
            elif call_decl.name == "Outcome" and sig.name in ("success", "failure"):
                # a result whose type argument nothing fixed stays unknown and carries no set (D-2011)
                arg = next((t for p, t, _ in arg_types if p[0] == sig.params[0][0]), FAILURE)
                result = with_failures(result, FailureSet() if sig.name == "success" else failure_set(arg))
            elif call_decl.kind == "class" and call_decl.name in FAMILY_TYPES and sig.name in ("abs", "min", "max", "clamp"):
                result = self.integer_function(call_decl.name, sig, arg_types, result, tok)
            elif call_decl.kind == "class" and fx.result_failures(f"{call_decl.name}.{sig.name}") is not None:
                # the failure it returns has the kind the data names, `FailureAggregate` (10.6; X-1401)
                result = with_failures(result, fx.result_failures(f"{call_decl.name}.{sig.name}"))

        returned = self.subst(callee.returned, m) if callee.returned is not None else None
        known_body = call_decl is not None and (call_decl.module == self.module or call_decl.module in self.dc.lib.modules)
        if returned is None and sig.body is not None and 'trusted' not in sig.modifiers and known_body:
            result = futures.map_values(result, lambda value, path: value if value.deferred is not None else dataclasses.replace(value, deferred=Deferred(Summary(), Summary())))
        if returned is not None:
            returned = self.resolve_future_type(returned, future_mapping, tok, receiver_path, arg_places, env)
            if "try" in sig.modifiers:
                returned = Named('Outcome', (returned,))
            if "async" in sig.modifiers:
                returned = Named('Future', (returned,))
            result = self.with_closure(result, returned)
        if deferred is not None and futures.is_future(result):
            result = dataclasses.replace(result, deferred=deferred)
        if launched is not None and futures.is_future(result):
            result = dataclasses.replace(result, deferred=launched)
        self.check_stored_type(result, tok)
        if self.final_pass and self.architecture_enabled and call_decl is not None and m:
            from checker import architecture
            self.architecture_calls.append(architecture.call_fact(self, call_decl, sig, m, tok))
        return result

    def widened_args(self, ret: Type, m: Dict[str, Type], fixed: Set[str]) -> Dict[str, Type]:
        """The type arguments the result is built with (6.10, X-513): one that only the arguments fixed and that the result
        names inside a type argument (`List.of`'s `List[T]`) takes an integer argument's base type, as an unannotated
        binding does (5.1), the interval staying a fact of the argument, so `List.of(i)` with `i: Int` known to be 4 is a
        `List[Int]` and not a `List[Int<4..4>]` that type arguments' invariance (6.3) would set apart from `List[Int]`. A
        result that is the parameter itself (`same(x)`) keeps the argument's interval, the value passing through."""
        inner = self.nested_tparams(ret) - fixed
        if not any(tp in m and isinstance(strip(m[tp]), Refined) and self.is_int(m[tp]) for tp in inner):
            return m
        out = dict(m)
        for tp in inner:
            if tp in out and isinstance(strip(out[tp]), Refined) and self.is_int(out[tp]):
                out[tp] = self.widened(strip(out[tp]))
        return out

    def nested_tparams(self, t: Type) -> Set[str]:
        """The type parameters a type names inside a type argument (`T` in `List[T]` and `Box[T]?`, not in `T?`)."""
        if isinstance(t, Named): return set().union(*[self.tparams_of(a) for a in t.args]) if t.args else set()
        if isinstance(t, (OptionalT, LoanT)): return self.nested_tparams(t.inner)
        if isinstance(t, TupleT): return set().union(*[self.nested_tparams(x) for x in t.items]) if t.items else set()
        return set()

    def check_param_defaults(self, sig: Sig, label: str):
        """Each parameter default (5.8) is typed where it is declared, against the parameter's type, under a label of its
        own: outside every body, so it cannot create the capabilities either (D-149)."""
        if sig.node is None:
            return
        self.check_defaults(find_all(sig.node, "param"), {pn: pt for pn, pt, _ in sig.params}, label)

    def check_defaults(self, params: list, types: Dict[str, Type], label: str):
        for p in params:
            ce = tree_mod.child(p, "constExpr")
            ts = [t for t in direct_tokens(p) if t.text != "..."]
            if ce is None or not ts or ts[0].text not in types:
                continue
            self.decl_context(f"default of parameter `{ts[0].text}` of {label}")
            want = types[ts[0].text]
            fixed = known(strip(want)) and not self.has_free(want)
            t = self.infer(ce, Env(), expected=want if fixed else None)
            if fixed:
                self.expect(t, want, tokens(ce)[0], f"default of `{ts[0].text}`")

    @staticmethod
    def arg_nodes(al) -> list:
        """The arguments of an argument list: `arg` in an expression, `constArg` in a constant expression (D-149)."""
        return [a for a in children(al) if name(a) in ("arg", "constArg")] if al is not None else []

    @staticmethod
    def arg_expr(a):
        """An argument's expression: `expr`, or a constant argument's `constExpr`."""
        return find(a, "expr") if name(a) == "arg" else tree_mod.child(a, "constExpr")

    def const_term(self, node, env: Env, expected) -> Type:
        """A term of a constant expression (grammar constTerm: a constant, a field or parameter default), typed like the
        expression it spells; before, every one was left untyped (D-149). `const_depth` counts the constant expressions
        being typed, where a route group may be named and built (D-3116)."""
        self.const_depth += 1
        try:
            return self.const_term_typed(node, env, expected)
        finally:
            self.const_depth -= 1

    def const_term_typed(self, node, env: Env, expected) -> Type:
        kids = children(node)
        first = kids[0]
        if isinstance(first, Token):
            if first.text == "null":
                return OptionalT(NEVER)
            if first.text == "(":
                es = [c for c in kids if name(c) == "constExpr"]
                if len(es) > 1:
                    return self.const_tuple(es, env, expected)
                return self.infer(es[0], env, expected)
            if first.text == "-":
                return self.negated(first, kids[1], env, expected)
            if first.text == "{":
                ks = [tokens(k)[0] for k in kids if name(k) == "ident"] or [k for k in kids if isinstance(k, Token) and k.kind in ("LOWER", "UPPER", "KW")]
                es = [c for c in kids if name(c) == "constExpr"]
                if any(k.kind == "UPPER" for k in ks):
                    vm = self.variant_map_expected(expected)
                    if vm is not None:
                        return self.variant_map_literal(node, ks, es, vm, env, constant=True)
                    self.variant_map_unexpected(node, expected)
                    for e in es:
                        self.infer(e, env)
                    return Unknown("variant map")
                return RecordT(tuple((k.text, self.infer(e, env)) for k, e in zip(ks, es)))
            if first.kind == "LOWER":
                ms = [tokens(k)[0] for k in kids if name(k) == "memberName"]
                if not ms:
                    value = self.const_value_type(first.text)
                    if value is not None:
                        return value
                    return self.fact_type(first.text, self.root_type(first, env))
                if first.text in self.aliases and len(ms) == 1:
                    d = self.table.get(first.text + "." + ms[0].text)
                    self.entry_main_ref(d, ms[0])
                    if d is not None and d.kind == "const":
                        used = self.const_use_type(d)
                        if used is not None:
                            return used
                # a field of a constant is not a constant expression (5.1; X-1317, D-2074): it was Unknown, the
                # interpreter read the whole value and the VM refused it
                part = self.const_part_read(node)
                if part is not None:
                    field, path, c = part
                    self.typ("E-TYP-040", f"`{path}` reads a part of the constant `{c.name}`, which is not a constant expression (5.1): a constant expression names a constant, never a field of one", field,
                             "a constant expression", f"a field of {c.name}", path, "LANG-04-02")
                    return Unknown("not constant")
                return Unknown("constant path")
            return Unknown("constant term")
        if name(first) == "literal":
            bad = self.const_hole_problem(first)
            if bad is not None:
                at, src, what = bad
                self.typ("E-TYP-040", f"`${{{src}}}` in a constant's string is not a constant expression (5.1): a hole is evaluated where its string is built, so it is a constant expression itself, which {what}",
                         at, "a constant expression", what, "${" + src + "}", "LANG-04-02")
            saved, self.const_string = self.const_string, True     # its holes' values are shown at each read (D-3111)
            try:
                return self.infer(first, env, expected)
            finally:
                self.const_string = saved
        if name(first) == "typeRef":
            bad = self.nonconstant_term(node)
            if bad is not None:
                self.typ("E-TYP-040", f"`{bad[1]}(…)` is not a constant expression (4.2): a constant, a field default or a parameter default calls only constructors, enum variants, the `fortis` package's `Type.of` constructors and a derived `Type.default()`", bad[0], "a constant expression", f"a call of {bad[1]}", bad[1], "LANG-04-02")
                return Unknown("not constant")
            value = self.assoc_const_term(node)
            if value is not None:
                return value
            return self.type_primary(node, env, expected)
        return Unknown("constant term")

    def const_tuple(self, es: list, env: Env, expected) -> Type:
        """A tuple of constant expressions, `(1, "a")` (5.1; X-1415): typed as the tuple literal it spells, each item
        against the expected tuple's item. A map literal in a constant writes one per entry. fortis-types `const_tuple`
        is the same."""
        exp = self._peel_expected(expected)
        return TupleT(tuple(self.infer(e, env, expected=exp.items[i] if isinstance(exp, TupleT) and i < len(exp.items) else None)
                            for i, e in enumerate(es)))

    def const_arith(self, kids: list, env: Env) -> Type:
        """A constant expression's arithmetic (grammar constExpr: terms and operators in one flat list): `*`, `/` and `%`
        bind tighter than `+` and `-`, so each product is typed first, then the sum; every term is typed (D-149)."""
        groups, ops = [[kids[0]]], []
        for i in range(1, len(kids) - 1, 2):
            if kids[i].text in ("+", "-"):
                ops.append(kids[i])
                groups.append([kids[i + 1]])
            else:
                groups[-1] += [kids[i], kids[i + 1]]
        total = None
        for gi, g in enumerate(groups):
            t = self.infer(g[0], env)
            for j in range(1, len(g) - 1, 2):
                t = self.arith(g[j], t, self.infer(g[j + 1], env))
            total = t if total is None else self.arith(ops[gi - 1], total, t)
        return total

    def note_inferred_const(self, module: str, name: str, t: Type) -> None:
        """Remember an unannotated constant's initialiser type for every module of this check (D-54.4)."""
        if known(strip(t)):
            self.dc.session.inferred_consts[(module, name)] = t

    def inferred_const(self, module: str, name: str) -> Optional[Type]:
        t = self.dc.session.inferred_consts.get((module, name))
        if t is not None and known(strip(t)):
            return t
        return None

    def const_use_type(self, d) -> Optional[Type]:
        """The type of a constant at a use: its declared type, else the initialiser's type from this check."""
        if d.alias is not None and known(strip(d.alias)):
            return d.alias
        stored = self.inferred_const(d.module, d.name)
        if stored is not None:
            return stored
        if d.module == self.module:
            value = self.const_value_type(d.name)
            if value is not None:
                return value
        return d.alias

    def seed_consts(self, mtree) -> None:
        """Note this module's unannotated constants and discard the records. A package check runs this on every
        module before typing any of them (D-54.4)."""
        for imp in tree_mod.imports(mtree):
            if imp["members"] is None:
                self.aliases[imp["alias"] or imp["path"][-1]] = ".".join(imp["path"])
        for d in [d for d in self.table.decls.values() if d.kind == "const" and d.module == self.module]:
            self.const_value_type(d.name)
        # and its classes' and enums' unannotated associated constants (9.3; X-1317)
        for d in [d for d in self.table.decls.values() if d.kind in ("class", "enum") and d.module == self.module]:
            for m, t in list(d.constants.items()):
                if not known(strip(t)):
                    self.assoc_const_value_type(d, m)
        del self.records[:]

    def const_value_type(self, nm: str) -> Optional[Type]:
        """Inside a constant expression a constant stands for its value (4.2: constants are built at load, before any
        code runs), so arithmetic over it is proved on the value: the type its initialiser gives, when that fits the
        declared type. Its initialiser's own records are reported where it is declared (D-149)."""
        d = self.table.get(nm)
        if d is None or d.kind != "const" or d.node is None or d.module != self.module or nm in self.const_stack:
            return None
        ce = tree_mod.child(d.node, "constExpr")
        if ce is None:
            return None
        self.const_stack.add(nm)
        before = len(self.records)
        try:
            t = self.infer(ce, Env())
        finally:
            del self.records[before:]
            self.const_stack.discard(nm)
        if not known(strip(t)):
            return None
        if tree_mod.child(d.node, "type") is not None and assignable(self.dc, t, d.alias)[0] is not True:
            return None
        # an unannotated constant's type is its initialiser's (4.2; D-54.4). The session keeps it: an import
        # holds a separate declaration, whose alias stays Unknown("inferred const").
        if tree_mod.child(d.node, "type") is None:
            d.alias = t
            self.note_inferred_const(d.module, d.name, t)
        return t

    def assoc_const_term(self, node) -> Optional[Type]:
        """`Type.name` in a constant expression of the module that declares `Type`: the associated constant stands for
        its value, as a module constant does (4.2, 9.3; X-1317). None leaves the term to `type_primary`."""
        m = tree_mod.child(node, "memberName")
        tr = tree_mod.child(node, "typeRef")
        if m is None or tr is None or any(t.text == "(" for t in direct_tokens(node)):
            return None
        rts = direct_tokens(tr)
        if find(tr, "typeArgs") is None and find(tr, "refinement") is None:
            # an owner's unwritten type arguments are left to the read, as in a body (6.10, X-1319; X-1335)
            d = self.table.get(rts[0].text + "." + rts[2].text) if rts[0].kind == "LOWER" and len(rts) > 2 else self.table.get(rts[0].text)
        else:
            d = self.decl_of(self.dc.type_of_ref(tr))
        if rts[0].kind == "LOWER" and len(rts) > 2:
            d = self.table.get(rts[0].text + "." + rts[2].text) or d       # `alias.Type`, as type_primary reads it
        mt = tokens(m)[0].text
        if d is None or d.kind not in ("class", "enum") or mt not in d.constants or d.module != self.module:
            return None
        return self.assoc_const_value_type(d, mt)

    @staticmethod
    def assoc_const_node(d: Decl, m: str):
        """The `constDecl` of the associated constant `m` of the class or enum `d` (an enum's member is the class member
        `enumMember` wraps, D-1874), or None."""
        for c in children(d.node) if d.node is not None else []:
            if name(c) not in ("classMember", "enumMember"):
                continue
            member = tree_mod.child(c, "classMember") if name(c) == "enumMember" else c
            cd = tree_mod.child(member, "constDecl") if member is not None else None
            if cd is not None and next((t.text for t in direct_tokens(cd) if t.kind == "LOWER"), None) == m:
                return cd
        return None

    def assoc_const_type(self, d: Decl, m: str) -> Type:
        """The type of `Type.m` at a use: its declared type, else its initialiser's, kept for every module of the check,
        exactly as a module constant's (4.2, 9.3; D-54.4, X-1317). Before, an unannotated one was Unknown and accepted
        anywhere (D-2070)."""
        t = d.constants[m]
        if known(strip(t)):
            return t
        stored = self.inferred_const(d.module, f"{d.name}.{m}")
        if stored is not None:
            return stored
        if d.module == self.module:
            value = self.assoc_const_value_type(d, m)
            if value is not None:
                return value
        return t

    def assoc_const_value_type(self, d: Decl, m: str) -> Optional[Type]:
        """An associated constant's value type, as `const_value_type` gives a module constant's (4.2, 9.3; X-1317): the
        type its initialiser gives when that fits the declared type; an unannotated one's type is its initialiser's,
        noted for the check. Its initialiser's own records are reported where it is declared."""
        key = f"{d.name}.{m}"
        if d.module != self.module or key in self.const_stack:
            return None
        cd = self.assoc_const_node(d, m)
        ce = tree_mod.child(cd, "constExpr") if cd is not None else None
        if ce is None:
            return None
        self.const_stack.add(key)
        before = len(self.records)
        try:
            t = self.infer(ce, Env())
        finally:
            del self.records[before:]
            self.const_stack.discard(key)
        if not known(strip(t)):
            return None
        if tree_mod.child(cd, "type") is not None:
            return t if assignable(self.dc, t, d.constants[m])[0] is True else None
        self.note_inferred_const(d.module, key, t)
        return t

    def const_cycle(self, start: Tuple[str, ...]) -> Optional[List[str]]:
        """The constants a constant's initialiser reaches back to it through, from it to itself, or None (4.2, 9.3; X-1317).
        A constant is built once at load from the constants its initialiser names (`name`, `module.name`, `Type.name`)
        and the field defaults a constructor or a derived `default()` it calls evaluates, so one that reaches itself has
        no value: the interpreter and the VM recursed until the stack ran out and native code hung (D-2072). The walk
        follows each name in the module that declares the initialiser (fortis-types `const_cycle`)."""
        def shown(key) -> str:
            return key[2] if key[0] == "const" else f"{key[2]}.default()" if key[0] == "default" else f"{key[2]}.{key[3]}"
        seen: Set[Tuple[str, ...]] = set()
        stack: List[Tuple[Tuple[str, ...], List[str]]] = [(start, [shown(start)])]
        while stack:
            key, path = stack.pop()
            for nxt in self.const_refs(key):
                if nxt == start:
                    return path + [shown(start)]
                if nxt not in seen:
                    seen.add(nxt)
                    stack.append((nxt, path + [shown(nxt)]))
        return None

    def const_table(self, module: str):
        """The declaration table of the module a constant is declared in: this module's, or one the check loaded."""
        if module == self.module:
            return self.table
        for (_, path), sub in list(self.dc.session.loaded.items()):
            if path == module:
                return sub
        return None

    def const_refs(self, key: Tuple[str, ...]) -> List[Tuple[str, ...]]:
        """The constants the initialiser of `key` names, and the field defaults a constructor or a derived `default()` it
        calls evaluates: ("const", module, name), ("assoc", module, Type, name) or ("field", module, Type, field)."""
        table = self.const_table(key[1])
        if table is None:
            return []
        d = table.get(key[2])
        if d is None or d.module != key[1]:
            return []
        if key[0] == "default":
            return self.derived_default_refs(table, d)
        if key[0] == "const":
            ce = tree_mod.child(d.node, "constExpr") if d.kind == "const" and d.node is not None else None
        elif key[0] == "assoc":
            cd = self.assoc_const_node(d, key[3]) if d.kind in ("class", "enum") else None
            ce = tree_mod.child(cd, "constExpr") if cd is not None else None
        else:
            ce = self.field_default_node(d, key[3]) if d.kind == "class" else None
        out: List[Tuple[str, ...]] = []
        for term in find_all(ce, "constTerm") if ce is not None else []:
            kids = children(term)
            first = kids[0] if kids else None
            if isinstance(first, Token) and first.kind == "LOWER":
                ms = [tokens(k)[0].text for k in kids if name(k) == "memberName"]
                c = table.get(f"{first.text}.{ms[0]}") if ms else None
                if c is None or c.kind != "const":
                    c = table.get(first.text)
                if c is not None and c.kind == "const" and c.node is not None:
                    out.append(("const", c.module, c.name))
            elif name(first) == "typeRef":
                ts = [t.text for t in tokens(first) if t.kind in ("LOWER", "UPPER")]
                upper = next((t for t in ts if t[:1].isupper()), None)
                if upper is None:
                    continue
                owner = table.get(f"{ts[0]}.{upper}") if ts[0] != upper else table.get(upper)
                if owner is None:
                    continue
                mn = tree_mod.child(term, "memberName")
                member = tokens(mn)[0].text if mn is not None else None
                if not any(t.text == "(" for t in direct_tokens(term)):
                    # read from the declaration's own text: a module of an import cycle may be seen as its heads (D-38)
                    if member is not None and owner.kind in ("class", "enum") and self.assoc_const_node(owner, member) is not None:
                        out.append(("assoc", owner.module, owner.name, member))
                    continue
                # a constructor evaluates the defaults of the fields it is not given, a derived `default()` all of them
                if owner.kind != "class":
                    continue
                if member == "default":
                    out.append(("default", owner.module, owner.name, ""))
                    continue
                if member is not None or any(isinstance(k, Token) and k.kind == "UPPER" for k in kids[1:]):
                    continue
                named = self.constructor_fields(term)
                for f in self.field_defaults(owner):
                    if f not in named:
                        out.append(("field", owner.module, owner.name, f))
        if ce is not None:
            out.extend(self.hole_const_refs(table, ce))
        return out

    def derived_default_refs(self, table, d: Decl) -> List[Tuple[str, ...]]:
        """What a derived `Type.default()` evaluates: each field's written default, and for a field written without one
        its type's own derived `default()` (6.10), recursively and in the module that declares the type, so
        `const root: A = A.default()` with `A { b: B }` and `B { back: A? = root }` reaches itself (X-1335; fortis-types
        `derived_default_refs`)."""
        out: List[Tuple[str, ...]] = []
        if d.kind != "class":
            return out
        written = set(self.field_defaults(d))
        for f, (ft, _, _) in d.fields.items():
            if f in written:
                out.append(("field", d.module, d.name, f))
                continue
            s = strip(ft)
            fd = table.get(s.name) if isinstance(s, Named) else None
            if fd is not None and fd.kind == "class" and any(n == "Default" for n, _ in fd.derives):
                out.append(("default", fd.module, fd.name, ""))
        return out

    def hole_const_refs(self, table, ce) -> List[Tuple[str, ...]]:
        """The constants named in the `${…}` holes of a constant expression's strings (`const a: String = "${b}"`): a hole
        is evaluated where its string is built (3.6), so a constant reaches what its holes read (X-1335; fortis-types
        `hole_const_refs`)."""
        own = {id(t) for t in tokens(ce)}
        hole = [t for t in with_hole_tokens(tokens(ce)) if id(t) not in own]
        out: List[Tuple[str, ...]] = []
        def at(i: int) -> Optional[Token]:
            return hole[i] if 0 <= i < len(hole) else None
        for i, t in enumerate(hole):
            if at(i - 1) is not None and at(i - 1).text == ".":
                continue
            dot, nxt, third = at(i + 1), at(i + 2), at(i + 3)
            owner, member = None, None
            if t.kind == "LOWER" and dot is not None and dot.text == "." and nxt is not None and nxt.kind == "UPPER" and third is not None and third.text == "." and at(i + 4) is not None:
                owner, member = table.get(f"{t.text}.{nxt.text}"), at(i + 4).text      # `alias.Type.name`
            elif t.kind == "UPPER" and dot is not None and dot.text == "." and nxt is not None and nxt.kind == "LOWER":
                owner, member = table.get(t.text), nxt.text                             # `Type.name`
            elif t.kind == "LOWER":
                c = table.get(f"{t.text}.{nxt.text}") if dot is not None and dot.text == "." and nxt is not None and nxt.kind == "LOWER" else None
                if c is None or c.kind != "const":
                    c = table.get(t.text)
                if c is not None and c.kind == "const" and c.node is not None:
                    out.append(("const", c.module, c.name))
                continue
            if owner is not None and owner.kind in ("class", "enum") and member is not None and self.assoc_const_node(owner, member) is not None:
                out.append(("assoc", owner.module, owner.name, member))
        return out

    @staticmethod
    def field_defaults(d: Decl) -> List[str]:
        """The fields of a class whose declarations give a default, in declaration order."""
        out = []
        for m in children(d.node) if d.node is not None else []:
            fd = tree_mod.child(m, "fieldDecl") if name(m) == "classMember" else None
            if fd is not None and tree_mod.child(fd, "constExpr") is not None:
                out.append(direct_tokens(fd)[0].text)
        return out

    @staticmethod
    def field_default_node(d: Decl, f: str):
        """The default of the field `f` of the class `d`, or None."""
        for m in children(d.node) if d.node is not None else []:
            fd = tree_mod.child(m, "fieldDecl") if name(m) == "classMember" else None
            if fd is not None and direct_tokens(fd)[0].text == f:
                return tree_mod.child(fd, "constExpr")
        return None

    @staticmethod
    def constructor_fields(term) -> Set[str]:
        """The fields a constructor term names: each labelled argument's label, and each argument that is a bare name
        (a pun, `P(k)` for `P(k: k)`)."""
        out: Set[str] = set()
        al = tree_mod.child(term, "constArgList")
        for a in [c for c in children(al) if name(c) == "constArg"] if al is not None else []:
            dts = direct_tokens(a)
            if len(dts) >= 2 and dts[0].kind == "LOWER" and dts[1].text == ":":
                out.add(dts[0].text)
            else:
                ce = tree_mod.child(a, "constExpr")
                ts = tokens(ce) if ce is not None else []
                if len(ts) == 1 and ts[0].kind == "LOWER":
                    out.add(ts[0].text)
        return out

    def report_const_cycle(self, key: Tuple[str, ...], tok: Token) -> bool:
        """E-TYP-040 at a constant whose initialiser reaches back to it (4.2; X-1317, D-2072); True when reported."""
        cycle = self.const_cycle(key)
        if cycle is None:
            return False
        chain = " -> ".join(f"`{c}`" for c in cycle)
        self.typ("E-TYP-040", f"constant `{cycle[0]}` is built from itself ({chain}): a constant's initialiser names only constants that are built without it (4.2)",
                 tok, "a constant built from other constants", " -> ".join(cycle), cycle[0], "LANG-04-02")
        return True

    def nonconstant_term(self, node) -> Optional[Tuple[Token, str]]:
        """A constant term `Type.member(args)` that is not a constant expression (4.2): only a constructor, an enum
        variant, a `Type.of` constructor of the `fortis` package and a derived `Type.default()` are (D-149). The owner
        is read as `assoc_const_term` reads it, by its declaration: a `typeRef` is no `type` node, so reading it as one
        found none and let every type's `of` and `default` run program code in a constant (D-3023); a library type is
        known by its identity, never by its module's spelling (D-3020)."""
        m = tree_mod.child(node, "memberName")
        tr = tree_mod.child(node, "typeRef")
        if m is None or tr is None or not any(t.text == "(" for t in direct_tokens(node)):
            return None
        mt = tokens(m)[0]
        rts = direct_tokens(tr)
        d = self.table.get(rts[0].text + "." + rts[2].text) if rts[0].kind == "LOWER" and len(rts) > 2 else self.table.get(rts[0].text)
        if mt.text == "of":
            ok = d is None or d.kind == "unknown" or library_decl(d)
        elif mt.text == "default":
            ok = d is None or d.kind == "unknown" or self.constant_default(d)
        else:
            ok = False
        return None if ok else (mt, "".join(t.text for t in tokens(tr)) + "." + mt.text)

    def check_test_kit_call(self, call_decl, sig, tok) -> None:
        """`fortis.security.testing` is test code (LR 14; X-1417): its members are called only in a `test` or
        `property` body, a lambda written there, or a function of a package's test module (`E-TYP-120`)."""
        if call_decl is None or call_decl.module != "fortis.security.testing" or self.in_test_code:
            return
        if self.module in getattr(self.dc.lib, "test_modules", ()):
            return
        self.typ("E-TYP-120", f"`{call_decl.name}.{sig.name}` outside a `test` or `property` body or a test module: `fortis.security.testing` is test code (14)",
                 tok, "a test or property body, or a test module", self.current_label or "a function body", sig.name, "LANG-14-04")

    def constant_default(self, d: Decl) -> bool:
        """Whether `d.default()` is a constant expression (5.1; D-3023, D-3022): the library's, or a derived one that
        runs no `default()` a program wrote by hand for a field written without an initialiser, at any depth."""
        return library_decl(d) or (any(n == "Default" for n, _ in d.derives) and self.dc.hand_default(d.as_named()) is None)

    def const_part_read(self, node):
        """For a constant term `name.member…` that reads a field of a constant (`origin.x`, `alias.origin.x`), (the field's
        token, the path written, the constant), else None (5.1; X-1317, D-2074). fortis-types' `const_part_read`."""
        kids = children(node)
        first = kids[0] if kids else None
        ms = [tokens(k)[0] for k in kids if name(k) == "memberName"]
        if not isinstance(first, Token) or first.kind != "LOWER" or not ms:
            return None
        if first.text in self.aliases:
            c, field = self.table.get(first.text + "." + ms[0].text), (ms[1] if len(ms) > 1 else None)
        else:
            c, field = self.table.get(first.text), ms[0]
        if c is None or field is None or c.kind != "const":
            return None
        return field, ".".join([first.text] + [m.text for m in ms]), c

    def const_hole_problem(self, node) -> Optional[Tuple[Token, str, str]]:
        """The first `${…}` hole of a constant expression's strings that is not a constant expression itself, at any depth,
        as (its string's token, its source, why), or None (5.1; D-3022, D-3111). A hole is evaluated where its string is
        built, so it is held to the rule of any constant expression, read on its syntax tree (grammar constExpr): a
        call it makes is a constructor's, a variant's, the library's `Type.of` or a constant `Type.default()`, and no
        function, method, lambda or call of a value runs. fortis-types' `const_hole_problem`."""
        for tk in tokens(node):
            if tk.kind != "STR" or "${" not in tk.text:
                continue
            for k, src in enumerate(hole_sources(tk)):
                try:
                    ce = self.dc.lib.rec.parse(self.hole_tokens(tk, k, src), "constExpr")
                except Exception:  # noqa: BLE001
                    return tk, src, "calls only a constructor, an enum variant, the library's `Type.of` or a derived `Type.default()`, and reads only constants and literals"
                for term in find_all(ce, "constTerm"):
                    bad = self.nonconstant_term(term)
                    if bad is not None:
                        return tk, src, f"calls `{bad[1]}(…)`, which is no constructor, the library's `Type.of` or a derived `Type.default()`"
                    part = self.const_part_read(term)
                    if part is not None:
                        return tk, src, f"reads `{part[1]}`, a part of the constant `{part[2].name}`, where it names only a constant, never a field of one"
                inner = self.const_hole_problem(ce)
                if inner is not None:
                    return tk, src, inner[2]
        return None

    def nonconstant_call(self, node) -> Optional[Token]:
        """The first call in an expression outside its `fn` literals, or None: aspect arguments are compile-time
        constants (11.8), so `@caps(Host.capabilities())` runs nothing (D-149)."""
        if node is None or isinstance(node, Token):
            return None
        n = name(node)
        if n == "lambda":
            return None
        if n == "methodCall":
            m = tree_mod.child(node, "memberName")
            return tokens(m)[0] if m is not None else tokens(node)[0]
        if n == "postfix" and direct_tokens(node) and direct_tokens(node)[0].text == "(":
            return direct_tokens(node)[0]
        if n == "primaryExpr" and tree_mod.child(node, "memberName") is not None and any(t.text == "(" for t in direct_tokens(node)):
            return tokens(tree_mod.child(node, "memberName"))[0]
        for c in children(node):
            r = self.nonconstant_call(c)
            if r is not None:
                return r
        return None

    def decl_context(self, label: str):
        """A constant, a default or a class constant is typed outside every body: a fresh activation under a label of
        its own, whose effects belong to no function's summary (D-149)."""
        self.facts, self.own, self.depth, self.eff = Facts(), Owners(), 0, Summary()
        self.reported, self.schema, self.caps_calls, self.discharges = set(), None, 0, []
        self.self_type, self.self_mode, self.ret_type, self.in_try, self.ctx, self.loop_labels = None, "self", None, False, [], []
        self.current_label, self.current_pure = label, False

    def has_default(self, sig: Sig, pname: str) -> bool:
        if sig.node is None:
            return False
        for p in find_all(sig.node, "param"):
            ts = [t for t in direct_tokens(p) if t.text != "..."]
            if ts and ts[0].text == pname:
                # the default is the parameter's own `= constExpr`, never a bound inside its refined type (D-62)
                return tree_mod.child(p, "constExpr") is not None
        return False

    def is_lambda(self, e) -> bool:
        """A lambda value, including one wrapped in parentheses (8.4)."""
        return self.lambda_literal(e) is not None

    def lambda_literal(self, e):
        """The lambda literal that expression `e` is, including one wrapped in parentheses (8.4), else None.

        `(fn ...)(1)` is a call: a postfix on the group is not a lambda value. A bare lambda's
        first token is a lambda keyword; parentheses hide that token, so a group with an empty
        postfix is peeled and the inner expression is judged again. A lambda nested inside another
        expression (a call's argument, a branch) is not the expression's value (D-1509)."""
        node = e
        while node is not None:
            if name(node) == "lambda":
                return node
            if name(node) == "postfixExpr":
                if any(name(c) == "postfix" for c in children(node)):
                    return None
                node = tree_mod.child(node, "primaryExpr")
                continue
            if name(node) == "primaryExpr":
                dts = direct_tokens(node)
                if dts and dts[0].text == "(":
                    node = tree_mod.child(node, "expr")
                    continue
                return tree_mod.child(node, "lambda")
            kids = [c for c in children(node) if name(c) is not None]
            ops = [c for c in children(node) if isinstance(c, Token) and c.kind not in ("NL", "NEWLINE")]
            if len(kids) == 1 and not ops:
                node = kids[0]
                continue
            ts = tokens(node)
            if bool(ts) and ts[0].text in ("fn", "pure", "noalloc", "async", "try"):
                return find(node, "lambda")
            return None
        return None

    def join_pin(self, pt: Type, t: Type, m: Dict[str, Type], fixed: Set[str]) -> None:
        """Arguments that disagree are joined to their common type (6.10, X-513): a type parameter an earlier argument
        fixed is widened to a later argument's type when that contains it, or to the hull of two integer refinements of
        one base (`List.of(small, big)`); a parameter the receiver or the expected type fixed stays, and every argument
        is checked against it. Anything else is left for the argument check to report."""
        s = strip(pt)
        if isinstance(s, OptionalT):
            s = s.inner
        if not isinstance(s, TypeParam) or s.name not in m or s.name in fixed or not known(strip(t)):
            return
        a = concrete(strip(t))
        if isinstance(a, OptionalT) and isinstance(strip(pt), OptionalT):
            a = a.inner
        exact = a                      # a literal joins by its value, the hull of [9, 9] and Int<0..3> being Int<0..9>
        if isinstance(a, Refined) and a.kind == "exact":
            a = a.base
        cur = m[s.name]
        if cur == a:
            m[s.name] = carry_failures(cur, a, join=True)
            return
        if a == NEVER or not known(a) or assignable(self.dc, exact, cur)[0] is True:
            return
        if assignable(self.dc, cur, a)[0] is True:
            m[s.name] = a
            return
        cb, ab = int_bounds(cur), int_bounds(exact)
        if cb is not None and ab is not None and core_name(cur) == core_name(a):
            base = cur.base if isinstance(cur, Refined) else cur
            lo, hi = min(cb[0], ab[0]), max(cb[1], ab[1])
            m[s.name] = base if (lo, hi) == INT_TYPES[base.name] else Refined(base, lo, hi, "range")

    def seed_expected_result(self, ret: Type, expected: Type, m: Dict[str, Type], drop_functions: bool):
        """Bind type parameters from the expected result (LR 6.10), then drop what must not stick.

        A binding that still names an unsolved type parameter (the caller's, not this body's) is dropped:
        the arguments infer it. A binding to a function type is dropped only when a lambda argument is
        pending (8.4), so the first lambda pins the closure and a second conflicts. With no lambda the
        expected function type stays: `List.of(move id)` annotated `List[fn(Int) Int]` keeps that `fn`.

        A result that is itself a type parameter is left unbound, except for an expected String
        that supplies the literal-to-owned rule (X-780). Otherwise the arguments fix it, and the caller
        checks that result against the expected type. Binding `T` to `print`'s `StringView` would reject
        `same(text)` for a Copyable `String` (6.6, 6.10). `List[T]` against `List[Int]` still binds `T`:
        the parameter is inside the result, not the result itself."""
        before = set(m)
        pat = self.subst(ret, m)
        if isinstance(strip(pat), TypeParam) and self._peel_expected(expected) != STRING:
            return {}
        # a result that is not optional reaches an optional expected type by present injection (6.8), so the injected
        # type fixes it: `Outcome.failure(e)` where an `Outcome[Int]?` is expected is an `Outcome[Int]` (D-2011)
        self.unify(pat, strip(expected) if isinstance(strip(pat), OptionalT) else self._peel_expected(expected), m)
        for k in list(m):
            if k in before:
                continue
            if any(p not in self.tparams_in_scope for p in self.tparams_of(m[k])):
                del m[k]
                continue
        # each binding that holds a declared `fn` type, before a pending lambda drops it: where the arguments give
        # different closures there, the expected type holds them all (`declared_fn_join`; D-2572)
        seeds = {k: m[k] for k in m if k not in before and declared_fn_in(m[k])}
        for k in list(m):
            if k in before or not drop_functions:
                continue
            bound = m[k]
            while isinstance(bound, (OptionalT, LoanT)):
                bound = bound.inner
            if isinstance(bound, FnT):
                del m[k]
        return seeds

    def declared_fn_join(self, seeds: Dict[str, Type], arg_types, m: Dict[str, Type]):
        """Where the expected result gives a type parameter a declared `fn` type and the arguments give it different
        closures (`let fs: List[fn(Int) Int] = List.of(f, g)`), the parameter is the expected type, which holds each of
        them, as a collection filled one `push` at a time does (8.4; the owner's decision of 9 December 2026, D-2572).
        A single closure still fixes it, as before. fortis-types' `declared_fn_join`."""
        for k, seed in seeds.items():
            if k not in m:
                continue
            ids = set()
            for p, t, _ in arg_types:
                if k not in self.tparams_of(p[1]):
                    continue
                want = self.subst(p[1], m)
                if closure_conflict(t, want) or declared_vs_lambda(t, want):
                    m[k] = seed
                    break
                ids |= {x for x in closure_ids_of(t) if x}
            if len(ids) > 1:
                m[k] = seed

    def seed_dynamic_fn(self, pattern: Type, actual: Type, m: Dict[str, Type]):
        """Bind an unbound type parameter where the expected type already says `dynamic fn` (8.4).

        A non-dynamic expected type is left alone, so the first lambda still pins the parameter and a
        second, different lambda conflicts with it. An expected stack is not used: `List.of(1, 2).count()`
        must not take its element type from the chain's result. A bare type parameter is bound to the
        complete expected type, optional wrappers included, so `List[(dynamic fn)?]` keeps the `?`.
        Optional injection is then peeled one layer at a time (6.8): `List[dynamic fn]?` and
        `(List[dynamic fn]?)?` still seed the list."""
        pattern, actual = strip(pattern), strip(actual)
        if isinstance(pattern, TypeParam):
            if pattern.name not in m and contains_dynamic_fn(actual):
                a = concrete(strip(actual))
                if isinstance(a, Refined) and a.kind == "exact":
                    a = a.base
                m[pattern.name] = a
            return
        # present injection, one layer at a time, after the type parameter has kept its own optional
        if isinstance(pattern, OptionalT) and not isinstance(actual, OptionalT):
            self.seed_dynamic_fn(pattern.inner, actual, m)
            return
        if isinstance(actual, OptionalT) and not isinstance(pattern, OptionalT):
            self.seed_dynamic_fn(pattern, actual.inner, m)
            return
        if isinstance(pattern, Named) and isinstance(actual, Named) and (pattern.name == actual.name and pattern.package == actual.package and pattern.origin == actual.origin):
            for pa, aa in zip(pattern.args, actual.args):
                self.seed_dynamic_fn(pa, aa, m)
        elif isinstance(pattern, OptionalT) and isinstance(actual, OptionalT):
            self.seed_dynamic_fn(pattern.inner, actual.inner, m)
        elif isinstance(pattern, LoanT):
            self.seed_dynamic_fn(pattern.inner, actual, m)
        elif isinstance(pattern, FnT) and isinstance(actual, FnT):
            for pp, ap in zip(pattern.params, actual.params):
                self.seed_dynamic_fn(pp, ap, m)
            self.seed_dynamic_fn(pattern.ret, actual.ret, m)
        elif isinstance(pattern, TupleT) and isinstance(actual, TupleT):
            for pp, ap in zip(pattern.items, actual.items):
                self.seed_dynamic_fn(pp, ap, m)
        elif isinstance(pattern, RecordT) and isinstance(actual, RecordT):
            am = dict(actual.fields)
            for k, ft in pattern.fields:
                if k in am:
                    self.seed_dynamic_fn(ft, am[k], m)

    @staticmethod
    def closure_values(have: Type, want: Type):
        """Callable values in an owned argument, including aggregate holders (8.3)."""
        have, want = strip(have), strip(want)
        if isinstance(want, OptionalT):
            yield from Typer.closure_values(have.inner if isinstance(have, OptionalT) else have, want.inner)
        elif isinstance(have, FnT) and isinstance(want, FnT):
            yield have, want
        elif isinstance(have, Named) and isinstance(want, Named):
            for h, w in zip(have.args, want.args): yield from Typer.closure_values(h, w)
        elif isinstance(have, TupleT) and isinstance(want, TupleT):
            for h, w in zip(have.items, want.items): yield from Typer.closure_values(h, w)
        elif isinstance(have, RecordT) and isinstance(want, RecordT):
            fields = dict(have.fields)
            for k, w in want.fields:
                if k in fields: yield from Typer.closure_values(fields[k], w)

    def with_closure(self, want: Type, have: Type) -> Type:
        """Narrow a declared function type to the one lambda that initialises it (8.4).

        The declared signature stays; an empty identity is filled in except for `dynamic fn`.
        Capture provenance is always retained, including at a dynamic or already fixed position."""
        if isinstance(want, LoanT):
            return LoanT(self.with_closure(want.inner, strip(have)), want.mode, want.origin)
        ws, hs = strip(want), strip(have)
        if futures.is_future(ws) and not futures.is_future(hs) and known(hs):
            # A rejected non-future initialiser cannot introduce later effect cascades.
            return ws if ws.deferred is not None else dataclasses.replace(ws, deferred=Deferred(Summary(), Summary()))
        if isinstance(ws, OptionalT):
            return OptionalT(self.with_closure(ws.inner, hs.inner if isinstance(hs, OptionalT) else hs))
        if isinstance(ws, FnT) and isinstance(hs, Unknown) and hs.why in ("stored function loan", "unsupported function value"):
            # The invalid initialiser already has its owning diagnostic; it creates no environment.
            return dataclasses.replace(ws, deferred=Deferred(Summary(), Summary()))
        if isinstance(ws, FnT) and isinstance(hs, FnT):
            identity = hs.identity if not ws.dynamic and not ws.identity and not hs.dynamic else ws.identity
            origins = tuple(sorted(set(ws.capture_origins + hs.capture_origins)))
            if hs.origin and hs.origin != ws.origin:
                origins = tuple(sorted(set(origins + ((hs.origin, "alias"),))))
            return FnT(ws.params, ws.ret, ws.kind, ws.modifiers, ws.origin, ws.dynamic, identity, ws.modes, origins, ws.failures, futures.join(ws.deferred, hs.deferred))
        if isinstance(ws, Named) and isinstance(hs, Named) and (ws.name == hs.name and ws.package == hs.package and ws.origin == hs.origin) and len(ws.args) == len(hs.args):
            return Named(ws.name, tuple(self.with_closure(a, b) for a, b in zip(ws.args, hs.args)), ws.package, ws.origin, ws.failures, futures.join(ws.deferred, hs.deferred))
        if isinstance(ws, TupleT) and isinstance(hs, TupleT) and len(ws.items) == len(hs.items):
            return TupleT(tuple(self.with_closure(a, b) for a, b in zip(ws.items, hs.items)))
        if isinstance(ws, RecordT) and isinstance(hs, RecordT):
            hm = dict(hs.fields)
            return RecordT(tuple((k, self.with_closure(ft, hm[k]) if k in hm else ft) for k, ft in ws.fields))
        return want

    def declared_elements(self, want: Type, t: Type) -> Type:
        """A `List` or `Map` binding annotated with a declared `fn` element type holds different lambdas (8.4): the first
        lambda its initialiser gives keeps its captures in the binding's type, but does not fix the element's closure,
        so a later `push` or `set` may give another (`let mut fs: List[fn(Int) Int] = [f]`, then `fs.push(g)`; D-2572).
        fortis-types' `declared_elements`."""
        ws = strip(want)
        if not (isinstance(ws, Named) and ws.name in ("List", "Map") and ws.args and self.dc.is_core_type(ws) and declared_fn_in(ws.args[-1])):
            return t
        if isinstance(t, Named) and t.name == ws.name and len(t.args) == len(ws.args):
            e = t.args[-1]
            if isinstance(e, FnT) and not e.dynamic and e.identity:
                return replace(t, args=t.args[:-1] + (replace(e, identity=""),))
        return t

    def _field_pin_key(self, decl: Decl, field: str, path: str):
        """The pin of one closure position: declaring package and module, the class, the field and the path."""
        return (decl.type_identity or "", decl.name, field, path)

    def _overlay_pins(self, decl: Decl, field: str, slot: Type, path: str) -> Type:
        """`slot` with each empty closure identity replaced by the lambda this field already holds (8.4)."""
        slot = strip(slot)
        if isinstance(slot, OptionalT):
            return OptionalT(self._overlay_pins(decl, field, slot.inner, path))
        if isinstance(slot, LoanT):
            return LoanT(self._overlay_pins(decl, field, slot.inner, path), slot.mode, slot.origin)
        if isinstance(slot, FnT):
            if slot.dynamic or slot.identity:
                return slot
            ident = self.field_closures.get(self._field_pin_key(decl, field, path))
            if not ident:
                return slot
            return FnT(slot.params, slot.ret, slot.kind, slot.modifiers, slot.origin, False, ident, slot.modes, slot.capture_origins, slot.failures, slot.deferred)
        if isinstance(slot, Named):
            return Named(slot.name, tuple(self._overlay_pins(decl, field, a, f"{path}/{i}") for i, a in enumerate(slot.args)), slot.package, slot.origin)
        if isinstance(slot, TupleT):
            return TupleT(tuple(self._overlay_pins(decl, field, a, f"{path}/{i}") for i, a in enumerate(slot.items)))
        if isinstance(slot, RecordT):
            return RecordT(tuple((k, self._overlay_pins(decl, field, ft, f"{path}/{k}")) for k, ft in slot.fields))
        return slot

    # ---- variant maps (LR 6.9; X-1173, D-1643) -------------------------------------------------------------------
    def variant_map_expected(self, expected) -> Optional[Named]:
        """The core `VariantMap[E, V]` a variant-keyed literal is written for, through optional injection, or None."""
        exp = self._peel_expected(expected)
        if isinstance(exp, Named) and not exp.package and exp.name == "VariantMap" and len(exp.args) == 2:
            d = self.decl_of(exp)
            if d is None or library_decl(d):
                return exp
        return None

    def variant_map_unexpected(self, node, expected):
        """A variant-keyed literal where no `VariantMap[E, V]` is expected is E-TYP-040: its keys are variants of no enum
        the checker knows, so nothing checks them, and it would pass as any type (6.9; X-1173, D-1643). The HTTP kit's
        own `failures:` argument is the one exception, by declaration: its keys are errors, which the kit checks
        (checker/http.py `check_failures`); any other aspect's argument is checked here (X-1182; D-1661)."""
        if self.kit_argument == "failures":
            self.kit_argument = None           # the argument's own literal only, never one nested in its values
            return
        exp = self._peel_expected(expected)
        if exp is not None and not known(exp):
            return                             # a type the checker cannot see, reported where it is written
        shown = exp.show() if exp is not None else "no type"
        brackets = "; a `Map` with variant keys is written with brackets, `[Found: 200]` (6.2)" if isinstance(exp, Named) and exp.name == "Map" and not exp.package else ""
        self.typ("E-TYP-040", f"a variant map literal is written where a VariantMap[E, V] is expected, which gives its keys their enum; here {shown} is expected: annotate it, as `let statuses: VariantMap[Lookup, Int] = {{ Found: 200, NotFound: 404 }}` (6.9){brackets}",
                 tokens(node)[0], "VariantMap[E, V]", shown, "variant map literal")

    def variant_names(self, t: Type) -> Optional[List[str]]:
        """The variants of a variant map's key type in declaration order: none for a known type that is not an enum (a
        type parameter included), and None for a type the checker cannot see, whose name is reported where it is
        written."""
        if not known(strip(t)):
            return None
        d = self.decl_of(t)
        if d is not None and d.kind == "unknown":
            return None
        return list(d.variants) if d is not None and d.kind == "enum" else []

    def variant_map_literal(self, node, ks, es, vm: Named, env: Env, constant: bool = False) -> Type:
        """`{ Found: 200, NotFound: 404 }` where a `VariantMap[E, V]` is expected (LR 6.9; X-1173, D-1643). Each key
        names a variant of the enum `E` (else E-NAM-001), no key is written twice (E-TYP-070), every variant has an
        entry (else E-TYP-050, an entry left unbound as a constructor field is), and each value is a `V`. The literal
        is then a `VariantMap[E, V]`, so a read of it finds an entry for every variant. This covers an aspect's
        argument too, whose `E` is the target's result (the HTTP kit's `responses:`, which therefore names the
        `fallback:` variant as well)."""
        e_t, v_t = vm.args
        variants = self.variant_names(e_t)
        seen: Set[str] = set()
        for k in ks:
            if variants is not None and k.text not in variants:
                self.rec("E-NAM-001", f"{strip(e_t).show()} has no variant `{k.text}`: a key of {vm.show()} is a variant of {strip(e_t).show()} (6.9)",
                         "LANG-04-08", k, {"name": k.text, "candidates": sorted(variants)})
            elif k.text in seen:
                self.typ("E-TYP-070", f"`{k.text}` is a key of this {vm.show()} twice: a variant map has one entry per variant (6.9)",
                         k, "one entry per variant", k.text, k.text)
            seen.add(k.text)
        missing = [v for v in variants or [] if v not in seen]
        if missing:
            listed = ", ".join(f"`{v}`" for v in missing)
            self.typ("E-TYP-050", f"this {vm.show()} lacks an entry for {'variants' if len(missing) > 1 else 'variant'} {listed}: a variant map has one entry per variant of {strip(e_t).show()} (6.9)",
                     tokens(node)[0], ", ".join(missing), "absent", vm.show())
        owned = False
        n_hand = len(self.handing)
        # the HTTP kit's own `responses:` map, by declaration, has status numbers for its `HttpStatus` entries, which
        # the kit checks from 100 to 599 (checker/http.py `check_responses`; X-1182, D-1646); every other variant
        # map's entries, an aspect's argument included, are `V`s (D-1661)
        values = self.kit_argument != "responses"
        self.kit_argument = None               # the argument's own literal only, never one nested in its values
        for k, e in zip(ks, es):
            t = self.infer(e, env, expected=v_t if values else None)
            if not constant:
                self.check_element_marker(e, t, v_t, env)
                owned = owned or self.owns_value(e, t, env) or self.has_owned_part(e)
            if values:
                self.expect(t, v_t, tokens(e)[0], f"the entry `{k.text}` of {vm.show()}")
            if not constant:
                self.settle_element()
                self.hand_later(e)
        if constant:
            return vm
        self.hand_over(n_hand)                 # the variant map holds its values, as a record holds its fields (D-934)
        self.note_owned_part(node, vm, owned)
        return vm

    def _peel_expected(self, expected):
        """The expected type with every present-injection optional removed (6.8)."""
        exp = strip(expected) if expected is not None else None
        while isinstance(exp, OptionalT):
            exp = strip(exp.inner)
        return exp

    def note_field_closure(self, decl: Decl, field: str, field_ty: Type, value_ty: Type, tok: Token):
        """A field whose type contains a closure holds one lambda at that position for the whole check (8.4)."""
        self.check_stored_type(self.with_closure(field_ty, value_ty), tok, True)
        self._pin_field_closure(decl, field, field_ty, value_ty, tok, "")

    def _pin_field_closure(self, decl: Decl, field: str, slot: Type, value: Type, tok: Token, path: str):
        """Pin each non-dynamic closure inside `slot` to the lambda in `value` (8.4).

        Optional injection, a loan, and the elements of a collection, tuple or record are the same
        position as their inner closure. The first identity wins. A second, different lambda is rejected.
        `dynamic fn` is not pinned: it is the boxed heterogeneous position."""
        slot, value = strip(slot), strip(value)
        if isinstance(slot, OptionalT):
            inner = value.inner if isinstance(value, OptionalT) else value
            self._pin_field_closure(decl, field, slot.inner, inner, tok, path)
            return
        if isinstance(slot, LoanT):
            inner = value.inner if isinstance(value, LoanT) else value
            self._pin_field_closure(decl, field, slot.inner, inner, tok, path)
            return
        if isinstance(slot, FnT):
            if slot.dynamic or not isinstance(value, FnT) or not value.identity or value.dynamic:
                return
            key = self._field_pin_key(decl, field, path)
            prev = self.field_closures.get(key)
            if prev is None:
                self.field_closures[key] = value.identity
            elif prev != value.identity:
                shown, wanted = diagnostic_types(value, slot)
                self.typ("E-TYP-040", f"field `{field}` has type {shown}, expected {wanted}: {CLOSURE_WHY}", tok, wanted, shown, field, "LANG-08-04")
            return
        if isinstance(slot, Named) and isinstance(value, Named) and (slot.name == value.name and slot.package == value.package and slot.origin == value.origin):
            for i, (a, b) in enumerate(zip(slot.args, value.args)):
                self._pin_field_closure(decl, field, a, b, tok, f"{path}/{i}")
            return
        if isinstance(slot, TupleT) and isinstance(value, TupleT):
            for i, (a, b) in enumerate(zip(slot.items, value.items)):
                self._pin_field_closure(decl, field, a, b, tok, f"{path}/{i}")
            return
        if isinstance(slot, RecordT) and isinstance(value, RecordT):
            vm = dict(value.fields)
            for k, ft in slot.fields:
                if k in vm:
                    self._pin_field_closure(decl, field, ft, vm[k], tok, f"{path}/{k}")

    def note_field_assign(self, pl, value_ty: Type, tok: Token, env: Env):
        """`p.field = fn …`: the field's class, not the binding, owns the one closure type (8.4)."""
        members = [t for t in tokens(pl) if t.kind == "LOWER"]
        if len(members) < 2:
            return
        field = members[-1].text
        if members[0].text == "self":
            owner: Type = self.self_type or Unknown("self")
        else:
            owner = env.get(members[0].text) or Unknown("field owner")
        owner = strip(owner)
        d = self.decl_of(owner)
        for mid in members[1:-1]:
            if d is None or mid.text not in d.fields:
                return
            mm = self.recv_subst(owner, d) if isinstance(owner, Named) else {}
            owner = strip(self.subst(d.fields[mid.text][0], mm))
            d = self.decl_of(owner)
        if d is None or field not in d.fields:
            return
        mm = self.recv_subst(owner, d) if isinstance(owner, Named) else {}
        self.note_field_closure(d, field, self.subst(d.fields[field][0], mm), value_ty, tok)

    # ---- assignability ------------------------------------------------------------------
    def enum_operand(self, t: Type) -> Optional[Type]:
        """The enum a comparison's left operand has (an optional one's present type), which the right operand is expected
        to have, so a bare variant there is read as that enum's (9.7, X-345); None for any other type."""
        s = strip(t)
        if isinstance(s, OptionalT):
            s = strip(s.inner)
        d = self.decl_of(s) if known(s) else None
        return s if d is not None and d.kind == "enum" else None

    def newtype_text_hint(self, s: Type, d: Type) -> Optional[str]:
        """The two steps from text to a newtype over a refined integer (6.3, 6.13, D-907): `as Name` takes the
        newtype's representation, and text reaches that representation by `as Int<...>` alone."""
        dd = self.decl_of(d) if isinstance(d, Named) else None
        rep = dd.alias if dd is not None and dd.kind == "type" else None
        if not (isinstance(rep, Refined) and rep.kind == "range" and rep.base.name in INT_TYPES and self.dc.is_core_type(rep)):
            return None
        if not (cv.base_of(s) in cv.TEXT and self.dc.is_core_type(s)):
            return None
        return f"`as {d.show()}` takes its representation {rep.show()}; convert in two steps, `let n = text as {rep.show()} or fail`, then `{d.show()}(n)`"

    def note_compared_variant(self, operand):
        """An operand of `==` or `!=` that is a bare variant read from the other operand's enum: that enum need not be
        imported (9.7, D-905)."""
        node = operand
        while isinstance(node, tuple):
            parts = children(node)
            if len(parts) == 1 and isinstance(parts[0], tuple):
                node = parts[0]
            elif name(node) == "primaryExpr" and len(parts) == 3 and isinstance(parts[0], Token) and parts[0].text == "(":
                node = parts[1]
            else:
                break
        if not isinstance(node, tuple) or name(node) not in ("primaryExpr", "typeRef"):
            return
        first = tokens(node)[0]
        if (first.line, first.col) in self.bare_variant_uses:
            self.compared_variants.add((first.line, first.col))

    def equality_context(self, left, right, env):
        """Read only the other operand's type in an isolated activation (X-781).

        The real walk still evaluates left then right, including payload calls and moves.
        """
        while isinstance(left, tuple):
            parts = children(left)
            if len(parts) == 1:
                left = parts[0]
            elif name(left) == "primaryExpr" and len(parts) == 3 and isinstance(parts[0], Token) and parts[0].text == "(":
                left = parts[1]
            else:
                break
        ts = tokens(left)
        if not ts or ts[0].kind != "UPPER":
            return None
        decl = self.table.get(ts[0].text)
        # an undeclared name may be a variant of an enum this module does not import: the right operand names it (D-905)
        if not self.variant_owners(ts[0].text) and not (decl is None or decl.kind == "enum"):
            return None
        import copy
        dc = copy.copy(self.dc)
        dc.records = []
        dc.session = copy.copy(self.dc.session)
        dc.session.field_closures = dict(self.dc.session.field_closures)
        dc.session.inferred_consts = dict(self.dc.session.inferred_consts)
        probe = self.share_module_names(Typer(dc))
        probe.aliases = dict(self.aliases)
        probe.summaries = dict(self.summaries)
        probe.self_type, probe.self_mode = self.self_type, self.self_mode
        probe.tparams_in_scope = set(self.tparams_in_scope)
        probe.where_in_scope = list(self.where_in_scope)
        probe.facts = self.facts.copy()
        outer = copy.deepcopy(env)
        mark = len(iv.LOG)
        result = probe.infer(right, outer)
        del iv.LOG[mark:]
        return self.enum_operand(result)

    def widened(self, t: Type) -> Type:
        """The type an unannotated binding takes from its initialiser (5.1): a computed integer interval or a literal's exact
        value widens to its base type, which stays a fact; an inferred lambda result takes the same (8.2, X-345)."""
        t = concrete(t)
        if isinstance(t, Refined) and t.kind in ("exact", "range") and self.is_int(t):
            return t.base
        return t

    def stamp_literal(self, t: Type) -> Type:
        """A core literal names the standard type. `10ms` is `Duration` of `fortis.time`, the origin a signature
        parsed against the prelude's copy carries. An unstamped name would be a different type."""
        if isinstance(t, Named) and not t.origin and not t.package:
            origin = self.dc.core_module(t.name)
            if origin:
                return Named(t.name, t.args, "", origin)
        return t

    def dynamic_conversion_refused(self, have: Type, want: Type, tok: Token, what: str) -> bool:
        """A value converts to `dynamic I` only from a type that implements `I` with the written arguments, from a type
        parameter whose bound grants `I`, or from a `dynamic J` where `J` is `I` or requires it (9.5); E-TYP-040
        otherwise. True when refused."""
        ws = strip(want)
        if not isinstance(ws, DynamicT):
            return False
        hs = strip(have)
        if isinstance(hs, DynamicT):
            if self.grants(hs.iface, ws.iface):
                return False
            shown, wanted, hi, wi = diagnostic_types(have, want, hs.iface, ws.iface)
            self.typ("E-TYP-040", f"{what} has type {shown}, expected {wanted}: {hi} is not {wi} and does not require it (9.5)", tok, wanted, shown, what, "LANG-09-07")
            return True
        if isinstance(hs, (Named, Refined, TypeParam)) and not isinstance(hs, Unknown):
            a = STRING if is_strlit(hs) else hs
            if self.bound_holds(a, ws.iface) is False:
                shown, wanted, wi = diagnostic_types(hs, want, ws.iface)
                if is_strlit(hs):
                    shown = "a string literal"
                self.typ("E-TYP-040", f"{what} has type {shown}, expected {wanted}: {shown} does not implement {wi} (9.5)", tok, wanted, shown, what, "LANG-09-07")
                return True
            return False
        if isinstance(hs, (TupleT, RecordT, FnT, OptionalT)):
            # D-1005 (X-894): only a class, an enum, a type parameter or another `dynamic` value becomes `dynamic`
            shown, wanted = diagnostic_types(have, want)
            why = "it is optional; unwrap it first" if isinstance(hs, OptionalT) else "a tuple, record or function value never becomes `dynamic`"
            self.typ("E-TYP-040", f"{what} has type {shown}, expected {wanted}: {why} (9.5)", tok, wanted, shown, what, "LANG-09-07")
            return True
        return False

    def converts(self, have: Type, want: Type) -> bool:
        """Does `have` convert to the `dynamic` type `want` names (9.5), judged without recording: the implementation, and
        linearity, since a constant is never lent (DQ3)."""
        hs, ws = strip(have), strip(want)
        if not isinstance(ws, DynamicT):
            return False
        if isinstance(hs, DynamicT):
            return self.grants(hs.iface, ws.iface)
        if isinstance(hs, (Named, Refined, TypeParam)) and not isinstance(hs, Unknown):
            return self.bound_holds(STRING if is_strlit(hs) else hs, ws.iface) is not False and not self.is_linear(have)
        return False

    def dynamic_drop_blocks(self, have: Type, want: Type, tok: Token, what: str):
        """The owner's rule (X-875; D-970): destroying a `dynamic I` value is charged as a foreign cleanup without `block`
        (X-862), so a value whose drop may block (its class's `cleanup`, or a field's drop, has `block`) cannot become
        one: E-EFF-020 where it is converted (a return, binding, argument, field or element of a `dynamic` type). A type
        parameter's drop is judged where the generic is instantiated, through a `dynamic` term (11.3)."""
        hs = strip(have)
        if isinstance(hs, TypeParam):
            self.eff.term(hs.name, "dynamic", {"block": "dynamic"})
            return
        if not isinstance(hs, (Named, Refined)) or not known(hs):
            return
        resolved = self.operation_summary(have, "cleanup", tok)
        if "block" in resolved.effects:
            shown, wanted = diagnostic_types(have, want)
            self.eff_err("E-EFF-020", f"{what}: {shown} becomes {wanted} here, but destroying it may block (its cleanup, or a field's, has `block`), and a `dynamic` value's destruction is charged without `block`: destroy the value in synchronous code, or keep the concrete type (11.3, X-875)", tok, "dynamic", "block", shown, "LANG-11-01")
        for tp, op in sorted(resolved.terms):
            if op == "cleanup":
                self.eff.term(tp, "dynamic", {"block": "dynamic"})

    def linear_dynamic_refused(self, have: Type, want: Type, tok: Token, what: str) -> bool:
        """A linear value never becomes a `dynamic` value (6.12, 9.5; X-880): a `dynamic I` is not linear, so the
        obligation the value holds would be dropped unseen with it. E-OBL-003, as for `Shared` or `Mutex` over a linear
        type (X-868), at every position. True when refused."""
        if not self.is_linear(have):
            return False
        shown, wanted = diagnostic_types(have, want)
        self.obl_err("E-OBL-003", f"{what}: the linear type {shown} cannot become {wanted}: a `dynamic` value is not linear, so the obligation it holds would be lost when it is dropped; consume the obligation first, or keep the concrete type (6.12, 9.5; X-880)", tok, f"{tok.line}:{tok.col}", shown, "LANG-10-02")
        return True

    def dynamic_fn_drop_blocks(self, have: Type, want: Type, tok: Token, what: str):
        """The owner's rule for closures (X-881; X-875, D-970): destroying a `dynamic fn` is charged as a foreign cleanup
        without `block`, as a `dynamic I` is, so a closure whose environment's destruction may block cannot become one:
        E-EFF-020 where it is boxed. An owned callable parameter's environment is judged where the function is
        instantiated, through a `dynamic` term (11.3)."""
        resolved = self.future_operation(strip(have), "destroy")
        if "block" in resolved.effects:
            shown, wanted = diagnostic_types(have, want)
            self.eff_err("E-EFF-020", f"{what}: a closure becomes {wanted} here, but destroying its environment may block (a capture's cleanup, or a field's, has `block`), and a `dynamic fn`'s destruction is charged without `block`: destroy the closure in synchronous code, or keep the closure's own type (11.3, X-881)", tok, "dynamic", "block", shown, "LANG-11-01")
        for tp, op in sorted(resolved.terms):
            if op in ("cleanup", "destroy"):
                self.eff.term(tp, "dynamic", {"block": "dynamic"})

    def expect(self, have: Type, want: Type, tok: Token, what: str):
        self.check_static_source(have, want, tok, what)
        self.expect_type(have, want, tok, what)

    def expect_value(self, have: Type, want: Type, e, what: str, returned: bool = False):
        """`expect` (`expect_return` for a returned value) of the value of the expression `e`, which a refusal's
        correction may rewrite: an argument, an initialiser, an assigned or returned value, a constructor's field
        (D-2960; fortis-types `expect_value`)."""
        saved, self.expected_value = self.expected_value, e
        try:
            (self.expect_return if returned else self.expect)(have, want, tokens(e)[0], what)
        finally:
            self.expected_value = saved

    def expect_return(self, have: Type, want: Type, tok: Token, what: str):
        # Returned value origins use the expression and region evidence in check_returned_loans. Callable
        # signatures still cannot strengthen their result's origin or weaken a static parameter's precondition.
        self.check_static_source(have, want, tok, what, signatures_only=True)
        self.expect_type(have, want, tok, what)

    def charge_boxing(self, have: Type, want: Type, tok: Token):
        """A conversion judged while its target still holds a free type parameter is not `expect`ed, but it boxes all the
        same: a callable made a `dynamic fn` (X-761), or a class value or a bounded `T`'s made an owned `dynamic I` (C.3;
        X-117), allocates. A generic function that boxes its owned parameter into a `dynamic fn` field is charged as
        the non-generic one is (D-1102)."""
        if boxes_callable(have, want) or any(isinstance(w, DynamicT) and isinstance(strip(h), (Named, Refined, TypeParam))
                                             for h, w in dynamic_positions(have, want)):
            self.eff.add("alloc", "proved", tok)

    def free_dynamic_checks(self, have: Type, want: Type, tok: Token, what: str, lent: bool = False):
        """A conversion judged while its target still holds a free type parameter is not `expect`ed, but each position
        where the value becomes `dynamic I` is judged as `expect` judges it (9.5; D-1135): the interface, when `I`'s own
        arguments are fixed, and for a value made rather than lent its linearity (X-880) and whether its destruction, or
        a boxed closure's, may block (X-875, X-881). `charge_boxing` charges the allocation."""
        for h, w in dynamic_positions(have, want):
            ws = strip(w)
            if not isinstance(ws, DynamicT):
                continue
            if not self.has_free(ws.iface) and self.dynamic_conversion_refused(h, w, tok, what):
                return
            if not lent and not isinstance(strip(h), DynamicT):
                if self.linear_dynamic_refused(h, w, tok, what):
                    return
                self.dynamic_drop_blocks(h, w, tok, what)
        for h, w in callable_boxings(have, want) if not lent else []:
            self.dynamic_fn_drop_blocks(h, w, tok, what)

    def expect_type(self, have: Type, want: Type, tok: Token, what: str):
        self.dc.check_linear_instantiation(want, tok)
        if http_kit.local_path_literal(self, have, want, tok, what):
            return
        target = self._peel_expected(want)
        if boxes_callable(have, want):
            self.eff.add("alloc", "proved", tok)  # X-761: explicit callable boxing at its creation site.
        if is_strlit(strip(have)) and (target == STRING or isinstance(target, Refined) and target.base == STRING):
            self.eff.add("alloc", "proved", tok)  # X-780: the contextual literal creates owned text.
        # one conversion rule at every position a value becomes `dynamic I` (9.5; D-970, X-880): the value itself, inside an
        # optional, a tuple element or a record field
        # A loan (a read or editable parameter's argument) makes no value and drops nothing, so of the conversion's checks
        # only the interface check applies there (X-883): not linearity (X-880), X-875 or X-881.
        lent, self.lending = self.lending, False
        positions = dynamic_positions(have, want)
        if lent and self.lending_place and positions and nested_in_aggregate(have, want):
            # DQ5 (X-894; D-996): a loan makes no new value, so it converts only where the value itself becomes `dynamic I`
            # (injected into an optional too); an element of a lent tuple or record, or the inside of a lent optional,
            # keeps its own representation
            if any(strip(h) != strip(w) for h, w in positions):
                shown, wanted = diagnostic_types(have, want)
                self.typ("E-TYP-040", f"{what} has type {shown}, expected {wanted}: a lent value converts to `dynamic` only as a whole; "
                         f"inside a tuple, record or optional it cannot, since a loan makes no new value. Pass a fresh value, which converts where it is made (9.5)",
                         tok, wanted, shown, what, "LANG-09-07")
                return
        for h, w in positions:
            if isinstance(w, DynamicT) and isinstance(strip(h), (Named, Refined, TypeParam)):
                self.eff.add("alloc", "proved", tok)      # a class value, or a bounded `T`'s, made an owned `dynamic I` is boxed (Appendix C.3; X-117; D-88)
        for h, w in positions:
            if self.dynamic_conversion_refused(h, w, tok, what):
                return
            if not lent and not isinstance(strip(h), DynamicT):
                if self.linear_dynamic_refused(h, w, tok, what):
                    return
                self.dynamic_drop_blocks(h, w, tok, what)
        for h, w in callable_boxings(have, want) if not lent else []:
            self.dynamic_fn_drop_blocks(h, w, tok, what)
        if isinstance(strip(want), DynamicT) and isinstance(strip(have), TypeParam):
            return  # the bound proved the explicit boxing conversion above (9.5), not rigid assignability
        # every conversion is judged here, as converted; a class value is never `assignable` to a `dynamic I` (X-882)
        ok, why = assignable(self.dc, converted(have, want) if positions else have, want)
        hs, ws = strip(have), strip(want)
        if ok is None and isinstance(ws, Refined) and self.is_int(ws) and self.is_int(hs):
            hi_, wi = self.interval_of(hs), self.interval_of(ws)
            if hi_ is not None and wi is not None:
                if wi[0] <= hi_[0] and hi_[1] <= wi[1]:
                    return
                status = iv.classify(hi_, wi)
                self.ref("E-REF-001", f"{what} has interval {self.show_iv(hi_)}, which is not within {ws.show()} ({status}); validate it or widen the declared type", tok, status, ws.show(), self.show_iv(hi_))
                return
        wi_ = strip(ws.inner) if isinstance(ws, OptionalT) else ws        # an optional's value converts as the value does
        # (a literal's exact interval that does not fit is E-REF-001, below)
        if ok is not True and isinstance(hs, Refined) and hs.kind != "exact" and isinstance(wi_, Named) and hs.base != wi_ and self.is_int(hs) and self.is_int(wi_):
            self.narrowing_refused(have, want, tok, what, wi_)
            return
        if ok is None and isinstance(ws, Refined) and ws.kind in ("length", "scalars"):
            if isinstance(hs, Refined) and hs.kind == ws.kind and (hs.base == ws.base or is_strlit(hs)) and (ws.lo is None or (hs.lo is not None and hs.lo >= ws.lo)) and (ws.hi is None or (hs.hi is not None and hs.hi <= ws.hi)):
                return
            self.ref("E-REF-001", f"{what} is not proved to satisfy {ws.show()}: the domain has no {ws.kind} facts (unknown); validate it", tok, "unknown", ws.show(), "?")
            return
        if ok is None:
            pair = self.nested_unproved(hs, ws)
            if pair is not None:
                ha, wa = pair
                self.ref("E-REF-001", f"{what} has type {hs.show()}, whose type argument {ha.show()} is not proved within {wa.show()} (unproved): a refinement inside a type argument is proved like the type itself (6.3); validate each element", tok, "unproved", wa.show(), "?")
                return
        if ok is False:
            shown, wanted = diagnostic_types(have, want)
            if is_strlit(have): shown = "a string literal"
            if isinstance(have, Refined) and have.kind == "exact" and "interval" in why:
                self.ref("E-REF-001", f"literal {have.lo} does not fit {want.show()}: {why}", tok, "violated", want.show(), f"[{have.lo}, {have.hi}]")
                return
            rule = "LANG-08-04" if closure_conflict(have, want) else ("LANG-06-08" if isinstance(strip(have), OptionalT) or isinstance(strip(want), OptionalT) else "LANG-06-01")
            self.typ("E-TYP-040", f"{what} has type {shown}, expected {wanted}: {why}{map_literal_hint(have, want, tok)}", tok, wanted, shown, what, rule)

    def narrowing_refused(self, have: Type, want: Type, tok: Token, what: str, target: Optional[Type] = None):
        """A refined integer whose interval the expected integer type's range does not contain, `Int<0..1000>` where a
        `UInt8` is expected (6.13; D-2960): that conversion is fallible, never implicit, so it is `E-TYP-040`, as an
        unrefined value of a type the range does not contain is (D-2516). A value whose interval lies within the range
        widens, and a place's interval is its facts' (`fact_type`); one of the expected type's own base, whose facts a
        refused initialiser left past its range, is not refused again. In a `try` function, outside a lambda and an
        interpolation hole, the record's correction converts the value `expect_value` judges, `a as UInt8 or fail`, a pun
        with its name, `b: b as UInt8 or fail`. fortis-types' `narrowing_refused`."""
        shown, wanted = diagnostic_types(have, want)
        as_t = diagnostic_types(have, target)[1] if target is not None else wanted
        before = len(self.records)
        self.typ("E-TYP-040", f"{what} has type {shown}, expected {wanted}: its interval {self.show_iv(self.interval_of(have))} is not "
                 f"within the range of {as_t}, so the conversion is fallible (6.13): convert it with `as {as_t}`", tok, wanted, shown, what)
        e = self.expected_value
        if e is None or len(self.records) <= before or not self.or_fail_offered():
            return
        ts = [t for t in tokens(e) if t.kind != "NL"]
        if not ts or (ts[0].line, ts[0].col) != (tok.line, tok.col) or ts[0].line != ts[-1].line or find(e, "markerExpr") is not None:
            return
        text = spelled(ts)
        # a pun, `b` for `b: b`, keeps its name as the argument's
        label = f"{text}: " if len(ts) == 1 and (ts[0].line, ts[0].col) in self.punned else ""
        self.records[before]["correction"] = {"kind": "convert the value", "edits": [{
            "file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[-1].line, "end_column": ts[-1].col + len(ts[-1].text),
            "replacement": f"{label}{text if postfix_shape(e) else f'({text})'} as {as_t} or fail"}]}

    def nested_unproved(self, have: Type, want: Type) -> Optional[Tuple[Type, Type]]:
        """A refined type argument of `want` that the matching argument of `have` is not proved to satisfy (6.3, X-514;
        D-465): the pair, or None. A refinement inside a type argument is proved like the type itself, and a value no
        literal built is never proved element by element."""
        hs, ws = strip(have), strip(want)
        if isinstance(ws, Refined) and ws.kind in ("range", "scalars", "length") and known(hs) and assignable(self.dc, hs, ws)[0] is None:
            return hs, ws
        if isinstance(ws, OptionalT):
            return self.nested_unproved(hs.inner if isinstance(hs, OptionalT) else hs, ws.inner)
        if isinstance(hs, RecordT) and isinstance(ws, RecordT):
            fields = dict(ws.fields)
            return next((r for k, t in hs.fields if k in fields and (r := self.nested_unproved(t, fields[k])) is not None), None)
        if isinstance(hs, TupleT) and isinstance(ws, TupleT):
            return next((r for r in (self.nested_unproved(a, b) for a, b in zip(hs.items, ws.items)) if r is not None), None)
        if isinstance(hs, Named) and isinstance(ws, Named) and (hs.name == ws.name and hs.package == ws.package and hs.origin == ws.origin) and len(hs.args) == len(ws.args):
            for a, b in zip(hs.args, ws.args):
                a2, b2 = strip(a), strip(b)
                if isinstance(b2, Refined) and b2.kind in ("range", "scalars", "length") and known(a2) and assignable(self.dc, a2, b2)[0] is None:
                    return a2, b2
                r = self.nested_unproved(a, b)
                if r is not None:
                    return r
        return None

    def dynamic_join(self, types: List[Tuple[Type, Token]], expected: Optional[Type]) -> Optional[Type]:
        """DQ2 (X-889, X-894; D-1008, D-1004): when the expected type, or any branch, is `dynamic I`, a join is `dynamic I` in
        any order; with several `dynamic` branches it is the one every other grants (an upcast). None when no branch and
        no expected type is `dynamic`, or no such `dynamic I` exists (the branches are then judged as before)."""
        def unwrap(t):
            t = strip(t)
            return strip(t.inner) if isinstance(t, OptionalT) else t
        dyns = [unwrap(t) for t, _ in types if known(t) and isinstance(unwrap(t), DynamicT)]
        if not dyns:
            return None                     # branches of classes alone join as before, and convert where the join is used
        exp = unwrap(expected) if expected is not None and known(expected) else None
        if isinstance(exp, DynamicT):
            target = exp
        else:
            target = next((c for c in dyns if all(self.grants(d.iface, c.iface) for d in dyns)), None)
            if target is None:
                return None
        optional = any(known(t) and isinstance(strip(t), OptionalT) for t, _ in types) or (expected is not None and isinstance(strip(expected), OptionalT))
        return OptionalT(target) if optional else target

    def parts_hull(self, a: Type, b: Type) -> Optional[Type]:
        """Two tuple, record or optional values of one shape whose integer parts differ join part by part, each by the
        hull of the two intervals (6.3, 6.10), so that a branch's exact literal never stands for the other's (D-2570);
        an optional part joins its present value, and `null` any optional, and a text literal joins text (6.6, 6.8;
        D-3052). None for any other pair. fortis-types' `parts_hull`."""
        def part(x: Type, y: Type) -> Optional[Type]:
            if x == y:
                return x
            if isinstance(x, OptionalT) or isinstance(y, OptionalT):
                if x == OptionalT(NEVER):
                    return y if isinstance(y, OptionalT) else OptionalT(y)
                if y == OptionalT(NEVER):
                    return x if isinstance(x, OptionalT) else OptionalT(x)
                inner = part(x.inner if isinstance(x, OptionalT) else x, y.inner if isinstance(y, OptionalT) else y)
                return None if inner is None else OptionalT(inner)
            if isinstance(x, (TupleT, RecordT)):
                return self.parts_hull(x, y)
            if is_strlit(x) or is_strlit(y):
                if is_strlit(x) and is_strlit(y):
                    return STRLIT
                other = y if is_strlit(x) else x
                return other if other in (STRING, STRING_VIEW) else None
            xb, yb = int_bounds(x), int_bounds(y)
            if xb is None or yb is None or core_name(x) != core_name(y) or isinstance(x, LoanT) or isinstance(y, LoanT):
                return None
            base = x.base if isinstance(x, Refined) else x
            lo, hi = min(xb[0], yb[0]), max(xb[1], yb[1])
            return base if (lo, hi) == INT_TYPES[base.name] else Refined(base, lo, hi, "range")
        if isinstance(a, TupleT) and isinstance(b, TupleT) and len(a.items) == len(b.items):
            items = [part(x, y) for x, y in zip(a.items, b.items)]
            return None if any(i is None for i in items) else TupleT(tuple(items))
        if isinstance(a, RecordT) and isinstance(b, RecordT) and sorted(k for k, _ in a.fields) == sorted(k for k, _ in b.fields):
            other = dict(b.fields)
            fields = [(k, part(x, other[k])) for k, x in a.fields]
            return None if any(x is None for _, x in fields) else RecordT(tuple(fields))
        if (isinstance(a, OptionalT) or isinstance(b, OptionalT)) and OptionalT(NEVER) not in (a, b):
            return part(a, b)
        return None

    def unify_branches(self, types: List[Tuple[Type, Token]], what: str, expected: Optional[Type] = None) -> Type:
        types = [(futures.forget_local_cleanup(t), tok) for t, tok in types]
        joined = self.dynamic_join(types, expected)
        if joined is not None:
            # each branch converts where it is produced, with every check of the conversion rule (9.5)
            for t, tok in types:
                if known(t) and t != NEVER:
                    self.expect_type(t, joined, tok, what)
            return joined
        result: Optional[Type] = None
        for t, tok in types:
            if not known(t) or t == NEVER:
                continue
            if t == INTERP:
                t = STRING
            if result is None:
                result = t                  # STRLIT stays literal: the context decides view or String (6.6)
                continue
            if t == result:
                result = carry_failures(result, t, join=True)
                continue
            hull = self.parts_hull(result, t)
            if hull is not None:
                result = hull               # a tuple's or record's integer parts join by the hull too (D-2570)
                continue
            # LR 6.3/6.10: branch values join by the hull, not by the first branch's interval.
            rb, tb = int_bounds(result), int_bounds(t)
            if rb is not None and tb is not None and core_name(result) == core_name(t):
                base = result.base if isinstance(result, Refined) else result
                lo, hi = min(rb[0], tb[0]), max(rb[1], tb[1])
                result = base if (lo, hi) == INT_TYPES[base.name] else Refined(base, lo, hi, "range")
                continue
            if is_strlit(result) and (t in (STRING, STRING_VIEW) or is_strlit(t)):
                result = t if not is_strlit(t) else result
                continue
            if is_strlit(t) and result in (STRING, STRING_VIEW):
                continue
            # present injection at a join (6.8): T and null unify to T?, T and T? to T?
            if t == OptionalT(NEVER) and not isinstance(strip(result), OptionalT):
                result = OptionalT(result)
                continue
            if result == OptionalT(NEVER) and not isinstance(strip(t), OptionalT):
                result = OptionalT(t)
                continue
            if isinstance(strip(t), OptionalT) and not isinstance(strip(result), OptionalT) and assignable(self.dc, result, strip(t).inner)[0]:
                result = t
                continue
            # past this point the branches differ by more than a hull: an exact literal inside one never stands for the
            # other's value, so the joined type keeps its base (6.3, 6.10; D-3052)
            ok, _ = assignable(self.dc, t, result)
            if ok:
                result = int_parts(result, True)
                continue
            ok2, _ = assignable(self.dc, result, t)
            if ok2:
                result = int_parts(t, True)
                continue
            if ok is False:
                if closure_conflict(t, result) and dynamic_covers(expected, t) and dynamic_covers(expected, result):
                    continue                  # `dynamic fn` is the one position two lambdas may join (8.4)
                rule = "LANG-08-04" if closure_conflict(t, result) else "LANG-06-01"
                shown, wanted = diagnostic_types(t, result)
                self.typ("E-TYP-040", f"{what} yields {shown} where the other branches yield {wanted}", tok, wanted, shown, what, rule)
            else:
                result = int_parts(result, True)
        if result is not None:
            for t, _ in types:
                result = self.with_closure(result, t)
                if known(t) and t != NEVER: result = carry_failures(result, t, join=True)
            for t, tok in types:
                self.check_static_source(t, expected if expected is not None and known(expected) and not self.has_free(expected) else result, tok, "branch result")
        return result if result is not None else Unknown("branches")

    # ---- expressions ------------------------------------------------------------------
    def infer(self, node, env: Env, expected=None):
        if self.unresolved_args:
            self.typed_count += 1
            self.typed_order[id(node)] = self.typed_count
        incoming = list(self.carried)
        saved_borrows, self.temporary_borrows = self.temporary_borrows, []
        saved_storage_expected, self.storage_expected = self.storage_expected, expected
        ops = self.test_region(node)
        if ops:
            # unproved `Int` arithmetic in a test body is a checked region with an implied `or fail` (14, 6.4; X-345)
            self.regions.append({"ops": ops, "checked": []})
            try:
                t = self._infer(node, env, expected)
            finally:
                region = self.regions.pop()
            if region["checked"]:
                first = region["checked"][0]
                self.eff.add("fail", "proved", first)
                self.unwind_point(first, "or fail", env)
                if self.defer_depth:
                    self.def_err("E-DEF-001", "failing arithmetic inside a deferred block: there is no outcome to propagate to (12.1)", first, "or fail")
                self.implied_regions.add(min(ops))
        else:
            t = self._infer(node, env, expected)
        t = self.complete_future_values(t)
        if self.test_body and not isinstance(node, Token) and name(node) in ("postfixExpr", "markerExpr") and id(node) not in self.consumed_ops:
            t = self.implied_or_fail(node, t, env)
        # only the expression's first token is read: tree_mod.first_tokens stops there (D-2236)
        site_tokens = tree_mod.first_tokens(node, 1) if node is not None and not isinstance(node, Token) else []
        if isinstance(t, Unknown) and t.why == "generic result" and expected is None and not self.branch_target and not isinstance(node, Token):
            # a call whose arguments do not fix its type arguments, with no expected type to fix them (6.10): a
            # proved inference failure, repaired by annotating the receiving binding
            # (each enclosing expression node sees the same result; the record is kept once per line and message)
            tok = site_tokens[0]
            # a literal's call names its type after the standard alias: `[]` is List's, `[:]` Map's (6.2; D-2821)
            span = tree_mod.first_tokens(node, 3)[-1].text if tok.text == "$prelude" else tok.text
            self.typ("E-TYP-160", "the type arguments of this call are not fixed by its arguments; annotate the receiving binding (6.10)", tok, "an annotated binding", "uninferred type arguments", span, "LANG-06-11")
        if site_tokens:
            self.dc.check_linear_instantiation(t, site_tokens[0])
            self.dc.check_keys(t, site_tokens[0], unfixed=True)
            self.check_stored_type(t, site_tokens[0])
        if self.node_types is not None and not isinstance(node, Token):
            self.node_types[id(node)] = t          # per-expression types for the experimental lowering (DEL-25)
        # the expression's core, read once for both questions below (D-2238)
        core = self.core_expr(node) if node is not None and not isinstance(node, Token) else None
        if node is not None and not isinstance(node, Token) and self.temporary_value(node, t, core):
            self.temporary_values.add(id(node))
        self.note_temporary(node, t, core)          # a fresh value is a statement temporary until handed on (R28)
        self.temporary_borrows = saved_borrows + (self.temporary_borrows if self.borrows_value(t) else [])
        self.storage_expected = saved_storage_expected
        if known(t) and not self.has_free(t) and not self.carries_onward(t):
            # A scalar result keeps none of this expression's operand loans (D-709, D-720).
            # Other operands of an enclosing expression retain their own loans.
            expired = [l for l in self.carried if not any(l is old for old in incoming)]
            self.own.loans = [l for l in self.own.loans if not any(l is old for old in expired)]
            self.carried = [l for l in self.carried if any(l is old for old in incoming)]
        return t

    def _infer(self, node, env: Env, expected: Optional[Type] = None) -> Type:
        if node is None or isinstance(node, Token):
            return Unknown()
        n = name(node)
        kids = children(node)
        if n == "constExpr" and len(kids) > 1:
            return self.const_arith(kids, env)
        if n in ("constExpr", "expr", "exprStmt"):
            return self.infer(kids[0], env, expected)
        if n == "constTerm":
            return self.const_term(node, env, expected)
        if n == "outcomeExpr":
            return self.outcome(node, env, expected)
        if n == "coalesceExpr":
            if len(kids) == 1:
                return self.infer(kids[0], env, expected)
            saved_left, lts = self.optional_left, tokens(kids[0])
            self.optional_left = ((lts[0].line, lts[0].col), (lts[-1].line, lts[-1].col)) if lts else None
            try:
                left = self.infer(kids[0], env)
            finally:
                self.optional_left = saved_left
            self.settle_element()                          # `move p ?? …` moves `p` on every path; `copy p` is done (7.5; D-357)
            after_left = self.facts.copy()
            skip_own = self.own.copy()                     # the fallback runs only when the left is null (5.7)
            right = self.infer(kids[2], env, expected=left.inner if isinstance(strip(left), OptionalT) else None)
            self.facts = after_left.join(self.facts)       # D-76: the fallback runs only when the left is null
            self.join_conditional(skip_own)
            self.hand_on(kids[0])                          # the result is one operand's value or the other's (R28)
            self.hand_on(kids[2])
            ls = strip(left)
            if known(ls) and not isinstance(ls, OptionalT):
                self.typ("E-TYP-040", f"`??` needs an optional left operand, got {ls.show()}", tokens(kids[0])[0], "T?", ls.show(), "??", "LANG-06-08")
                return Unknown()
            if isinstance(ls, OptionalT):
                self.expect(self.fine_type(kids[2], right), ls.inner, tokens(kids[2])[0], "`??` fallback")
                res = self.coalesce_result(ls.inner, right, kids[0], kids[2], env)
                lp = self.path_of_expr(kids[0])
                bare_owned = lp is not None and find(kids[0], "markerExpr") is None and self.is_bearing(ls.inner) \
                    and not isinstance(ls.inner, LoanT) and self.lent_operand(kids[0], env) is None
                ep = self.unmarked_element(kids[0], ls.inner) if lp is None else None
                if ep is not None and not isinstance(res, LoanT) and self.lent_operand(kids[0], env) is None:
                    self.coalesced_places[id(node)] = ep   # `ts[0] ?? d`: a list's element is a place (7.2; D-2369)
                if bare_owned and not isinstance(res, LoanT):
                    # the left operand owns its value and the result is owned: in a position that takes ownership (`let x =
                    # p ?? move d`) the result and `p` would own one value each, so the marker rule of `let x = p` applies
                    # there (7.5; D-357); lent for a call or an interpolation, the value is a read loan of `p`, as `p` is
                    self.coalesced_places[id(node)] = lp
                elif bare_owned and self.use_ok:
                    # the result lends on the fallback path, so it is a loan of `p` on the other (7.3)
                    l = self.own.add_loan(lp, "alias", None, self.depth, tokens(kids[0])[0].line)
                    l.nested = True
                    self.carried.append(l)
                # a fallback of the expression's own beside a lent left side: whatever receives the value owns the
                # fallback, and a loan drawn from it is a loan of that owner (7.9; D-366, D-369)
                self.note_owned_part(node, res, self.owns_value(kids[2], right, env) or self.has_owned_part(kids[2]))
                return res
            return Unknown()
        if n in ("orExpr", "andExpr"):
            if len(kids) == 1:
                return self.infer(kids[0], env, expected)
            cur = self.facts.copy()
            exits: List[Facts] = []                  # the state after each operand: the expression may end there
            first = True
            for k in kids[::2]:
                pre = cur.copy()
                self.facts = cur
                # the first operand always runs; each later one is skipped when an earlier operand decides (5.7)
                skip_own = None if first else self.own.copy()
                t = self.infer(k, env)
                cur = self.facts
                exits.append(cur.copy())
                if known(strip(t)) and core_name(strip(t)) != "Bool":
                    shown, wanted = diagnostic_types(t, BOOL)
                    self.typ("E-TYP-040", f"`{kids[1].text}` operand has type {shown}, expected {wanted}", tokens(k)[0], wanted, shown, kids[1].text)
                if n == "andExpr":
                    before = len(self.records)
                    self.facts = pre                        # narrowing re-reads the operand from its own start (D-73)
                    cur, _, _ = self.narrow(k, env)         # `a != null && e`: a is present inside e (6.8)
                    del self.records[before:]               # narrowing re-reads the operand; its diagnostics were reported above
                elif n == "orExpr":
                    # R12 (6.3; X-1402): the next operand runs where this one was false; a null test narrows nothing
                    before = len(self.records)
                    self.facts = pre
                    self.or_depth += 1
                    try:
                        yes, no, _ = self.narrow(k, env)
                    finally:
                        self.or_depth -= 1
                    cur = self.overlay(cur, yes if iv.fault("or-rhs-true") else no)   # v1.0's state, the first cut's facts
                    del self.records[before:]
                if skip_own is not None:
                    self.join_conditional(skip_own)         # a consume on the skipped operand is one path only (7.4, 10.1)
                first = False
            # D-73: the operands' effects stay (an `editable` argument in the right operand invalidates its place); the
            # state after the expression is the join of the states where it can end
            self.facts = Facts.join_all(exits)
            return BOOL
        if n in ("bitOrExpr", "bitXorExpr", "bitAndExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr"):
            if len(kids) == 1:
                return self.infer(kids[0], env, expected)
            t = self.infer(kids[0], env)
            acc_iv = None                       # the interval of an arithmetic newtype accumulated so far (6.9, X-1404)
            lf = self.fine_of(kids[0], t)
            for i in range(1, len(kids), 2):
                r = self.infer(kids[i + 1], env)
                nt = self.newtype_arith(kids[i], t, r, kids[0] if i == 1 else None, kids[i + 1], acc_iv)
                if nt is not None:
                    t, acc_iv = nt, (self.nt_result_iv if known(nt) else None)
                    lf = None                      # a newtype's interval is acc_iv's, never the first cut's (X-1402)
                    if i + 2 >= len(kids) and (span := self.expr_span(node)) is not None:
                        if acc_iv is not None:
                            self.nt_ivs[span] = acc_iv
                        else:
                            self.nt_ivs.pop(span, None)    # no interval this time: an earlier typing's does not stand
                    continue
                acc_iv = None
                if i == 1:
                    t = self.literal_beside(kids[0], t, r)
                    lf = self.fine_of(kids[0], t)
                r = self.literal_beside(kids[i + 1], r, t)
                rf = self.fine_of(kids[i + 1], r)
                before = len(self.records)
                left = t
                family = core_name(strip(t))
                self.last_fine = None
                t = self.arith(kids[i], t, r, lf, rf)
                lf = self.last_fine if self.last_fine is not None else self.interval_of(t)
                if len(self.records) > before:
                    self.decimal_correction(node, i, left, r)
                if len(kids) == 3 and family in FAMILY_TYPES and len(self.records) > before and self.records[-1]["code"] == "E-REF-002":
                    self.checked_alternative(node, kids[i], family)
            if lf is not None and lf != self.interval_of(t):
                self.fine_iv[id(node)] = lf
            return t
        if n in ("equalityExpr", "relationalExpr"):
            if len(kids) == 1:
                return self.infer(kids[0], env, expected)
            want = self.equality_context(kids[0], kids[2], env) if n == "equalityExpr" else None
            l = self.infer(kids[0], env, expected=want)
            want = self.enum_operand(l)
            sl = strip(l)
            if n == "equalityExpr" and isinstance(sl, Named) and not sl.package and sl.name in ("List", "Map"):
                want = sl                 # an owned list or map comparison supplies its element context (X-818, X-1415)
            r = self.infer(kids[2], env, expected=want)
            if n == "equalityExpr":
                self.note_compared_variant(kids[0])
                self.note_compared_variant(kids[2])
            if not self.newtype_compare(kids[1], l, r, kids[0], kids[2]):
                self.compare(kids[1], l, r)          # a fresh operand is read, then destroyed with the statement (D-937, R28)
            return BOOL
        if n == "rangeExpr":
            for k in kids[::2]:
                t = self.infer(k, env)
                if known(strip(t)) and int_bounds(strip(t)) is None:
                    display_0, display_1 = diagnostic_types(t, Named("Int"))
                    self.typ("E-TYP-040", f"range bound has type {display_0}, expected an integer", tokens(k)[0], display_1, display_0, "range")
            return Unknown("range")
        if n == "asExpr":
            if len(kids) == 1:
                return self.infer(kids[0], env, expected)
            return self.conversion(node, env)
        if n == "unaryExpr":
            if isinstance(kids[0], Token):
                op = kids[0].text
                operand_records = len(self.records)
                t = self.infer(kids[1], env, expected if op == "-" else None)
                s = strip(t)
                if op == "!":
                    if known(s) and core_name(s) != "Bool":
                        shown, wanted = diagnostic_types(t, BOOL)
                        self.typ("E-TYP-040", f"`!` operand has type {shown}, expected {wanted}", tokens(kids[1])[0], wanted, shown, "!")
                    return BOOL
                if op == "-":
                    self.last_fine = None
                    nt = self.negated_type(kids[0], kids[1], t)
                    if self.last_fine is not None and self.last_fine != self.interval_of(nt):
                        self.fine_iv[id(node)] = self.last_fine
                    return nt
                if op == "await":
                    if self.defer_depth:
                        self.def_err("E-DEF-001", "`await` inside a deferred block: `defer await` is not in v1 (12.1)", kids[0], "await")
                    for gname, gdepth, gtok in self.guards:
                        if gdepth <= self.depth and env.lookup(gname) is not None and not self.own.is_moved(gname):
                            gt = strip(env.lookup(gname).type)
                            what = f"the MutexGuard `{gname}`" if isinstance(gt, Named) and gt.name == "MutexGuard" else f"the MutexGuard that `{gname}` holds"
                            self.rec("E-ASY-002", f"{what} (line {gtok.line}) is live across this await: an exclusive guard may not be held across a suspension (12.3)", "LANG-12-06", kids[0], {"offending_statement": "await", "rule_reference": "12.3"})
                    self.obs_exit("cancellation", kids[0], f"the await at line {kids[0].line} (a cancellation point)")
                    pool_placement.note_await(self, kids[0], kids[1], call_name_token)
                    self.hand_on(kids[1])                   # the awaited future is consumed (12.3; R28)
                    self.unwind_point(kids[0], "await", env, keep=self.path_of_expr(kids[1]))   # the awaited value is consumed here (X-123)
                    self.eff.add("suspend", "proved", kids[0])
                    # the future awaited here lends its temporaries no further, unless what it gives can still carry
                    # them (a future, a task, a loan); another future's stay (D-31)
                    st = strip(t)
                    res = st.args[0] if isinstance(st, Named) and not st.package and st.name in ("Future", "Task") and st.args else None
                    onward = res is not None and self.carries_onward(res)
                    if not onward:
                        ots = tokens(kids[1])
                        lo, hi = (ots[0].line, ots[0].col), (ots[-1].line, ots[-1].col)
                        self.carried_temps = [c for c in self.carried_temps if not lo <= (c[0].line, c[0].col) <= hi]
                    for l in self.carried:               # the loans a future carried end when it is awaited (12.1)
                        if l in self.own.loans and not (isinstance(strip(t), Named) and strip(t).name == "Future" and strip(t).args and self.loan_carrying(strip(t).args[0])):
                            self.own.loans.remove(l)
                    self.carried = [l for l in self.carried if l in self.own.loans]
                    if isinstance(s, Named) and not s.package and s.name in ("Future", "Task") and s.args:
                        ap = self.path_of_expr(kids[1])
                        if ap is not None:
                            # awaiting consumes the future (12.3) or the task handle (12.5): the place must own it, and is
                            # moved (a loan or a Shared owns nothing to consume; a second await is a use after move; D-33)
                            h = self.own.holders.get(root_of(ap))
                            if h is not None and root_of(h.owner) != root_of(ap):
                                self.own_err("E-OWN-001", f"`await {ap}`: `{root_of(ap)}` holds a loan of `{h.owner}` and owns no future to consume (12.3)",
                                             tokens(kids[1])[0], ap, "await of a loan", "LANG-07-01")
                            else:
                                self.use_place(ap, tokens(kids[1])[0], "move", env)
                            self.own.move(ap)
                        if not any(r["code"].startswith("E-OWN") for r in self.records[operand_records:]):
                            self.import_future(s, kids[0])
                        self.consume(ap)
                        return s.args[0]
                    if known(s):
                        self.typ("E-TYP-040", f"`await` on {t.show()}, which is not a Future or a Task", tokens(kids[1])[0], "Future[T] or Task[T]", t.show(), "await")
                    return Unknown("await")
            return self.infer(kids[0], env, expected)
        if n == "markerExpr":
            return self.marker(node, env)
        if n == "postfixExpr":
            return self.postfix_chain(node, env, expected)
        if n == "primaryExpr":
            return self.primary(node, env, expected)
        if n == "literal":
            tk = tokens(node)[0]
            if tk.kind == "STR" and "${" in tk.text:
                self.check_interpolation(tk, env)
                self.eff.add("alloc", "proved", tk)      # interpolation allocates a String (6.6)
            if tk.kind == "DEC" and fx.lowering_allocates("decimal_literal"):
                self.eff.add("alloc", "proved", tk)
            result = self.stamp_literal(literal_type(tk))
            target = self._peel_expected(expected)
            if target is not None and is_strlit(result) and http_kit.local_path_literal(self, result, target, tk, "literal"):
                return target
            if is_strlit(result) and (target == STRING or isinstance(target, Refined) and target.base == STRING):
                self.eff.add("alloc", "proved", tk)
            return result
        if n == "place":
            return self.place_type(node, env)
        if n == "lambda":
            return self.lambda_type(node, env, expected)
        if n == "matchExpr":
            return self.match(node, env, expected, as_statement=False)
        if n == "ifExpr":
            return self.if_expr(node, env, expected)
        if n == "block":
            self.walk_block(node, env)
            return VOID
        if n == "tupleLit":
            es = [c for c in kids if name(c) == "expr"]
            exp = self._peel_expected(expected)
            items = []
            owned = False
            n_hand = len(self.handing)
            for i, e in enumerate(es):
                child = exp.items[i] if isinstance(exp, TupleT) and i < len(exp.items) else None
                items.append(self.infer(e, env, expected=child))
                self.check_element_marker(e, items[-1], child, env)
                owned = owned or self.owns_value(e, items[-1], env) or self.has_owned_part(e)
                self.settle_element()          # a move in this element is consumed before the next one (D-159)
                self.hand_later(e)
            self.hand_over(n_hand)             # the tuple holds its items (D-881)
            tt = TupleT(tuple(items))
            self.note_owned_part(node, tt, owned)   # a tuple owns the parts beside its loans (7.9; D-366)
            return tt
        if n == "recordLit":
            fields = []
            ks = [tokens(k)[0] for k in kids if name(k) == "ident"] or [k for k in kids if isinstance(k, Token) and k.kind in ("LOWER", "UPPER", "KW")]
            es = [c for c in kids if name(c) == "expr"]
            if any(k.kind == "UPPER" for k in ks):
                vm = self.variant_map_expected(expected)
                if vm is not None:
                    return self.variant_map_literal(node, ks, es, vm, env)
                self.variant_map_unexpected(node, expected)
                for e in es:
                    self.infer(e, env)
                    self.settle_element()
                return Unknown("variant map")
            exp = self._peel_expected(expected)
            em = dict(exp.fields) if isinstance(exp, RecordT) else {}
            owned = False
            n_hand = len(self.handing)
            for k, e in zip(ks, es):
                fields.append((k.text, self.infer(e, env, expected=em.get(k.text))))
                self.check_element_marker(e, fields[-1][1], em.get(k.text), env)
                owned = owned or self.owns_value(e, fields[-1][1], env) or self.has_owned_part(e)
                self.settle_element()
                self.hand_later(e)
            self.hand_over(n_hand)             # the record holds its fields (D-934)
            rt = RecordT(tuple(fields))
            self.note_owned_part(node, rt, owned)   # a record owns the fields beside its loans (7.9; D-366)
            return rt
        if n == "argList":
            # the arguments of a call the checker could not resolve: every expression in them is typed with no context,
            # which proves nothing about what it expects (D-304)
            # Typing an argument types the expressions inside it, a nested unresolved call's own arguments among them:
            # one typed since this list began is not typed again, which doubled the work at each level (D-2387)
            self.unresolved_args += 1
            began = self.typed_count
            for a in find_all(node, "expr"):
                if self.typed_order.get(id(a), 0) > began:
                    continue
                self.infer(a, env)
                self.hand_on(a)               # what an unresolved callee does with it is unknown (R28)
            self.unresolved_args -= 1
            if not self.unresolved_args:
                self.typed_order.clear()
            return VOID
        for c in kids:
            if not isinstance(c, Token):
                self.infer(c, env)
        return Unknown(n or "token")

    def negated(self, op: Token, operand, env: Env, expected) -> Type:
        return self.negated_type(op, operand, self.infer(operand, env, expected))

    def negated_type(self, op: Token, operand, t: Type) -> Type:
        """`-e` (5.6): a numeric operand, its exact value or interval negated."""
        s = strip(t)
        nt = self.newtype_negated(op, operand, s) if known(s) else None
        if nt is not None:
            return nt
        if known(s) and int_bounds(s) is None and core_name(s) not in ("Float", "Float32", "Decimal", "Duration"):
            self.typ("E-TYP-040", f"unary `-` on {t.show()}", tokens(operand)[0], "a numeric type", t.show(), "-")
        if isinstance(s, Refined) and s.kind == "exact":
            return negate(s)
        i = self.interval_of(s)
        if i is not None:
            base = s.base if isinstance(s, Refined) else s
            return self.int_arith(Token("PUNCT", "-", op.line, op.col), base, (0, 0), i, (0, 0), self.fine_of(operand, t))
        return t

    def literal_beside(self, node, t: Type, other: Type) -> Type:
        """An operand of a binary integer operator that is an unsuffixed integer literal, or `-` before one, takes the
        integer type of the other operand (6.4; X-591, D-2517): `b + 1` on an `Int8` is `Int8` arithmetic. A literal
        outside that type's range is E-REF-001, as in a binding. Any other operand keeps its type. fortisc's
        `literal_beside` gives the same."""
        s, o = strip(t), strip(other)
        if not (isinstance(s, Refined) and s.kind == "exact" and s.base == INT and s.lo is not None) or not known(o):
            return t
        base = o.base if isinstance(o, Refined) else o
        if not isinstance(base, Named) or core_name(base) not in INT_TYPES or core_name(base) == "Int":
            return t
        ts = tokens(node)
        if not (len(ts) == 1 and ts[0].kind == "INT" or len(ts) == 2 and ts[0].text == "-" and ts[1].kind == "INT"):
            return t
        lo, hi = INT_TYPES[core_name(base)]
        if not lo <= s.lo <= hi:
            self.ref("E-REF-001", f"literal {s.lo} does not fit {base.show()}: interval [{s.lo}, {s.lo}] is outside [{lo}, {hi}]",
                     ts[0], "violated", base.show(), f"[{s.lo}, {s.lo}]")
            return Unknown("literal")
        return Refined(base, s.lo, s.lo, "exact")

    def arith(self, op: Token, l: Type, r: Type, lf: Optional[iv.Interval] = None, rf: Optional[iv.Interval] = None) -> Type:
        ls, rs = strip(l), strip(r)
        if not known(ls) or not known(rs):
            return Unknown("arithmetic")
        lb, rb = core_name(ls), core_name(rs)
        if lb in INT_TYPES and rb in INT_TYPES:
            if lb != rb:
                self.typ("E-TYP-040", f"`{op.text}` on {lb} and {rb}: distinct integer types do not mix", op, lb, rb, op.text)
                return Unknown()
            return self.int_arith(op, Named(lb), self.interval_of(ls), self.interval_of(rs), lf, rf)
        if op.text in ("+", "-", "*", "/") and lb == rb and lb in ("Float", "Float32"):
            return Named(lb)
        if lb == rb == "Decimal" and op.text in ("+", "-", "*", "/", "%"):
            if self.regions and (op.line, op.col) in self.regions[-1]["ops"]:
                self.regions[-1]["checked"].append(op)
                self.checked_ops.add((op.line, op.col))
                if fx.lowering_allocates("failure_payload"):
                    self.eff.add("alloc", "proved", op)
                return DECIMAL
            how = f"write `a {op.text} b or fail`" if self.in_try or self.test_body else \
                f"handle `a {op.text} b` with `or recover` or `catch`, or write `a {op.text} b or fail` in a `try` function"
            self.typ("E-TYP-040", f"Decimal `{op.text}` needs a checked region: {how}", op, "checked Decimal arithmetic", "Decimal, Decimal", op.text)
            return Unknown()
        left, right = diagnostic_types(ls, rs)
        self.typ("E-TYP-040", f"`{op.text}` is not defined on {left} and {right}" + (" (write a Decimal literal with `d`, or convert the integer with `as Decimal`)" if "Decimal" in (lb, rb) else " (use Duration.add and friends)" if "Duration" in (lb, rb) else " (text is built with text.Builder)" if lb in ("String", "StringView") else ""),
                 op, "integer or float operands", f"{left}, {right}", op.text)
        return Unknown()

    def region_failures(self, checked) -> FailureSet:
        """The failure set of a checked region (6.4, 8.1; X-1401): the union of its checked operators' sets, each the
        set its checked operation's signature lists (`+` on an `Int32` is `Int32.add`, which `fails NumericOverflow`;
        `/` on a `Decimal` is `Decimal.div`), named through reference/library/failure-kinds.json. Open where the
        operation has no written bound (fortis-types `region_failures`)."""
        types = self.region_types.get(os.path.abspath(self.dc.file), {})
        out = FailureSet()
        for op in checked:
            name = fx.checked_operation(op.text)
            d = self.dc.prelude_decls.get(types.get((op.line, op.col), "Decimal"))
            sig = d.methods.get(name) if d is not None and name is not None else None
            if sig is None or sig.failures is None:
                return OPEN_FAILURES
            out = out.join(sig.failures)
        return out

    def or_fail_offered(self) -> bool:
        """Whether a correction may write `or fail` here: in a `try` function, outside a lambda, an interpolation hole
        (D-1893), a deferred block (12.1) and a handler whose caught failure is still live (10.4), where it would be
        E-ERR-001, E-DEF-001 or E-OBL-005 (Antigravity's review of 10 December). fortis-types' `or_fail_offered`."""
        return (self.in_try and "lambda" not in self.ctx and not self.hole_depth and not self.defer_depth
                and not any(p in self.catch_bound for p in self.own.obligations))

    def family_argument_correction(self, family: str, before: int, refused) -> None:
        """The correction at a checked operation whose arguments its type does not contain, `Int.add(a, b)` on `UInt64`
        values (6.4, 6.13; D-2516): each such argument converted, `a as Int or fail`, in a `try` function. The ordinary
        call check refused each with `E-TYP-040`; the first of those records carries the edits for all of them, so that
        applying it fixes the call. None is offered where another record of the call would stay, or where `or fail` may
        not stand: outside a `try` function, in a lambda or in an interpolation hole (D-1893). fortisc's
        `family_argument_correction`."""
        if not refused or not self.or_fail_offered():
            return
        edits, at = [], set()
        for arg, _ in refused:
            e = self.arg_expr(arg)
            ts = [t for t in tokens(e) if t.kind != "NL"] if e is not None else []
            if not ts or ts[0].line != ts[-1].line or find(e, "markerExpr") is not None:
                return
            text = spelled(ts)
            # a pun, `a` for `a: a` after a named argument, keeps its name (Antigravity's review of 10 December)
            label = f"{text}: " if len(ts) == 1 and (ts[0].line, ts[0].col) in self.punned else ""
            edits.append({"file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[-1].line,
                          "end_column": ts[-1].col + len(ts[-1].text), "replacement": f"{label}{text if postfix_shape(e) else f'({text})'} as {family} or fail"})
            at.add((ts[0].line, ts[0].col))
        new = self.records[before:]
        if len(new) != len(at) or any(r["code"] != "E-TYP-040" or (r["line"], r["column"]) not in at for r in new):
            return
        new[0]["correction"] = {"kind": "convert the argument" if len(edits) == 1 else "convert the arguments", "edits": edits}

    # ---- arithmetic newtypes (6.9, X-1404) ----------------------------------------------------------------------
    def arith_newtype(self, t: Type):
        """(declaration, representation, base) of a newtype that derives `Arithmetic` (6.9, X-1404), else None. A core
        type has no package and is never one. fortisc's `arith_newtype`."""
        s = strip(t)
        if not isinstance(s, Named) or not s.package:
            return None
        return self.dc.arithmetic_base(s)

    def int_view(self, t: Type) -> Type:
        """The integer type a range or literal pattern reads a scrutinee as: an arithmetic newtype's representation
        (9.8, 6.9; X-1404), else the type itself."""
        nd = self.arith_newtype(t)
        return nd[1] if nd is not None and int_bounds(nd[1]) is not None else t

    @staticmethod
    def expr_span(node) -> Optional[Tuple[int, int, int, int]]:
        """The first and last token positions of an expression, its parentheses taken off: every wrapper of one
        expression has its span, so an arithmetic newtype's interval is found under it (6.9, X-1404)."""
        ts = [t for t in tokens(node) if t.kind != "NL"] if node is not None else []
        while len(ts) >= 3 and ts[0].text == "(" and ts[-1].text == ")" and outer_parens(ts):
            ts = ts[1:-1]
        return (ts[0].line, ts[0].col, ts[-1].line, ts[-1].col) if ts else None

    def nt_operand(self, node, rep_iv: iv.Interval) -> iv.Interval:
        """The interval of an arithmetic newtype's operand (6.9, 6.3; X-1404): its place's fact, the interval the
        typer computed for it as an operation or a construction from a literal, or its representation's interval."""
        if node is None:
            return rep_iv
        p = self.path_of_place(node) if name(node) == "place" else self.path_of_expr(node)
        if p is not None:
            return self.facts.ints.get(p, rep_iv)
        span = self.expr_span(node)
        if span in self.nt_ivs:
            return self.nt_ivs[span]
        ts = [t for t in tokens(node) if t.text not in ("(", ")")]
        if ts and ts[0].kind == "LOWER" and len(ts) > 2 and ts[1].text == ".":
            ts = ts[2:]
        if len(ts) in (2, 3) and ts[0].kind == "UPPER" and ts[-1].kind == "INT" and (len(ts) == 2 or ts[1].text == "-"):
            v = literal_type(ts[-1]).lo
            v = -v if len(ts) == 3 else v
            if rep_iv[0] <= v <= rep_iv[1]:
                return (v, v)                          # `Pence(100)`: a construction from a literal in range (6.9)
        return rep_iv

    def nt_literal_reading(self, v: int, tok: Token, n_name: str, rep: Type, base: Named, as_newtype: bool):
        """A literal operand read as the newtype or as its base (6.9, X-1404): judged as `N(literal)`, or as a literal of
        the base's type, so out of range it is `E-REF-001`."""
        full = int_bounds(rep) if as_newtype else INT_TYPES[base.name]
        if full[0] <= v <= full[1]:
            return True
        what = f"{n_name} ({rep.show()})" if as_newtype else base.name
        self.ref("E-REF-001", f"the literal {v} is read as {what} here (6.9), and it is not within {self.show_iv(full)}", tok, "violated",
                 rep.show() if as_newtype else base.name, f"[{v}, {v}]")
        return False

    def nt_unnamed_family(self, before: int, base: Named, o: str):
        """An unproved newtype operator's record names the checked form alone: `Int.add` and its family do not take
        the newtype (6.9, X-1404)."""
        if len(self.records) > before and o in CHECKED_NAMES:
            r = self.records[-1]
            r["message"] = r["message"].replace(f"use {base.name}.{CHECKED_NAMES[o]}, or write", "write")
            if any(x["code"] == r["code"] and x["line"] == r["line"] and x["message"] == r["message"] for x in self.records[:-1]):
                self.records.pop()                 # once per code, line and message, as every record (DeclChecker.rec)

    def nt_construct(self, op: Token, n_name: str, rep: Type, r: Type, unary: bool = False):
        """The construction that follows an arithmetic newtype's operation whose result is the newtype (6.9, X-1404):
        proved within the representation's refinement, or in a checked region the checked `x as N`, which fails with
        `refinement.out_of_range` at this operator; `E-REF-001` otherwise."""
        rep_iv = int_bounds(rep)
        r_iv = int_bounds(strip(r))
        if r_iv is None or (rep_iv[0] <= r_iv[0] and r_iv[1] <= rep_iv[1]):
            return
        if self.regions and (op.line, op.col) in self.regions[-1]["ops"]:
            self.regions[-1]["checked"].append(op)
            lo = rep.lo if isinstance(rep, Refined) else None
            hi = rep.hi if isinstance(rep, Refined) else None
            self.refine_ops.setdefault(os.path.abspath(self.dc.file), {})[(op.line, op.col)] = (lo, hi, n_name)
            return
        status = iv.classify(r_iv, rep_iv)
        form = "-x" if unary else f"a {op.text} b"
        self.ref("E-REF-001", f"`{op.text}` on {n_name} gives {self.show_iv(r_iv)}, which is not within its representation {rep.show()} ({status}): "
                 f"prove it from the operands' intervals, or write the operation in a checked region (`{form} or fail`) (6.9)", op, status, rep.show(), self.show_iv(r_iv))

    def nt_refuse(self, op: Token, ls: Type, rs: Type, why: str) -> Type:
        left, right = diagnostic_types(ls, rs)
        self.typ("E-TYP-040", f"`{op.text}` is not defined on {left} and {right}" + (f": {why}" if why else "") + " (6.9)",
                 op, "the operands of 6.9's table", f"{left}, {right}", op.text, "LANG-06-17")
        return Unknown()

    def newtype_arith(self, op: Token, l: Type, r: Type, lnode, rnode, l_iv: Optional[iv.Interval] = None) -> Optional[Type]:
        """An arithmetic operator with an operand of a newtype that derives `Arithmetic` (6.9, X-1404): the unit table
        (`N ± N`, `N × B`, `N ÷ B`, `N % B` and `N % N` give `N`, `N ÷ N` gives `B`), a literal read as the table
        says, each operation the representation's own (int_arith: its proof or, in a region, its checked operation),
        then the construction of `N` (nt_construct). `l_iv` is a chain's accumulated left interval. None when neither
        operand is such a newtype: the ordinary rules apply. Sets `nt_result_iv`. fortisc's `newtype_arith`."""
        ls, rs = strip(l), strip(r)
        if not known(ls) or not known(rs):
            return None
        la, ra = self.arith_newtype(ls), self.arith_newtype(rs)
        if la is None and ra is None:
            return None
        o = op.text
        decl, rep, base = la or ra
        n_t = ls if la is not None else rs
        if la is not None and ra is not None and not self.dc.same_type(ls, rs):
            return self.nt_refuse(op, ls, rs, "")
        if o not in ("+", "-", "*", "/", "%"):
            return self.nt_refuse(op, ls, rs, f"{decl.name} has no shift or bitwise operators")
        rep_iv = int_bounds(rep)
        if rep_iv is None:
            return self.newtype_number_arith(op, ls, rs, la, ra, lnode, rnode, decl, base, n_t)
        lit_l = int_literal(lnode) if la is None else None
        lit_r = int_literal(rnode) if ra is None else None

        def role(s, a, lit):
            if a is not None:
                return "N"
            if lit is not None:
                return "lit"
            return "B" if isinstance(s, (Named, Refined)) and core_name(s) == base.name and int_bounds(s) is not None else None
        lr, rr = role(ls, la, lit_l), role(rs, ra, lit_r)
        if lr is None or rr is None:
            return self.nt_refuse(op, ls, rs, "")
        # a literal is read as N beside `+` and `-`, and as B beside `*`, `/` and `%` (6.9)
        as_n = o in ("+", "-")
        fits = True
        if lr == "lit":
            fits = self.nt_literal_reading(lit_l, tokens(lnode)[0], decl.name, rep, base, as_n) and fits
            lr = "N" if as_n else "B"
        if rr == "lit":
            fits = self.nt_literal_reading(lit_r, tokens(rnode)[0], decl.name, rep, base, as_n) and fits
            rr = "N" if as_n else "B"
        pair = (lr, rr)
        refused = self.nt_unit_refusal(op, ls, rs, decl.name, pair)
        if refused is not None:
            return refused

        def interval(role_, s, node, lit, given):
            if lit is not None:
                return (lit, lit)
            if role_ == "N":
                return given if given is not None else self.nt_operand(node, rep_iv)
            return self.interval_of(s)
        if not fits:
            self.nt_result_iv = rep_iv                     # the literal is refused already: no second record for it
            return n_t
        a = interval(lr, ls, lnode, lit_l, l_iv)
        b = interval(rr, rs, rnode, lit_r, None)
        before = len(self.records)
        res = self.int_arith(op, base, a, b)
        self.nt_unnamed_family(before, base, o)
        self.nt_result_iv = int_bounds(strip(res))
        if o == "/" and pair == ("N", "N"):
            return res                                     # a plain number, refined to the computed interval (6.9)
        if len(self.records) == before:
            self.nt_construct(op, decl.name, rep, res)
        r_iv = self.nt_result_iv
        self.nt_result_iv = iv.meet(r_iv, rep_iv) if r_iv is not None else rep_iv
        if self.nt_result_iv is None:
            self.nt_result_iv = rep_iv
        return n_t

    def nt_unit_refusal(self, op: Token, ls: Type, rs: Type, n_name: str, pair: Tuple[str, str]) -> Optional[Type]:
        """The unit table's refusals (6.9, X-1404): `N ± B`, `N × N`, `B ÷ N` and `B % N`, each `E-TYP-040`."""
        o = op.text
        if o in ("+", "-") and pair != ("N", "N"):
            return self.nt_refuse(op, ls, rs, f"`{o}` takes two {n_name}: write {n_name}(value) to make one")
        if o == "*" and pair == ("N", "N"):
            return self.nt_refuse(op, ls, rs, f"a product of two {n_name} is not a {n_name}; scale by a plain number")
        if o in ("/", "%") and pair == ("B", "N"):
            return self.nt_refuse(op, ls, rs, f"a number divided by {n_name} has no unit Fortis names")
        return None

    def newtype_number_arith(self, op: Token, ls: Type, rs: Type, la, ra, lnode, rnode, decl: Decl, base: Named, n_t: Type) -> Type:
        """The unit table on a `Decimal`, `Float` or `Float32` representation (6.9, X-1404): the roles of
        `newtype_arith`, a literal of the representation's own kind (`2d`, `2.0`), and the representation's operator:
        on `Decimal` a checked region's checked operation and `E-TYP-040` outside one (6.4), on a float the total IEEE
        operation, with no `%` (6.5). Its construction is total, as neither has a refinement."""
        o = op.text
        if o == "%" and base.name in FLOAT_TYPES:
            return self.nt_refuse(op, ls, rs, f"{base.name} has no `%`")

        def role(s, a, node):
            if a is not None:
                return "N"
            if number_literal(node, base.name):
                return "N" if o in ("+", "-") else "B"      # a literal is read as the table says (6.9)
            return "B" if isinstance(s, Named) and core_name(s) == base.name else None
        lr, rr = role(ls, la, lnode), role(rs, ra, rnode)
        if lr is None or rr is None:
            others = {core_name(ls), core_name(rs)} - {None, base.name}
            ints = any(n in INT_TYPES or n in FLOAT_TYPES or n == "Decimal" for n in others)
            hint = {"Decimal": "write a Decimal literal with `d`", "Float": "write a Float literal with a point (`2.0`)",
                    "Float32": "write a Float32 literal with `f32` (`2.0f32`)"}.get(base.name, "") if ints else ""
            return self.nt_refuse(op, ls, rs, hint)
        refused = self.nt_unit_refusal(op, ls, rs, decl.name, (lr, rr))
        if refused is not None:
            return refused
        self.nt_result_iv = None
        res = self.arith(op, base, base)
        if not known(res) or (o == "/" and (lr, rr) == ("N", "N")):
            return res                                     # refused, or a plain number (6.9)
        return n_t

    def nt_fact(self, path: Optional[str], t: Type, e, computed: Optional[iv.Interval]):
        """After `let` or an assignment of an arithmetic newtype: the place has the interval of the value (6.3, 6.9;
        X-1404), as an integer place has: a compound assignment's computed interval, or its value's."""
        nd = self.arith_newtype(t) if path is not None else None
        if nd is None or int_bounds(nd[1]) is None:
            return
        rep_iv = int_bounds(nd[1])
        i = computed if computed is not None else (self.nt_operand(e, rep_iv) if e is not None else None)
        if i is not None and i != rep_iv:
            self.facts.ints[path] = i

    def newtype_negated(self, op: Token, operand, t: Type) -> Optional[Type]:
        """`-x` on an arithmetic newtype (6.9, X-1404): `0 - x` on the representation, then the construction."""
        nd = self.arith_newtype(t)
        if nd is None:
            return None
        decl, rep, base = nd
        rep_iv = int_bounds(rep)
        if rep_iv is None:
            return strip(t)                                # `Decimal`'s negation is total (6.5)
        a = self.nt_operand(operand, rep_iv)
        minus = Token("PUNCT", "-", op.line, op.col)
        before = len(self.records)
        res = self.int_arith(minus, base, (0, 0), a)
        self.nt_unnamed_family(before, base, "-")
        if len(self.records) == before:
            self.nt_construct(minus, decl.name, rep, res, unary=True)
        r_iv = int_bounds(strip(res))
        self.nt_result_iv = (iv.meet(r_iv, rep_iv) if r_iv is not None else None) or rep_iv
        return strip(t)

    def newtype_compare(self, op: Token, l: Type, r: Type, lnode, rnode) -> bool:
        """`total < 500`: a literal compared with an arithmetic newtype is read as the newtype (6.9, X-1404), judged as
        `N(literal)`. True when this was such a comparison."""
        ls, rs = strip(l), strip(r)
        la, ra = self.arith_newtype(ls), self.arith_newtype(rs)
        if la is not None and ra is not None:
            # two of one newtype over a float: IEEE comparisons, `NaN` equal to nothing, with the derivation (6.9, 6.5)
            return la[2].name in FLOAT_TYPES and self.dc.same_type(ls, rs)
        if la is None and ra is None:
            return False
        decl, rep, base = la or ra
        n_t = ls if la is not None else rs
        other = rnode if la is not None else lnode
        if int_bounds(rep) is None:
            if not number_literal(other, base.name):
                return False
            if base.name not in FLOAT_TYPES:
                self.compare(op, n_t, n_t)                 # `price > 0d`: the literal is read as the newtype (6.9)
            return True
        lit = int_literal(other)
        if lit is None:
            return False
        self.nt_literal_reading(lit, tokens(other)[0], decl.name, rep, base, True)
        self.compare(op, n_t, n_t)
        return True

    def newtype_narrowing(self, lnode, rnode, lt: Type, rt: Type) -> Optional[Tuple[iv.Interval, iv.Interval]]:
        """The intervals a comparison of an arithmetic newtype's places narrows by (6.3, 6.9; X-1404): two of the same
        newtype, or one and a literal read as it; None otherwise."""
        ls, rs = strip(lt), strip(rt)
        la, ra = self.arith_newtype(ls), self.arith_newtype(rs)
        if la is None and ra is None:
            return None
        rep_iv = int_bounds((la or ra)[1])
        if rep_iv is None:
            return None
        if la is not None and ra is not None:
            if not self.dc.same_type(ls, rs):
                return None
            return self.nt_operand(lnode, rep_iv), self.nt_operand(rnode, rep_iv)
        lit = int_literal(rnode if la is not None else lnode)
        if lit is None:
            return None
        if la is not None:
            return self.nt_operand(lnode, rep_iv), (lit, lit)
        return (lit, lit), self.nt_operand(rnode, rep_iv)

    def checked_alternative(self, node, op: Token, family: str = "Int"):
        """An unproved `a + b` (`-`, `*`) on `Int`, or another integer type with the checked family, in a `try`
        function: `Int.add(a, b) or fail`, `Int32.add(a, b) or fail` (6.4; fortisc's `checked_alternative`, D-1895,
        X-1377)."""
        f = {"+": "add", "-": "sub", "*": "mul"}.get(op.text)
        if f is None or not self.in_try or "lambda" in self.ctx:
            return
        kids = children(node)
        ts = [t for t in tokens(node) if t.kind != "NL"]
        if not ts or ts[0].line != ts[-1].line:
            return
        # each operand as the source spells it, spliced from its own columns: re-joining tokens would rewrite the text
        # inside a string literal operand, and so the program's meaning (D-2013)
        self.records[-1]["correction"] = {"kind": "use the checked operation", "edits": [{
            "file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[-1].line,
            "end_column": ts[-1].col + len(ts[-1].text), "replacement": f"{family}.{f}({spelled(tokens(kids[0]))}, {spelled(tokens(kids[2]))}) or fail"}]}

    def decimal_correction(self, node, i, left, right):
        """Offer the explicit Decimal spelling at a refused arithmetic operator (6.4). The text is the operand's own
        spelling, and `as Decimal` takes parentheses only where it would bind into the operand (5.6); the Rust checker's
        `decimal_correction` gives the same edit. A correction is offered only where applying it fixes the operator
        (D-1893): the checked form `(a + b or fail)` only in a `try` function, and an operand's spelling only in a
        region; none in an interpolation hole, which may not handle an outcome (3.6)."""
        lb, rb = core_name(strip(left)), core_name(strip(right))
        kids = children(node)
        if "Decimal" not in (lb, rb) or kids[i].text not in ("+", "-", "*", "/", "%") or self.hole_depth:
            return
        if lb == rb and not self.in_try:
            return
        if lb != rb and not (self.regions and (kids[i].line, kids[i].col) in self.regions[-1]["ops"]):
            return
        if lb == rb:
            ts = tokens(node)
            replacement = f"({spelled(ts)} or fail)"
        elif (lb == "Decimal" and rb in INT_TYPES) or (rb == "Decimal" and lb in INT_TYPES):
            operand = kids[i + 1] if lb == "Decimal" else ("additiveExpr", kids[:i])
            ts = tokens(operand)
            text = spelled(ts)
            shape = postfix_shape(kids[i + 1] if lb == "Decimal" else kids[0] if i == 1 else operand)
            if region_operators(operand) & self.checked_ops:
                replacement = f"({spelled(ts[1:-1]) if shape == 'parenthesised' else text} or fail) as Decimal"
            elif len(ts) == 1 and ts[0].kind == "INT":
                replacement = decimal_spelling(text)
            else:
                replacement = f"{text} as Decimal" if shape else f"({text}) as Decimal"
        else:
            return
        if not ts or ts[0].line != ts[-1].line:
            return
        self.records[-1]["correction"] = {"kind": "use Decimal checked arithmetic", "edits": [{
            "file": self.dc.file, "line": ts[0].line, "column": ts[0].col,
            "end_line": ts[-1].line, "end_column": ts[-1].col + len(ts[-1].text), "replacement": replacement}]}

    def int_arith(self, op: Token, base: Named, a: Optional[iv.Interval], b: Optional[iv.Interval],
                  fa: Optional[iv.Interval] = None, fb: Optional[iv.Interval] = None) -> Type:
        """Proof-required integer operators (6.4): the result is the base refined to the computed interval, or E-REF-002.
        `a` and `b` are the operands' intervals by their types, v1.0's, and give the result's type, v1.0's; `fa` and `fb`
        are the first cut's, within them, and decide whether the operation is proved, and give `last_fine`, the result's
        interval for the proofs that read it (X-1402; D-2610)."""
        self.last_fine = None
        if a is None or b is None:
            return base
        fa = a if fa is None else (iv.meet(fa, a) or a)
        fb = b if fb is None else (iv.meet(fb, b) or b)
        full = INT_TYPES[base.name]
        width = {"Int8": 8, "UInt8": 8, "Byte": 8, "Int16": 16, "UInt16": 16, "Int32": 32, "UInt32": 32}.get(base.name, 64)
        if op.text in ("&", "|", "^"):
            return base                    # bitwise operators are total (6.4 lists only + - * / % << >> as proof-required)
        family = base.name in FAMILY_TYPES
        checked = f"{base.name}.{CHECKED_NAMES[op.text]}" if family and op.text in CHECKED_NAMES else "a checked operation"
        r = iv.arith(op.text, a, b, width)
        rf = iv.arith(op.text, fa, fb, width)
        in_region = bool(self.regions) and (op.line, op.col) in self.regions[-1]["ops"]
        if in_region and family:
            # the operator's type, whose checked operation it is when unproved (6.4, X-1377); a proved one gives the same
            # value whichever bounds check it
            self.region_types.setdefault(os.path.abspath(self.dc.file), {})[(op.line, op.col)] = base.name
        proved = self.proved(op, base, fa, fb, rf)
        if in_region and family and op.text in CHECKED_OPS and not proved:
            # the checked operation (6.4, X-345, X-1377): it fails as `Int.add` and its family fail, `Int32.add` and
            # its family on an `Int32`, and its success value has the operation's interval clipped to the type's range,
            # as theirs does (6.3)
            self.regions[-1]["checked"].append(op)
            self.checked_ops.add((op.line, op.col))
            if op.text != "%" and fx.lowering_allocates("failure_payload"):
                self.eff.add("alloc", "proved", op)
            clipped = iv.meet(r, full) if r is not None else None
            self.last_fine = iv.meet(rf, full) if rf is not None else None
            return Refined(base, clipped[0], clipped[1]) if clipped is not None else base
        if proved:
            self.last_fine = rf
            if self.proved(op, base, a, b, r):
                return Refined(base, r[0], r[1])
            if in_region and family and op.text in CHECKED_OPS:
                # v1.0 checked it: its type stays the checked operation's success value (D-2610)
                clipped = iv.meet(r, full) if r is not None else None
                return Refined(base, clipped[0], clipped[1]) if clipped is not None else base
            return base                   # v1.0 refused it, with this type: nothing narrower is inferred (D-2610)
        if family and op.text in CHECKED_OPS:
            form = "-x" if op.text == "-" and a == (0, 0) else f"a {op.text} b"
            checked = f"{checked}, or write the operator as the checked operation: `{form} or fail` (or `or recover`, `catch`)"
        elif not family:
            # `Byte` declares no checked family (6.4, X-1377): only a proof makes the operator safe
            checked = f"a refined type or a test that proves it ({base.name} has no checked operation)"
        else:
            checked = f"a refined type or a test that proves it (`{op.text}` has no checked operation)"
        if in_region:
            self.regions[-1]["refused"] = True     # rejected below: the region's handler adds no record of its own (6.4)
        if rf is None:
            why = "the divisor may be zero" if op.text in ("/", "%") else f"the shift amount is not proved within [0, {width - 1}]"
            status = "violated" if (op.text in ("/", "%") and fb == (0, 0)) else "unproved"
            self.ref("E-REF-002", f"`{op.text}` is not proved safe: {why} (operands {self.show_iv(fa)}, {self.show_iv(fb)}); use {checked}", op, status, f"divisor excluding 0" if op.text in ("/", "%") else f"[0, {width - 1}]", self.show_iv(fb))
            return base
        if op.text == "/" and fa[0] <= full[0] and fb[0] <= -1 <= fb[1]:
            self.ref("E-REF-002", f"`/` is not proved safe: MIN / -1 cannot be excluded (operands {self.show_iv(fa)}, {self.show_iv(fb)}); use {checked}", op, "unproved", self.show_iv(full), self.show_iv(fa))
            return base
        status = "violated" if (rf[1] < full[0] or rf[0] > full[1]) else "unproved"
        if not iv.fault("clip-drops-root"):
            self.ref("E-REF-002", f"`{op.text}` may overflow {base.name}: operands {self.show_iv(fa)} and {self.show_iv(fb)} give {self.show_iv(rf)}; use {checked}", op, status, self.show_iv(full), self.show_iv(rf))
        self.last_fine = self.unproved_interval(rf, full)
        return base

    @staticmethod
    def unproved_interval(r: iv.Interval, full: iv.Interval) -> Optional[iv.Interval]:
        """R11 (6.4; X-1402): an operation that is not proved has the interval of the operation clipped to its type's
        range, so the code after it is judged as if it had succeeded, and one unproved operation gives one record."""
        return iv.meet(r, full)

    def integer_function(self, owner: str, sig, arg_types, result: Type, tok: Token) -> Type:
        """`T.abs`, `T.min`, `T.max` and `T.clamp` (6.3, 6.4; X-1378): the value has the interval the function gives on
        its arguments' intervals, as a checked operation's success value has (`abs` clipped to `T`'s range); and
        `clamp` is total, so its call must prove its low bound at most its high bound, or it is `E-REF-002`, as
        `Array.set`'s index is (D-1891). An argument of another type, refused already, leaves the declared result.
        fortisc's `integer_function` gives the same."""
        full = INT_TYPES[owner]
        given = {p[0]: (t, e) for p, t, e in arg_types}
        spans = {}
        for p in sig.params:
            t = given.get(p[0], (None, None))[0]
            if t is None or not self.fits(t, full):
                return result
            i = self.interval_of(t)
            if i is None:
                return result
            spans[p[0]] = (max(i[0], full[0]), min(i[1], full[1]))
        if sig.name == "clamp":
            v, low, high = spans["value"], spans["low"], spans["high"]
            if low[1] > high[0]:
                e = given["low"][1]
                at = tokens(e)[0] if e is not None and tokens(e) else tok
                status = "violated" if low[0] > high[1] else "unproved"
                shown = f"low {self.show_iv(low)}, high {self.show_iv(high)}"
                self.ref("E-REF-002", f"`{owner}.clamp` is not proved safe: its low bound may exceed its high bound ({shown}); give it bounds the checker can order, such as constants or refined types, or write `{owner}.max(low, {owner}.min(value, high))`",
                         at, status, "low <= high", shown)
                return result
            r = (min(max(v[0], low[0]), high[0]), min(max(v[1], low[1]), high[1]))
        elif sig.name in ("min", "max"):
            a, b = spans["a"], spans["b"]
            pick = min if sig.name == "min" else max
            r = (pick(a[0], b[0]), pick(a[1], b[1]))
        else:
            a = spans["a"]
            r = a if a[0] >= 0 else (-a[1], -a[0]) if a[1] <= 0 else (0, max(-a[0], a[1]))
            clipped = iv.meet(r, full)
            if clipped is None or not isinstance(result, Named) or result.name != "Outcome":
                return result                    # `abs` of MIN alone always fails: the declared result
            return dataclasses.replace(result, args=(Refined(Named(owner), clipped[0], clipped[1]),))
        return Refined(Named(owner), r[0], r[1])

    def fits(self, t: Type, full: iv.Interval) -> bool:
        """Whether `t` is an integer type, or an integer literal's, whose interval lies within `full`: a value that widens
        to the type of that range at a call (6.3, 6.13; X-1377). fortisc's `fits`."""
        i = self.interval_of(t)
        return core_name(strip(t)) in INT_TYPES and i is not None and full[0] <= i[0] and i[1] <= full[1]

    @staticmethod
    def proved(op: Token, base: Named, a: iv.Interval, b: iv.Interval, r: Optional[iv.Interval]) -> bool:
        """Whether the interval rules prove an integer operation safe (6.4): no division by zero, no out-of-range shift, no
        `MIN / -1` and no overflow."""
        full = INT_TYPES[base.name]
        if r is None:
            return False
        if op.text == "/" and a[0] <= full[0] and b[0] <= -1 <= b[1]:
            return False
        return full[0] <= r[0] and r[1] <= full[1]

    def compare(self, op: Token, l: Type, r: Type):
        ls, rs = concrete(strip(l)), concrete(strip(r))
        if not known(ls) or not known(rs):
            return
        operation = "equals" if op.text in ("==", "!=") else "compare"
        actual = ls.inner if isinstance(ls, OptionalT) else ls
        operation_effects = self.operation_summary(actual, operation, op)
        self.eff.imports(operation_effects, op)
        self.instantiate_terms(operation_effects, {}, op)
        if op.text in ("==", "!="):
            if isinstance(ls, OptionalT) and rs == OptionalT(NEVER) or isinstance(rs, OptionalT) and ls == OptionalT(NEVER):
                return              # null test (6.8)
            a = ls.inner if isinstance(ls, OptionalT) else ls
            b = rs.inner if isinstance(rs, OptionalT) else rs
            if core_name(a) in ("Float", "Float32") and core_name(b) == core_name(a):
                return              # IEEE equality (6.5)
            ok, _ = assignable(self.dc, a, b)
            ok2, _ = assignable(self.dc, b, a)
            if ok is False and ok2 is False:
                shown, wanted = diagnostic_types(ls, rs)
                self.typ("E-TYP-040", f"`{op.text}` compares {shown} with {wanted}", op, shown, wanted, op.text, "LANG-06-08" if isinstance(ls, OptionalT) != isinstance(rs, OptionalT) else "LANG-06-01")
                return
            if self.bound_holds(a, Named("Equatable")) is False:
                display_0, display_1 = diagnostic_types(a, Named("Equatable"))
                self.typ("E-TYP-040", f"`{op.text}` needs {display_1}; {display_0} does not implement it", op, display_1, display_0, op.text)
            return
        a, b = ls, rs
        if core_name(a) in ("Float", "Float32") and core_name(b) == core_name(a):
            return
        ok, _ = assignable(self.dc, a, b)
        ok2, _ = assignable(self.dc, b, a)
        if ok is False and ok2 is False:
            shown, wanted = diagnostic_types(a, b)
            self.typ("E-TYP-040", f"`{op.text}` compares {shown} with {wanted}", op, shown, wanted, op.text)
            return
        if self.bound_holds(a, Named("Comparable")) is False:
            display_0, display_1 = diagnostic_types(a, Named("Comparable"))
            self.typ("E-TYP-040", f"`{op.text}` needs {display_1}; {display_0} does not implement it", op, display_1, display_0, op.text)

    def optional_failure(self, node, env, expected):
        """X-783: unwrap once; the error branch leaves the activation and lends nothing onward."""
        kids = children(node)
        left = self.infer(kids[0], env, OptionalT(expected) if expected is not None else None)
        self.hand_on(kids[0])                       # the present value is the expression's (R28)
        self.settle_element()
        ls = strip(left)
        if not isinstance(ls, OptionalT):
            self.typ("E-TYP-040", "`or fail Error(...)` needs an optional left operand", tokens(kids[0])[0], "T?", ls.show(), "or fail", "LANG-06-08")
            inner = Unknown("optional")
        else:
            inner = self.coalesce_result(ls.inner, NEVER, kids[0], None, env)
        lp = self.path_of_expr(kids[0])
        if lp is not None and find(kids[0], "markerExpr") is None and self.is_bearing(inner) and not isinstance(inner, LoanT):
            self.coalesced_places[id(node)] = lp
        elif lp is None and (ep := self.unmarked_element(kids[0], inner)) is not None:
            self.coalesced_places[id(node)] = ep   # `ts[0] or fail …`: a list's element is a place (7.2; D-2369)
        # A failure branch terminates. Keep its effects and diagnostics, but only the present path continues.
        success_facts, success_own, success_carried = self.facts.copy(), self.own.copy(), list(self.carried)
        failure = self.infer(kids[-1], env, FAILURE)
        self.hand_on(kids[-1])                      # the failure propagates (R28)
        self.expect(failure, FAILURE, tokens(kids[-1])[0], "optional failure")
        fp = self.path_of_expr(kids[-1])
        if fp is not None:
            self.use_place(fp, tokens(kids[-1])[0], "move", env)
            self.own.move(fp)
        self.consume(fp)
        self.settle_element()
        ortok = kids[1]
        self.eff.fails_with(failure_set(failure), ortok)
        self.unwind_point(ortok, "or fail", env)
        self.obs_exit("failure", ortok, f"the `or fail` at line {ortok.line}")
        if not self.in_try:
            self.rec("E-ERR-001", "`or fail` outside a `try` function", "LANG-10-01", ortok,
                     {"obligation_origin": f"{ortok.line}:{ortok.col}", "unconsumed_path": "or fail"})
        if self.defer_depth:
            self.def_err("E-DEF-001", "`or fail` inside a deferred block", ortok, "or fail")
        self.facts, self.own, self.carried = success_facts, success_own, success_carried
        self.note_owned_part(node, inner, self.has_owned_part(kids[0]))
        return inner

    def outcome(self, node, env: Env, expected) -> Type:
        kids = children(node)
        words = [k.text for k in kids if isinstance(k, Token)]
        if words[:2] == ["or", "fail"] and len(kids) == 4:
            return self.optional_failure(node, env, expected)
        # the left operand of an outcome operator, when it is integer arithmetic, is a checked region: an `Int` operator
        # in it that the interval rules cannot prove safe is the checked operation, and the region fails as it fails
        # (6.4, X-345)
        ops = region_operators(kids[0]) if len(kids) > 1 else set()
        if ops:
            self.regions.append({"ops": ops, "checked": []})
        handled_as = self.handled_conversion(kids[0]) if len(kids) > 1 else None
        if handled_as is not None:
            self.handled_as.add(handled_as)        # a conversion the handler handles directly (6.13, X-1402)
        if len(kids) > 1:
            self.mark_consumed(kids[0])             # `or` and `catch` consume the outcome themselves (14)
        left = self.infer(kids[0], env, expected if len(kids) == 1 else None)
        region = self.regions.pop() if ops else None
        if len(kids) == 1:
            return left
        self.hand_on(kids[0])                       # `or` and `catch` consume the outcome (10.2; R28)
        if region is not None and region["checked"]:
            left = Named("Outcome", (left,), failures=self.region_failures(region["checked"]))
        left = self.proved_handler(node, left, region, handled_as)
        ls = strip(left)
        inner: Type = Unknown("outcome")
        if isinstance(ls, Named) and not ls.package and ls.name == "Outcome" and ls.args:
            inner = ls.args[0]
        elif known(ls):
            if region is not None and region.get("refused"):
                pass                                # an operator the region could not check is E-REF-002 already (6.4)
            elif region is not None:
                self.typ("E-TYP-040", f"`{' '.join(words[:2])}` needs an Outcome left operand: this arithmetic is proved safe ({ls.show()}) and cannot fail, so drop `{' '.join(words[:2])}`", tokens(kids[0])[0], "Outcome[T]", ls.show(), words[0], "LANG-06-08")
            else:
                self.typ("E-TYP-040", f"`{' '.join(words[:2])}` needs an Outcome left operand, got {ls.show()}", tokens(kids[0])[0], "Outcome[T]", ls.show(), words[0], "LANG-06-08")
            return Unknown()
        self.consume(self.path_of_expr(kids[0]))
        if "fail" in words:
            if self.defer_depth:
                self.def_err("E-DEF-001", "`or fail` inside a deferred block: there is no outcome to propagate to (12.1)", next(k for k in kids if isinstance(k, Token) and k.text == "or"), "or fail")
            self.eff.fails_with(failure_set(ls), kids[0] if isinstance(kids[0], Token) else tokens(kids[0])[0])
            ortok = next(k for k in kids if isinstance(k, Token) and k.text == "or")
            self.unwind_point(ortok, "or fail", env)
            self.obs_exit("failure", ortok, f"the `or fail` at line {ortok.line}")
            if not self.in_try:
                self.rec("E-ERR-001", "`or fail` outside a `try` function", "LANG-10-01", next(k for k in kids if isinstance(k, Token) and k.text == "or"), {"obligation_origin": f"{tokens(kids[0])[0].line}:{tokens(kids[0])[0].col}", "unconsumed_path": "or fail"})
                self.make_try()
            return inner
        # the replacement value unifies with the expected type when the success value injects into it (Money into Money?)
        target = inner
        es = strip(expected) if expected is not None else None
        if es is not None and known(es) and known(inner) and assignable(self.dc, inner, es)[0]:
            target = es
        after_left = self.facts.copy()          # the success path's state (D-76)
        skip_own = self.own.copy()              # the handler runs only on failure (10.2); the outcome itself is already consumed
        if "recover" in words:
            self.eff.add("recovers", "proved", tokens(kids[-1])[0])   # `or recover` discharges without a report (10.2)
            r = self.infer(kids[-1], env, expected=target)
            self.hand_on(kids[-1])                         # the replacement is the expression's value (R28)
            self.facts = after_left.join(self.facts)       # D-76: the replacement runs only on failure
            self.join_conditional(skip_own)
            # an `or recover` whose value side lends and whose replacement is the expression's own (7.9; D-366, D-369)
            self.note_owned_part(node, target, self.owns_value(kids[-1], r, env) or self.has_owned_part(kids[-1]) or self.has_owned_part(kids[0]))
            if known(target):
                if r == OptionalT(NEVER) and not isinstance(strip(target), OptionalT):
                    return OptionalT(target)           # `e or recover null`: the expression is T? (6.8)
                self.expect(self.fine_type(kids[-1], r), target, tokens(kids[-1])[0], "`or recover` value")
                self.loan_into_owned(r, target, tokens(kids[-1])[0], "the `or recover` value")
            return target
        # catch e { ... }
        ident = next(k for k in kids if isinstance(k, Token) and k.kind == "LOWER")
        e = Env(env)
        e.set(ident.text, replace(FAILURE, failures=failure_set(ls)), kind="catch")
        self.ctx.append("catch")
        self.arm_types.append([])
        self.arm_loans.append([])
        self.arm_owned.append(False)
        self.exit_frames.append((self.depth, []))
        self.give_captures.append([])
        self.branch_expected.append(target)
        # the handler is the expression's own block, never a lambda's in the left operand (D-941)
        blk = tree_mod.child(node, "block")
        self.own.obligations[ident.text] = (ident, self.depth + 1)       # the bound failure is owed inside the block
        self.catch_bound.append(ident.text)
        if not self.terminates(blk):
            self.obl_err("E-OBL-002", "a catch block must end every path in `recover`, `return`, `fail` or a Never call", next(k for k in kids if isinstance(k, Token) and k.text == "catch"), f"{ident.line}:{ident.col}", ident.text, "LANG-10-01")
        self.walk_block(blk, e)
        _, recovered = self.exit_frames.pop()
        self.give_captures.pop()      # the skip path joins the handler's end state below, which keeps a capture partial
        # D-76: the handler runs only on failure, and its value leaves at each `recover`
        self.facts = Facts.join_all(([] if iv.fault("expr-last-path") and recovered else [after_left]) + recovered + ([] if self.terminates(blk) else [self.facts]))
        self.branch_expected.pop()
        self.catch_bound.pop()
        self.reported.discard(ident.text)
        self.own.obligations.pop(ident.text, None)
        self.own.reinit(ident.text)
        # A handler that leaves the function (`return`, `fail`) does not continue into this expression,
        # so its consume is not a path of the value (10.2). A `recover` does continue, and so does a
        # handler that fails to terminate. The catch binding itself was popped above.
        if self.terminates(blk) and not recovered:
            self.own = skip_own
        else:
            self.join_conditional(skip_own)
        rec = self.arm_types.pop()
        handed = self.arm_loans.pop()
        owned = self.arm_owned.pop()
        self.ctx.pop()
        if known(target) and any(t == OptionalT(NEVER) for t, _ in rec) and not isinstance(strip(target), OptionalT):
            target = OptionalT(target)      # `recover null`: the expression is T? (6.8)
        for t, tok in rec:
            if known(target):
                self.expect(t, target, tok, "`recover` value")
                self.loan_into_owned(t, target, tok, "the `recover` value")
        self.take_handed(node, handed)      # a recovered loan goes to the expression's consumer (7.3; D-355)
        self.note_owned_part(node, target, owned or self.has_owned_part(kids[0]))
        return target                       # plug-in: every path ends in recover/return/fail (E-OBL-002, DEL-17)

    # ---- a proof the checker no longer needs (6.4, 6.13; X-1402, P0) --------------------------
    def handled_conversion(self, left) -> Optional[Tuple[int, int]]:
        """The position of the last `as` of a conversion that is the whole left operand of a handler, through
        parentheses: `x as T or fail`, `(x as T) catch e { … }`."""
        n = left
        while not isinstance(n, Token):
            kids = children(n)
            if name(n) == "asExpr" and len(kids) > 1:
                return (kids[-2].line, kids[-2].col)
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]
            elif len(kids) == 1:
                n = kids[0]
            else:
                return None
        return None

    def proved_handler(self, node, left: Type, region, handled_as) -> Type:
        """P0 (6.4, 6.13; X-1402): a handler on a checked region whose operators the interval rules all prove, or on a
        conversion the checker proves within its target (`proved_conversion`), never runs. The checker accepts it
        with the warning `E-REF-004`, whose correction removes the handler (and the `as T` of a conversion into a
        refinement), and types it as it would if the proof were missing: an `Outcome` with the same failures, its
        operators the checked operations, which cannot fail. So a release that proves more never turns an accepted
        program into a rejected one, and never changes a function's `try`, `recovers` or failures. fortisc's
        `proved_handler` gives the same."""
        kids = children(node)
        ls = strip(left)
        is_outcome = isinstance(ls, Named) and not ls.package and ls.name == "Outcome"
        conv = self.p0_conversions.pop(handled_as, None) if handled_as is not None else None
        proved = (region is not None and not region["checked"] and not region.get("refused") and known(ls) and not is_outcome
                  and core_name(ls) in FAMILY_TYPES)
        if iv.fault("region-proved-early") and region is not None and region["checked"] and not region.get("refused"):
            proved = True                         # the apparatus's fault: a region with some operators proved counts
        if conv is None and not proved:
            return left
        handler = next(k for k in kids[1:] if isinstance(k, Token))
        written = "catch" if handler.text == "catch" else " ".join(k.text for k in kids[1:3] if isinstance(k, Token))
        ts = tokens(kids[0])
        if conv is not None:
            what, src_t, dst_t = conv
            if what == "refine":
                # the operand, without `as T` and the handling: everything before the conversion's last `as`
                cut = next(i for i, t in enumerate(ts) if (t.line, t.col) == handled_as) - 1
                msg = (f"`as {dst_t.show()}` never fails: the checker proves the value within it ({src_t.show()}), so "
                       f"`{written}` handles nothing; drop the conversion and its handling (6.13)")
            else:
                cut = len(ts) - 1
                msg = f"`as {dst_t.show()}` is proved total ({src_t.show()}), so `{written}` handles nothing; drop `{written}` (6.13)"
            shown = src_t.show()
        else:
            cut = len(ts) - 1
            if not is_outcome:
                # the region is typed as though unproved: each operator is its checked operation, which cannot fail
                for t in ts:
                    if (t.line, t.col) in region["ops"] and t.text in CHECKED_OPS:
                        region["checked"].append(t)
                        self.checked_ops.add((t.line, t.col))
                        if t.text != "%" and fx.lowering_allocates("failure_payload"):
                            self.eff.add("alloc", "proved", t)
            msg = f"`{written}` handles nothing: this arithmetic is proved safe ({ls.show()}) and cannot fail; drop `{written}` (6.4)"
            shown = ls.show()
        last, end = ts[cut], tokens(node)[-1]
        r = self.dc.rec("E-REF-004", msg, "LANG-06-02", handler,
                        {"required_range": "an outcome to handle", "proved_interval": shown, "widening_point": ""})
        r["severity"] = "warning"
        if not self.hole_depth:
            r["correction"] = {"kind": "drop the proved handler", "edits": [{
                "file": self.dc.file, "line": last.line, "column": last.col + len(last.text),
                "end_line": end.line, "end_column": end.col + len(end.text), "replacement": ""}]}
        if is_outcome:
            return left
        # the failures the region would have unproved (X-1401): a proof never changes a function's failures
        return Named("Outcome", (left,), failures=self.region_failures(region["checked"])) if region is not None and region["checked"] \
            else Named("Outcome", (left,))

    def proved_conversion(self, as_tok: Token, s: Type, d: Type, what: str) -> None:
        """A conversion the interval rules prove within its target (P0, 6.13; X-1402): into a refinement the operand's
        declared type is not already within, or a newtype wrap a handler handles. It stays the fallible conversion
        (its `as` lowered checked, which cannot fail), and is the warning `E-REF-004`: `proved_handler` reports it
        with its correction where a handler handles it directly, and here, with none, where it does not."""
        pos = (as_tok.line, as_tok.col)
        self.checked_ops.add(pos)                 # the backends lower this `as` as the checked conversion
        if pos in self.handled_as:
            self.p0_conversions[pos] = (what, s, d)
            return
        r = self.dc.rec("E-REF-004", f"`as {d.show()}` never fails: the checker proves the value within it ({s.show()}); "
                        f"use the value without the conversion (6.13)", "LANG-06-02", as_tok,
                        {"required_range": d.show(), "proved_interval": s.show(), "widening_point": ""})
        r["severity"] = "warning"

    @staticmethod
    def refinement_within(s: Type, d: Refined) -> bool:
        """A refinement `s` whose range lies within the refinement `d` of the same kind (6.3): a subtype already."""
        return (isinstance(s, Refined) and s.kind == d.kind
                and (d.lo is None or (s.lo is not None and s.lo >= d.lo))
                and (d.hi is None or (s.hi is not None and s.hi <= d.hi)))

    # ---- conversions (6.13, X-475) ----------------------------------------------------
    def conversion(self, node, env: Env) -> Type:
        """`x as T` (6.13, X-475): the operand converted by the one conversion declared for the pair (its type, `T`):
        a row of the built-in table (checker/conversions.py), or a base type into a refinement of it, the old
        `validate` (6.3). A total conversion has type `T`; a fallible one `Outcome[T]`, handled on the line like any
        outcome. A pair with no conversion is `E-TYP-180`; the identity, and a refinement to its base or a wider
        refinement (subtyping, 6.3), is `E-TYP-181`. The chain reads left to right. The operand is passed as to a
        call with one read parameter (5.7): a bare ownership-bearing place is loaned for the conversion, `move p`
        moves it in, and the loan ends when the conversion returns."""
        kids = children(node)
        operand, as_tok = kids[0], kids[1]
        incoming_loans = len(self.carried)
        saved_res, self.own.reservations = self.own.reservations, []
        self.res_stack.append(saved_res)
        self.pending = None
        # A table field is typed by use (14). A newtype wrap supplies its representation base, as the
        # retired validator's parameter does, and each row is checked against it (D-507).
        path = self.path_of_expr(operand)
        prefix = f"{self.row_name}." if self.row_name is not None else None
        row_source = None
        if prefix is not None and path is not None and path.startswith(prefix) and "." not in path[len(prefix):]:
            target = self.dc.type_of_ref(kids[2])
            decl = self.dc.resolve_type(target)
            if decl is not None and decl.kind == "type" and decl.alias is not None:
                rep = strip(decl.alias)
                row_source = rep.base if isinstance(rep, Refined) else rep
            if row_source is None:
                row_source = self.row_source_types.get(path[len(prefix):])
            if row_source is None and decl is not None:
                sources = [c.other for c in self.dc.instantiated_conversions(decl, target)
                           if c.direction == "from" and (c.exported or decl.module == self.module)]
                if len(sources) == 1: row_source = sources[0]
        saved_sharpened, self.sharpened = self.sharpened, {}
        t = self.infer(operand, env, expected=row_source)
        sharpened, self.sharpened = self.sharpened, saved_sharpened
        if not known(t) and row_source is not None:
            t = row_source
        # the operand's type as declared, before the facts sharpened it: a place's binding, parameter or field type;
        # any other operand's type comes from the interval rules, so nothing is declared (P0, 6.13; X-1402)
        opath = self.path_of_expr(operand)
        declared = sharpened.get(opath, t) if opath is not None else False
        if self.pending is not None:
            path, mk, mtok = self.pending
            self.pending = None
            if mk == "move":
                self.reserve(path, "move", mtok)          # moved into the conversion, as into a read parameter (7.5)
            elif mk == "editable":
                self.own_err("E-OWN-001", f"a conversion reads `{path}`: write `{path}` or `alias {path}`, not `editable`", mtok, path, "wrong marker", "LANG-07-01")
        else:
            path = self.path_of_expr(operand)
            if path is not None and find(operand, "markerExpr") is None and self.is_bearing(t):
                self.reserve(path, "alias", as_tok)       # the implicit read loan of a call argument (7.5)
        self.activate(as_tok, False, env, {})
        self.res_stack.pop()
        self.own.reservations = saved_res
        # the operand the first `as` of the chain converts, for a declared member that consumes it (6.13, X-551)
        mk_node = find(operand, "markerExpr")
        ctx = (self.path_of_expr(operand), tokens(mk_node)[0].text if mk_node is not None else None)
        for i in range(1, len(kids), 2):
            self.conversion_takes = False
            t = self.convert_once(t, self.dc.type_of_ref(kids[i + 1]), kids[i], env, ctx if i == 1 else None,
                                  declared=declared if i == 1 else None, fine=self.fine_type(operand, t) if i == 1 else None)
            if i == 1 and self.conversion_takes:
                self.hand_on(operand)             # the conversion takes its fresh source; a read one leaves it a temporary (R28)
            if self.test_body and (i + 2 < len(kids) or id(node) not in self.consumed_ops):
                t = self.unwrap_call(kids[i], t, env)
            result = t.args[0] if isinstance(t, Named) and not t.package and t.name == "Outcome" and t.args else t
            if known(result) and not self.loan_carrying_or_cursor(result) and not self.holds_loan(result):
                del self.carried[incoming_loans:]  # D-419: keep enclosing receiver/argument loans.
        return t

    def member_conversion(self, s: Type, d: Type):
        """The declared conversion for the pair (`s`, `d`): a `convert to d` member of the source's type, or a
        `convert from s` member of the target's (6.13, X-551). None when the pair has none; "two" when both sides
        declare one and an `as` would have to choose (E-TYP-182). A member without `export` resolves only inside the
        module that declares it, so the pair has no conversion elsewhere. A refined source is a value of its base
        (6.3): the member converts the base's values, as a built-in row does."""
        src = s.base if isinstance(s, Refined) else s
        if is_strlit(src):
            src = STRING_VIEW
        found = []
        for t, direction, other in ((src, "to", d), (d, "from", src)):
            if not isinstance(t, Named):
                continue
            decl = self.decl_of(t)
            if decl is None or decl.kind not in ("class", "enum"):
                continue
            for cvm in self.dc.instantiated_conversions(decl, t):
                if cvm.direction == direction and self.dc.same_type(cvm.other, other) and (cvm.exported or decl.module == self.module):
                    found.append((decl, cvm))
        if len(found) > 1:
            return "two"
        return found[0] if found else None

    def newtype_conversion(self, src: Type, dst: Type):
        return self.dc.newtype_conversion(src, dst)

    def convert_once(self, src: Type, dst: Type, as_tok: Token, env: Optional[Env] = None, operand=None, declared=None, fine=None) -> Type:
        """One `as T` of a chain: the conversion for (type of the operand, `T`), recorded at the `as` token for the
        backends, and its result type. `operand` is the (path, marker) of the chain's operand, for the first `as`:
        a declared member written `owned` consumes it, and the use site needs `move` (or `copy`). `declared` is the
        operand's type before the facts sharpened it, False when it has none (P0; X-1402), None when `src` is it; `fine`
        is the operand's type narrowed to the first cut's interval (`fine_type`), for the warning E-REF-004 alone."""
        self.dc.check_keys(dst, as_tok)
        s = strip(src)
        if isinstance(s, LoanT):
            s = strip(s.inner)
        d = strip(dst)
        nc = self.newtype_conversion(s, d)
        if nc is not None:
            decl, rep, wrapping, proved = nc
            if not wrapping and decl.module != self.module:
                self.rec("E-NAM-004", f"representation of {decl.name} is not visible outside its declaring module {decl.module}",
                         "LANG-06-14", as_tok, {"name": decl.name, "candidates": []})
                return Unknown("private representation")
            rep_base = rep.base if isinstance(rep, Refined) else rep
            if wrapping and is_strlit(s) and self.dc.same_type(rep_base, STRING):
                self.eff.add("alloc", "proved", as_tok)  # X-17's literal-to-owned-String representation
            if self.is_bearing(rep):
                self.conversion_takes = True            # a newtype conversion takes its representation (6.14)
                opath, omk = operand if operand is not None else (None, None)
                if isinstance(src, LoanT) or (opath is not None and omk in (None, "alias", "editable")):
                    shown = opath or "the operand"
                    self.own_err("E-OWN-001", f"a newtype conversion takes ownership of its representation: write `move {shown}` or `copy {shown}`", as_tok, shown, "move or copy required", "LANG-07-01")
            result = d if wrapping else rep
            if self.dc.view_newtype(d if wrapping else s):
                path = operand[0] if operand is not None else None
                if path is not None:
                    self.carried.append(self.own.add_loan(path, "alias", None, self.depth, as_tok.line))
                origin = src.origin if isinstance(src, LoanT) else (root_of(path) if path else "value")
                result = LoanT(result, "alias", origin)
            fallible = wrapping and not proved
            if wrapping and proved and (as_tok.line, as_tok.col) in self.handled_as and not self.is_linear(rep):
                fallible = True                         # P0 (X-1402): a handled proved wrap stays the checked one
                self.proved_conversion(as_tok, s, d, "newtype")
            if fallible and self.is_linear(rep):
                self.obl_err("E-OBL-001", f"an unproved conversion to {d.show()} would discard its linear representation on failure: prove the refinement before wrapping", as_tok, f"{as_tok.line}:{as_tok.col}", "linear representation", "LANG-10-01")
            kind = "newtype_validate" if fallible else ("newtype_wrap" if wrapping else "newtype_unwrap")
            self.conversions[(as_tok.line, as_tok.col)] = {"kind": kind, "from": s.show(), "to": result.show(), "fallible": fallible}
            return Named("Outcome", (result,), failures=fx.conversion_failures(kind)) if fallible else result   # 6.13 (X-1401)
        if is_strlit(s):
            s = STRING_VIEW                               # a string literal is a `StringView from static` (6.6)
        if not known(s) or not known(d):
            return Unknown("conversion")
        source_name, target_name = diagnostic_types(s, d)
        pair = f"{source_name} to {target_name}"
        fallible: Optional[bool] = None
        kind = ""
        failure_kind = None             # the row whose failure set the result carries (6.13; X-1401); None is open
        selected_member = {}
        if isinstance(d, Refined):
            # a base type into a refinement of it is the spelled `validate` (6.3): fallible, `refinement.out_of_range`.
            # A refinement into a refinement whose range contains it is a subtype already, and converts nothing.
            s_base = s.base if isinstance(s, Refined) else s
            if isinstance(s_base, Named) and self.dc.same_type(s_base, d.base):
                if self.refinement_within(s, d):
                    # a declared refinement within the target converts nothing (E-TYP-181); one only the interval
                    # rules prove within is the checked conversion, which cannot fail, and the warning E-REF-004 (P0)
                    dec = s if declared is None else (strip(declared) if declared is not False else None)
                    if dec is not None and self.refinement_within(dec, d):
                        self.typ("E-TYP-181", f"`as {d.show()}` converts nothing: the operand already has type {s.show()} (6.3, 6.13)", as_tok, "a different type", s.show(), "as", "LANG-06-14")
                        return d
                    self.proved_conversion(as_tok, s, d, "refine")
                elif fine is not None and self.refinement_within(strip(fine), d):
                    self.proved_conversion(as_tok, strip(fine), d, "refine")   # the first cut proves it (X-1402)
                kind, fallible = "refine", True
            elif (d.kind == "range" and d.base.name in INT_TYPES and cv.base_of(s) in cv.TEXT
                  and self.dc.is_core_type(s) and self.dc.is_core_type(d)):
                kind, fallible = "parse_refined", True
        elif isinstance(s, Refined) and isinstance(d, Named) and self.dc.same_type(s.base, d):
            self.typ("E-TYP-181", f"`as {d.show()}` converts nothing: the operand already has type {s.show()} (6.3, 6.13)", as_tok, "a different type", s.show(), "as", "LANG-06-14")
            return d
        else:
            sname, dname = cv.base_of(s), cv.base_of(d)
            # the rows are keyed by the built-in types, not by their spellings: a user's class named `Int` is itself,
            # and converts by declaration alone (D-516)
            s_core = sname is not None and self.dc.is_core_type(s)
            d_core = dname is not None and self.dc.is_core_type(d)
            if sname is not None and dname is not None and (self.dc.same_type(s, d) or (s_core and d_core and cv.same_builtin(sname, dname))):
                self.typ("E-TYP-181", f"`as {d.show()}` converts nothing: the operand already has type {s.show()} (6.13)", as_tok, "a different type", s.show(), "as", "LANG-06-14")
                return d
            conv = cv.resolve(sname, dname) if s_core and d_core else None
            if conv is not None:
                kind, fallible = conv.kind, conv.fallible
                if conv.allocates or (conv.fallible and fx.lowering_allocates("failure_payload")):
                    self.eff.add("alloc", "proved", as_tok)      # a new String or Bytes (6.6)
            if fallible is None:
                m = self.member_conversion(s, d)
                if m == "two":
                    self.typ("E-TYP-182", f"two conversions are declared from {pair}: the source declares `convert to` and the target declares `convert from`: one conversion per pair (6.13)", as_tok, "one conversion", "two", "as", "LANG-06-15")
                    return Unknown("two conversions")
                if m is not None:
                    decl, cvm = m
                    kind, fallible = f"member:{cvm.sig.name}", cvm.fallible
                    if cvm.derived and decl.kind == "enum":
                        failure_kind = "parse_enum"         # text to a derived enum fails `conversion.parse` (6.13)
                    if not cvm.legacy and not cvm.derived:
                        at = tokens(cvm.node)[0]
                        selected_member = {"member_line": at.line, "member_column": at.col, "member_direction": cvm.direction}
                    text_copy = cvm.direction == "from" and cvm.owned and cvm.sig.params[0][1] == STRING and self.dc.is_core_type(s) and cv.base_of(s) == "StringView"
                    if text_copy:
                        self.eff.add("alloc", "proved", as_tok)
                        selected_member["text_copy"] = True
                    if cvm.owned and not text_copy:
                        self.conversion_takes = True    # a member written `owned` consumes its source (6.13, X-551)
                    if cvm.owned and not text_copy and operand is not None:
                        opath, omk = operand
                        # `editable` is refused for every conversion operand where the marker is read (7.5), so
                        # only a bare place and a loan marker reach here
                        if opath is not None and omk is None and self.is_bearing(s):
                            self.own_err("E-OWN-001", f"`as {d.show()}` consumes its source ({decl.name} declares it `owned`): write `move {opath} as {d.show()}` or `copy {opath} as {d.show()}`", as_tok, opath, "move or copy required", "LANG-07-01")
                        elif opath is not None and omk == "alias":
                            self.own_err("E-OWN-001", f"`as {d.show()}` consumes its source: `alias {opath}` is a loan; write `move {opath} as {d.show()}` or `copy {opath} as {d.show()}`", as_tok, opath, "wrong marker", "LANG-07-01")
                    if env is not None:
                        # the member's effects reach the use site, as a callee's reach its caller (11.3)
                        label = self.method_label(decl, cvm.sig.name)
                        self.import_call(self.callee_summary(decl, cvm.sig, label), as_tok, None, [], env, False, [])
        if fallible is None:
            hint = cv.rounding_hint(cv.base_of(s) or "", cv.base_of(d) or "") or self.newtype_text_hint(s, d)
            why = f": {hint}" if hint else ""
            self.typ("E-TYP-180", f"no conversion from {pair}{why} (6.13)", as_tok, f"a conversion from {pair}", "none", "as", "LANG-06-14")
            return Unknown("no conversion")
        if kind in ("refine", "parse_refined") and fx.lowering_allocates("failure_payload"):
            self.eff.add("alloc", "proved", as_tok)
        if kind == "refine" and self.loan_carrying(d):
            path = operand[0] if operand is not None else None
            if path is not None:
                self.carried.append(self.own.add_loan(path, "alias", None, self.depth, as_tok.line))
            origin = src.origin if isinstance(src, LoanT) else (root_of(path) if path else "value")
            d = LoanT(d, "alias", origin)
        self.conversions[(as_tok.line, as_tok.col)] = {"kind": kind, "from": s.show(), "to": d.show(), "fallible": fallible, **selected_member}
        if not kind.startswith("member:"):
            failure_kind = kind
        return Named("Outcome", (d,), failures=fx.conversion_failures(failure_kind)) if fallible else d

    def marker(self, node, env: Env) -> Type:
        kids = children(node)
        pl = find(node, "place")
        self.in_marker = True
        t = self.place_type(pl, env, as_value=len(kids) == 2)
        self.in_marker = False
        mk = tokens(kids[0])[0].text
        mtok = tokens(kids[0])[0]
        members = [k for k in children(pl) if name(k) == "memberName"]
        call_follows = len(kids) > 2 and isinstance(kids[2], Token) and kids[2].text == "(" and members
        # 5.6: a marker takes a place, optionally followed by a call on it; a function's name is not a place, so a
        # marker written on a call of a function (`alias first(alias xs)`) marks nothing: the call is written plain
        # and the markers sit on its arguments (D-382). The call is then checked as the plain call it is.
        rt = direct_tokens(pl)[0]
        dcl = self.table.get(rt.text)
        func_call = (len(kids) > 2 and isinstance(kids[2], Token) and kids[2].text == "(" and not members
                     and rt.text != "self" and env.lookup(rt.text) is None and dcl is not None and dcl.kind == "func")
        if func_call:
            self.own_err("E-OWN-001", f"`{mk} {rt.text}(…)`: a marker takes a place (5.6), and `{rt.text}` is a function, not a place: write `{rt.text}(…)` and put the markers on its arguments", mtok, rt.text, "marker on a call", "LANG-07-01")
        # the receiver of the call that follows is the place without the method's name, its elements included (D-2549)
        path = self.path_of_place(pl) if not call_follows else self.path_of_place(pl).rsplit(".", 1)[0]
        if not func_call:
            self.use_place(path, mtok, "copy" if mk == "copy" else mk, env)
        if mk == "copy":
            # `copy v` of a binding that holds a loan copies the value it lends, narrowed or not (7.5; D-341)
            declared = self.declared_type(pl, env) if not call_follows else Unknown()
            lent_decl = self.lent(declared)
            base = lent_decl if lent_decl is not None else strip(declared)
            if known(base) and self.dc.copy_allocates(base):
                self.eff.add("alloc", "proved", mtok)          # copy of a heap-owning value allocates (6.11)
            # `copy x` of a `T` needs `T implements Copyable` (6.10, X-513; D-352)
            if (known(base) or isinstance(base, TypeParam)) and not self.dc.is_copyable(base):
                self.copy_refused.add((mtok.line, mtok.col))
                fix = f": bound it, `where {base.name} implements Copyable` (6.10)" if isinstance(base, TypeParam) else ""
                self.own_err("E-OWN-002", f"`copy {path}`: {base.show()} is not Copyable (6.11){fix}", mtok, path, "copy of a non-copyable place", "LANG-07-08" if isinstance(base, Named) and not base.package and base.name in ("Shared", "Weak") else "LANG-07-01")
        if len(kids) > 2:
            self.receiver = (path, mk)               # the marker applies to the receiver of the call that follows (7.6)
        elif self.arg_mode is not None:
            mode = self.arg_mode
            ok = self.use_ok
            if mk == "move" or mk == "copy":
                if mode == "editable":
                    self.own_err("E-OWN-001", f"an `editable` parameter takes `editable {path}`, not `{mk}`", mtok, path, "wrong marker", "LANG-07-01"); ok = False
                elif mode == "loan":
                    self.own_err("E-OWN-001", f"a stored loan takes `alias {path}` or `editable {path}`, not `{mk}`", mtok, path, "wrong marker", "LANG-07-06"); ok = False
                if mk == "move" and ok:
                    self.reserve(path, "move", mtok)
            elif mk == "editable":
                if mode in ("owned",):
                    self.own_err("E-OWN-001", f"an `owned` parameter takes `move {path}` or `copy {path}`, not `editable`", mtok, path, "wrong marker", "LANG-07-01"); ok = False
                if ok:
                    self.reserve(path, "editable", mtok)
            else:
                if mode == "owned":
                    self.own_err("E-OWN-001", f"an `owned` parameter takes `move {path}` or `copy {path}`, not `alias`", mtok, path, "wrong marker", "LANG-07-01"); ok = False
                if ok:
                    self.reserve(path, "alias", mtok)
        else:
            self.pending = (path, mk, mtok)          # consumed by let / return / field initialiser / statement end
        # the call's receiver, narrowed where the marker stands, captured before the loan drops that fact (6.8)
        narrowed = None
        if mk == "editable":
            members = [k for k in children(pl) if name(k) == "memberName"]
            call_follows = len(kids) > 2 and isinstance(kids[2], Token) and kids[2].text == "(" and members
            saved, self.facts = self.facts, Facts()
            decl_t = self.place_prefix_type(pl, env, drop_last=bool(call_follows))
            self.facts = saved
            decl_t = strip(decl_t)
            loaned = self.path_of_place(pl) if not call_follows else self.path_of_place(pl).rsplit(".", 1)[0]
            if isinstance(decl_t, Refined) and decl_t.kind == "length":
                self.ref("E-REF-003", f"`{loaned}` has a length refinement and may not be loaned editable", tokens(kids[0])[0], "violated", decl_t.show(), "")
            if call_follows:
                narrowed = self.fact_type(loaned, decl_t)
            self.facts.invalidate(loaned)
        if len(kids) == 2:
            if mk in ("alias", "editable") and (known(t) or isinstance(t, TypeParam)) and not isinstance(t, LoanT):
                return LoanT(t, mk, direct_tokens(pl)[0].text)
            if mk == "copy" and (owned := self.lent(t)) is not None:
                return owned                         # a copy is owned, whatever the place holds (7.5; D-341)
            return t
        rest = kids[2:]
        if name(rest[0]) == "methodCall":
            t = self.method_call(t, rest[0], env)
            rest = rest[1:]
        elif isinstance(rest[0], Token) and rest[0].text == "(":
            al = next((k for k in kids if name(k) == "argList"), None)
            members = [k for k in children(pl) if name(k) == "memberName"]
            if members:                     # `editable p.m(...)`: the greedy place took the method name
                if narrowed is not None:
                    prefix_t = narrowed       # captured before `editable` invalidated the receiver (6.8)
                else:
                    prefix_t = self.place_prefix_type(pl, env, drop_last=True)
                    prefix_t = self.fact_type(path, prefix_t)   # a receiver narrowed where the marker stands keeps its narrowing (6.8)
                last = tokens(members[-1])[0]
                self.records[:] = [r for r in self.records if not (r["code"] == "E-NAM-001" and r["line"] == last.line and f"`{last.text}`" in r["message"])]
                t = self.method_call_named(prefix_t, last, al, env)
            elif isinstance(strip(t), FnT):
                ft = strip(t)
                if ft.kind == "fn mut" and mk != "editable":
                    self.own_err("E-OWN-001", f"a `fn mut` closure is called `editable {path}(…)`, not `{mk}`", mtok, path, "wrong call marker", "LANG-08-02")
                elif ft.kind == "fn once" and mk != "move":
                    self.own_err("E-OWN-001", f"a `fn once` closure is called `move {path}(…)`: it is consumed by the call", mtok, path, "wrong call marker", "LANG-08-02")
                elif ft.kind == "fn" and mk == "move":
                    pass
                for cp, cm in self.closures.get(root_of(path), {}).get("captures", []):
                    if cm == "editable":
                        self.facts.invalidate(cp)        # a reachable editable capture of a called closure (6.3)
                t = self.call_fn(ft, al, env, "closure", mtok, self.closures.get(root_of(path), {}).get("eff"))
            else:
                self.receiver = None
                if al is not None:
                    self.infer(al, env)
                if known(t):
                    # a marked call of a value that is no function is the plain call's E-TYP-040 (D-382)
                    s = strip(t)
                    self.typ("E-TYP-040", f"call of a value of type {s.show()}", rt, "a function type", s.show(), "call")
                t = Unknown("call")
            rest = [r for r in rest if name(r) == "postfix"]
        self.receiver = None
        self.marker_call_field(pl, mk, mtok, rest, env)
        fresh = True                                # what follows a marked call has the call's result as its receiver
        for pf in rest:
            if name(pf) == "postfix":
                self.temp_field_siblings(t, pf)
                self.receiver_span = [x for q in kids[:next(i for i, q in enumerate(kids) if q is pf)] for x in tokens(q)]
                t, fresh = self.temp_postfix(t, pf, env, fresh)
        return t

    def call_fn(self, ft: FnT, al, env: Env, where: str, tok: Optional[Token] = None, known_eff: Optional[Summary] = None) -> Type:
        sig = Sig(where, [(f"p{i}", p, ft.mode(i)) for i, p in enumerate(ft.params)], ft.ret, None, ft.modifiers, (), True, failures=ft.failures)
        self.call_decl, self.call_label = None, "closure"
        # A substituted null constant is absent on every path, including a hook's unreachable present arm.
        binding = env.lookup(self.coll_path) if self.coll_path is not None else None
        absent = binding is not None and binding.absent_callable
        if absent:
            known_eff = Summary()
        if ft.kind == "fn once":
            self.charge_drop(ft, tok or tokens(al)[0])
        # a callback parameter contributes what its type permits; a local closure its computed summary (11.3)
        callable_summary = known_eff if known_eff is not None else self.declared_summary(sig)
        if not absent and ft.deferred is not None:
            # Even an inferred-pure closure can call a function taking authority (D-1553).
            # Keep its transitive requirements when its callable type omits those parameters.
            authority = ft.deferred.poll
            callable_summary = futures.flat(callable_summary)
            callable_summary.imports(Summary(authorities=authority.authorities,
                                            authority_exclusions=authority.authority_exclusions,
                                            auth_paths=authority.auth_paths, needs_auth=authority.needs_auth))
            callable_summary = replace(callable_summary, cancels=ft.deferred.poll.cancels,
                                       cancel_params=set(ft.deferred.poll.cancel_params), cancel_guards=set(ft.deferred.poll.cancel_guards))
        self.summaries["closure"] = callable_summary
        return self.check_call(sig, al, env, {}, where, tok or (tokens(al)[0] if al is not None and tokens(al) else Token("PUNCT", "(", 1, 1)))

    def place_type(self, pl, env: Env, writing=False, as_value=False) -> Type:
        ts = direct_tokens(pl)
        path = self.path_of_place(pl)
        d = self.table.get(path) if env.lookup(ts[0].text) is None else None
        if as_value and d is not None and d.kind == "func" and d.sig is not None:
            self.entry_main_ref(d, ts[0])
            return self.function_value(d.sig, {}, d, ts[0])
        t = self.root_type(ts[0], env)
        rest = children(pl)[1:]
        first = rest[1] if len(rest) > 1 and name(rest[1]) == "memberName" else None
        dq = self.table.get(ts[0].text + "." + tokens(first)[0].text) if first is not None and ts[0].text in self.aliases and env.lookup(ts[0].text) is None else None
        if dq is not None and dq.kind == "const":
            # `copy boxes.h`: a module constant read through its module's alias is that constant (7.2, 9.3; X-1333)
            used = self.const_use_type(dq)
            if used is not None:
                self.route_group_value(used, ts[0], f"`{ts[0].text}.{tokens(first)[0].text}`")
            t = used if used is not None else Unknown("module member")
            rest = rest[2:]
        for k in rest:
            if writing and isinstance(k, Token) and k.text == "[":
                coll = strip(t)
                if isinstance(coll, Refined) and coll.kind == "length":
                    self.ref("E-REF-003", f"{coll.show()} may not be mutated through an index", k, "violated", coll.show(), "")
            if name(k) == "memberName":
                t = self.member_type(t, tokens(k)[0], as_value=as_value)
            elif isinstance(k, Token) and k.kind == "INT":
                s = strip(t)
                if not writing and not self.declaring:
                    self.check_read_index_place(s, k)
                if writing:
                    self.check_index_place(s, k)
                    if isinstance(s, Named) and not s.package and s.name in ("List", "Array", "FixedList") and s.args:
                        # the write is proved against the current count, as the read is (6.7; D-1674)
                        saved, self.coll_path = self.coll_path, self.path_of_place_prefix(pl, k)
                        try:
                            self.index_proof(s, s, literal_type(k), None, k, writing=True)
                        finally:
                            self.coll_path = saved
                t = s.args[0] if isinstance(s, Named) and not s.package and s.name in ("List", "Array", "FixedList") and s.args else Unknown("element")
            elif isinstance(k, Token) and k.kind == "LOWER":
                t = self.variable_index_place(pl, k, t, env)
        return self.fact_type(self.path_of_place(pl), t)

    def variable_index_place(self, pl, tok: Token, t: Type, env: Env) -> Type:
        """`ts[i]` in a place, which a marker takes (`alias ts[i]`, 7.2; D-2545, X-1380): the index, a binding's name, is
        read and proved as the index of a read `ts[i]` is, a lower bound of at least 0 and `i < ts.count()` in force
        (6.3), else E-REF-002; a `List`'s, an `Array`'s or a `FixedList`'s element is the place's type. Anything else
        has no element place."""
        s = strip(t)
        base = s.base if isinstance(s, Refined) else s
        element = isinstance(base, Named) and not base.package and base.name in ("List", "Array", "FixedList") and base.args
        if self.declaring:
            return base.args[0] if element else Unknown("element")
        kids = children(pl)
        at = next(n for n, k in enumerate(kids) if k is tok)
        bracket = kids[at - 1]
        if env.lookup(tok.text) is None:
            self.rec("E-NAM-001", f"`{tok.text}` is not declared: the index of a marked element is a binding's name or a literal", "LANG-04-03", tok, {"name": tok.text, "candidates": []})
            return base.args[0] if element else Unknown("element")
        self.use_place(tok.text, tok, "read", env)
        it = self.fact_type(tok.text, self.root_type(tok, env))
        if known(strip(it)) and int_bounds(strip(it)) is None:
            display_0, display_1 = diagnostic_types(it, Named("Int"))
            self.typ("E-TYP-040", f"index has type {display_0}, expected an integer", tok, display_1, display_0, "index")
        if element:
            saved = self.coll_path
            self.coll_path = self.path_of_place_prefix(pl, bracket)
            try:
                self.index_proof(s, base, it, None, bracket, index_path=tok.text)
            finally:
                self.coll_path = saved
            return base.args[0]
        if known(base):
            self.typ("E-TYP-040", f"`{spelled(tokens(pl))}`: only a List's, an Array's or a FixedList's element is a place at a variable index (7.2)", tok,
                     "a List, Array or FixedList", base.show(), "index")
        return Unknown("element")

    def compound_arith(self, op: Token, pl, e, target_t: Type, rt: Type, env: Env) -> Type:
        """`x op= e` is `x = x op e` (1.1, 6.4). In a `test` or `property` body its arithmetic is a checked region with an
        implied `or fail`, as the expanded form's is (14; X-1184, D-1665); elsewhere an operator refused for want of a
        region gets a correction to the expanded form with `or fail` (D-1627, D-1665)."""
        synth = Token("PUNCT", op.text[0], op.line, op.col)
        rt = self.literal_beside(e, rt, target_t)     # `x += 1` on an `Int8` is `x = x + 1` (6.4; D-2517)
        if self.test_body:
            self.regions.append({"ops": {(op.line, op.col)}, "checked": []})
            try:
                rt = self.newtype_arith(synth, target_t, rt, pl, e) or self.arith(synth, target_t, rt)
            finally:
                region = self.regions.pop()
            if region["checked"]:
                self.eff.add("fail", "proved", op)
                self.unwind_point(op, "or fail", env)
                if self.defer_depth:
                    self.def_err("E-DEF-001", "failing arithmetic inside a deferred block: there is no outcome to propagate to (12.1)", op, "or fail")
                self.implied_regions.add((op.line, op.col))
            return rt
        before, value_t = len(self.records), rt
        rt = self.newtype_arith(synth, target_t, rt, pl, e) or self.arith(synth, target_t, rt)
        # the expanded form's `or fail` stands only in a `try` function (10.1; D-1893)
        if len(self.records) > before and self.records[-1]["code"] in ("E-TYP-040", "E-REF-002") and "correction" not in self.records[-1] \
                and self.in_try and core_name(strip(target_t)) in ("Decimal",) + FAMILY_TYPES and core_name(strip(value_t)) == core_name(strip(target_t)):
            pts, ets = tokens(pl), tokens(e)
            if pts and ets and pts[0].line == ets[-1].line:
                place, value = spelled(pts), spelled(ets)
                if postfix_shape(e) is None:
                    value = f"({value})"
                self.records[-1]["correction"] = {"kind": "write the checked form", "edits": [{
                    "file": self.dc.file, "line": pts[0].line, "column": pts[0].col, "end_line": ets[-1].line,
                    "end_column": ets[-1].col + len(ets[-1].text), "replacement": f"{place} = {place} {synth.text} {value} or fail"}]}
        return rt

    def map_set_correction(self, pl, e, idx: Token, at: int, fixed: bool, coll: Named, value: Type):
        """The correction of `m[k] = v` on a map: `m.set(k, v)` (6.7; D-1675), when the map's index is the place's last
        step and the statement is on one line. A `FixedMap`'s `set` fails `collection.full`, so its call is handled: `or
        fail` in a `try` function, implied in a test body, and with no single edit elsewhere, no correction (D-1893).
        The key and the value must be ones `set` takes, the map's `K` and `V`, or `set` would be refused (D-2012)."""
        pts, ets = tokens(pl), tokens(e)
        if len(pts) < 4 or pts[-2] is not idx or not ets or pts[0].line != ets[-1].line:
            return
        if fixed and not (self.in_try or self.test_body):
            return
        if len(coll.args) < 2 or assignable(self.dc, literal_type(idx), coll.args[0])[0] is not True or assignable(self.dc, value, coll.args[1])[0] is not True:
            return
        handled = " or fail" if fixed and not self.test_body else ""
        replacement = f"{spelled(pts[:-3])}.set({idx.text}, {spelled(ets)}){handled}"
        self.records[at]["correction"] = {"kind": "write a map entry with set", "edits": [{
            "file": self.dc.file, "line": pts[0].line, "column": pts[0].col,
            "end_line": ets[-1].line, "end_column": ets[-1].col + len(ets[-1].text), "replacement": replacement}]}

    def check_read_index_place(self, coll: Type, tok: Token):
        """A marked place's literal index reads a `List`'s, an `Array`'s or a `FixedList`'s element, or a tuple's (7.2):
        `alias m[0]` on a map or any other value has no such place, E-TYP-040, a map's entry being read with `get(key)`
        (6.7; D-2551). fortis-types `check_read_index_place`."""
        base = coll.base if isinstance(coll, Refined) else coll
        if not known(base) or isinstance(base, (TypeParam, TupleT)):
            return
        if isinstance(base, Named) and not base.package and base.name in ("List", "Array", "FixedList"):
            return
        keyed = isinstance(base, Named) and not base.package and base.name in ("Map", "OrderedMap", "FixedMap")
        hint = "read its entry with `get(key)`" if keyed else "only a List's, an Array's or a FixedList's element is a place"
        self.typ("E-TYP-040", f"{base.show()} has no index place: {hint} (6.7, 7.2)", tok, "a List, Array or FixedList", base.show(), "index place", "LANG-06-01")

    def check_index_place(self, coll: Type, tok: Token):
        """An index place is an element of a `List`, `Array` or `FixedList` (6.7, 7.2): a write through an index into
        anything else, a map's entry, a set's member or a view's element included, is E-TYP-040, since no backend has
        such a place and a map's `set` is the operation that judges what it replaces (10.7; D-1674)."""
        base = coll.base if isinstance(coll, Refined) else coll
        if not known(base) or isinstance(base, TypeParam):
            return
        if isinstance(base, Named) and not base.package and base.name in ("List", "Array", "FixedList"):
            return
        shown = base.show()
        keyed = isinstance(base, Named) and not base.package and base.name in ("Map", "OrderedMap", "FixedMap")
        hint = "write its entry with `set(key, value)`" if keyed else "only a List, Array or FixedList element is assigned through an index"
        self.typ("E-TYP-040", f"{shown} has no index place: {hint} (6.7, 7.2)", tok, "a List, Array or FixedList", shown, "index place")
        if keyed:
            self.map_place_refused = (tok, len(self.records) - 1, base.name == "FixedMap", base)

    def route_group_value(self, t: Type, tok: Token, what: str) -> None:
        """E-TYP-040 for a route group read or built as a value outside a constant expression (Platform 4.1; D-3116): a
        group is registered when the program is compiled, named in an application head's `routes:` or in another group's
        `Routes.of`, and no backend holds one at run time, so a function that reads one stopped every backend. Once per
        place. fortis-types' `route_group_value`."""
        if self.const_depth or not http_kit.is_route_group(self, t):
            return
        if any(r["code"] == "E-TYP-040" and r["line"] == tok.line and r["column"] == tok.col and "route group" in r["message"] for r in self.records):
            return
        self.typ("E-TYP-040", f"{what} is a route group, which exists only where the program's routes are registered, when it is compiled: name it in an application head's `routes:` or in a constant's `Routes.of(…)`, never as a value (Platform 4.1)",
                 tok, "a value", "a route group", what.strip("`"), "PLAT-04-09")

    def root_type(self, tok: Token, env: Env) -> Type:
        if tok.text == "self":
            return self.self_type or Unknown("self")
        b = env.lookup(tok.text)
        if b is not None:
            return b.type
        d = self.table.get(tok.text)
        if d is not None and d.kind == "const":
            used = self.const_use_type(d)
            if used is not None:
                self.route_group_value(used, tok, f"`{tok.text}`")
                return used
        if d is not None and d.kind == "func" and d.sig is not None:
            self.entry_main_ref(d, tok)
            return self.function_value(d.sig, {}, d, tok)

        return Unknown("untyped binding")

    def function_value(self, sig: Sig, subst: Dict[str, Type], owner: Decl, tok: Token) -> Type:
        """A callable expression has one complete, monomorphic signature (LR 8.1)."""
        from checker import web_sessions
        if web_sessions.callable_value(self, owner, sig, tok):
            return Unknown("stored session-sensitive function")
        # a member of `fortis.security.testing` taken as a value is test code too, as its call is (LR 14; X-1417; D-3077)
        self.check_test_kit_call(owner, sig, tok)
        subst = dict(subst)
        parameters = set(sig.type_params) | set(owner.type_params)
        wanted = strip(self.storage_expected) if self.storage_expected is not None else None
        if isinstance(wanted, FnT) and parameters - set(subst):
            for (_, pt, _), actual in zip(sig.params, wanted.params):
                self.unify(pt, actual, subst)
            self.unify(sig.ret, wanted.ret, subst)
        before = len(self.records)
        self.check_storage_function(sig, subst, owner, tok)
        if any(r["code"] == "E-OWN-053" for r in self.records[before:]):
            return Unknown("stored function loan")
        # A function type stores its success result, as a lambda does. call_fn applies the modifiers once.
        # `coercion` marks where a parameter may name the function; its value is an ordinary function (8.5, X-1413)
        ft = FnT(tuple(self.subst(p[1], subst) for p in sig.params), self.subst(sig.ret, subst), "fn", tuple(m for m in sig.modifiers if m != "coercion"),
                 modes=tuple(p[2].lstrip(".") for p in sig.params), deferred=Deferred(Summary(), Summary()))
        missing = parameters - set(subst) or self.tparams_of(ft) - self.tparams_in_scope
        if missing or sig.where or getattr(owner, "where", ()):
            self.typ("E-TYP-040", f"`{tok.text}` has unresolved type parameters or `where` bounds: call it directly, or wrap the call in a lambda with typed parameters", tok,
                     "a complete function type", "a generic or constrained function value", tok.text)
            return Unknown("unsupported function value")
        self.linear_holders(sig, subst, tok.text, tok, owner)   # the value fixes its type arguments as a call does (D-1890, D-2010)
        label = self.function_label(owner) if owner.kind == "func" else self.method_label(owner, sig.name)
        summary = self.callee_summary(owner, sig, label)
        self.instantiate_terms(summary, subst, tok, execute=False)
        return replace(ft, failures=summary.failures, deferred=Deferred(futures.flat(summary), Summary(), True))

    def member_type(self, t: Type, mtok: Token, as_value: bool = False) -> Type:
        s = strip(t)
        if isinstance(s, Named) and not s.package and s.name == "Shared" and s.args:
            s = strip(s.args[0])                  # reading through a Shared is a read loan (X-85)
        if isinstance(s, TupleT):
            return Unknown("tuple member")
        if isinstance(s, RecordT):
            for k, ft in s.fields:
                if k == mtok.text:
                    return ft
            self.rec("E-NAM-001", f"record has no field `{mtok.text}`", "LANG-04-08", mtok, {"name": mtok.text, "candidates": [k for k, _ in s.fields]})
            return Unknown()
        d = self.decl_of(s)
        if d is None:
            if as_value and isinstance(s, (DynamicT, TypeParam)):
                self.typ("E-TYP-040", f"member `{mtok.text}` of {s.show()} has no value type: call it directly, or wrap the call in a lambda with the required captures", mtok,
                         "a complete value type", "an unresolved member value", mtok.text)
            return Unknown("member of unknown")
        m = mtok.text
        if m in d.fields:
            self.check_member(d, m, mtok, "field")
            return self.subst(d.fields[m][0], self.recv_subst(s, d))
        if m in d.methods or (as_value and self.receiver_mode(t, m) is not None):
            if as_value:
                # a method is called, never taken as a value (4.5: `value.field` or `value.method(...)`): a value would
                # skip its signature and its `where` bounds (D-171)
                self.typ("E-TYP-040", f"`{m}` is a method of {d.name}: it is called (`.{m}(…)`), never taken as a value; to pass it, wrap the call in a `fn` literal (4.5)",
                         mtok, f"a call of {d.name}.{m}", "a method value", m)
            return Unknown("method value")
        if d.kind in ("class", "enum") and m in d.constants:
            self.const_through_value(d, m, mtok)
        elif d.kind in ("class", "enum"):
            self.rec("E-NAM-001", f"{d.name} has no member `{m}`", "LANG-04-08", mtok, {"name": m, "candidates": sorted(d.fields) + sorted(d.methods)})
        return Unknown("member")

    def const_through_value(self, d: Decl, m: str, mtok: Token):
        """An associated constant belongs to its type, not to a value: `value.limit` is E-NAM-001 asking for `Box.limit`
        (4.5, 9.3; X-1318, D-2071). Before, it was Unknown and accepted anywhere, and the backends disagreed on it. The
        correction rewrites a receiver that is a name or a path of names, which evaluates nothing, and only where the
        type's own name reaches the declaration here. A constant not visible at the read is E-NAM-004, as `Type.name` there
        is, with no correction, since `Type.name` would not fix it (4.4; X-1335)."""
        if self.foreign(d) and not self.member_visible(d, m):
            self.check_member(d, m, mtok, "associated constant")
            return
        self.rec("E-NAM-001", f"`{m}` is an associated constant of {d.name}, read as `{d.name}.{m}`, never through a value (9.3)", "LANG-04-08", mtok,
                 {"name": m, "candidates": [f"{d.name}.{m}"]})
        here = self.table.get(d.name)
        first = self.name_path_start(mtok)
        # a mixin body is typed once for each class it is applied to, so its text names none of them (9.6)
        if first is not None and self.mixin_view is None and here is not None and (here.name, here.module) == (d.name, d.module):
            self.records[-1]["correction"] = {"kind": "read the constant through its type", "edits": [{
                "file": self.dc.file, "line": first.line, "column": first.col,
                "end_line": mtok.line, "end_column": mtok.col + len(mtok.text), "replacement": f"{d.name}.{m}"}]}

    def name_path_start(self, mtok: Token) -> Optional[Token]:
        """The first token of the receiver of the member `mtok` when that receiver is a path of names (`b`, `self`,
        `self.inner`) written on one line without spaces, which evaluates nothing; otherwise None (X-1318). The module's
        tokens are read with its interpolation holes' (fortis-types `name_path_start`)."""
        mtree = self.module_tree
        if mtree is None:
            return None
        if getattr(self, "_path_toks_tree", None) is not mtree:
            self._path_toks_tree = mtree
            self._path_toks = with_hole_tokens(tokens(mtree))
            self._path_index = {(t.line, t.col, t.text): i for i, t in enumerate(self._path_toks)}
        toks, i = self._path_toks, self._path_index.get((mtok.line, mtok.col, mtok.text))
        if i is None:
            return None
        first = None
        while i >= 2 and toks[i - 1].text == "." and toks[i - 1].line == toks[i].line and toks[i - 1].col + 1 == toks[i].col:
            name_tok = toks[i - 2]
            if not (name_tok.kind == "LOWER" or name_tok.text == "self") or name_tok.line != toks[i - 1].line or name_tok.col + len(name_tok.text) != toks[i - 1].col:
                return None
            first, i = name_tok, i - 2
        if first is None or (i >= 1 and toks[i - 1].text in (".", "?.", "move", "copy", "editable")):
            return None
        return first

    def unfixed_receiver(self, s: Type, mtok: Token, fresh: bool):
        """A member of a temporary whose type arguments nothing fixed is E-TYP-160 at the member (6.10; D-2051): the
        call that made it has no expected type, so its type, and the member's signature with it, is unknown, and the
        member's arguments, its failures and its result would go unjudged (`Wiper.make(1).wipe2(editable xs)`,
        `Outcome.failure(e).isFailure()`). A binding of such a value has its own record at its initialiser, so a
        member of the binding adds none. Annotating a binding of the value, or writing the type arguments, repairs it
        (fortis-types `unfixed_receiver`)."""
        if fresh and isinstance(s, Unknown) and s.why == "generic result":
            self.typ("E-TYP-160", f"`.{mtok.text}` of a value whose type arguments nothing fixed: bind the value with an annotated type, or write its type arguments (6.10)",
                     mtok, "an annotated binding", "uninferred type arguments", mtok.text, "LANG-06-11")

    def method_call(self, recv: Type, mc, env: Env) -> Type:
        optional = tokens(mc)[0].text == "?."
        mtok = tokens(find(mc, "memberName"))[0]
        if optional:
            s = strip(recv)
            if not isinstance(s, OptionalT):
                self.typ("E-TYP-040", f"`?.` on {s.show()}, which is not optional", mtok, "T?", s.show(), "?.", "LANG-06-08")
                return Unknown()
            recv = s.inner
        t = self.method_call_named(recv, mtok, find(mc, "argList"), env, optional)
        if not optional:
            t = self.length_result(recv, mtok, find(mc, "argList"), t)
        return OptionalT(t) if optional and known(t) and not isinstance(t, OptionalT) else t

    # R3 (6.3; X-1402): the prelude's length methods, by resolved declaration, and the types that declare them
    LENGTH_METHODS = {"count": ("List", "ListView", "Map", "Set", "OrderedMap", "FixedList", "FixedMap", "BytesView", "Array"),
                      "scalarCount": ("String", "StringView"), "byteCount": ("String", "StringView", "Bytes", "BytesView")}

    def length_result(self, recv: Type, mtok: Token, al, t: Type) -> Type:
        """R3 (6.3; X-1402): a length method `fortis.prelude` declares for a built-in collection, text or byte type,
        matched by resolved declaration and never by name, has the interval [0, LEN_MAX], LEN_MAX being `Int.MAX`, and
        `Array[T, N].count()` has [N, N], recorded for `fine_of`; the call's type stays its declared one (D-2610).
        fortisc's `length_result` gives the same."""
        if al is not None or not known(t) or not isinstance(strip(t), Named) or core_name(strip(t)) != "Int":
            return t
        s = concrete(strip(recv))
        forwarded = self.collection_representation(s)
        if forwarded is not None:
            s = forwarded[1]
        if isinstance(s, Refined):
            s = s.base
        m = mtok.text
        d = self.decl_of(s) if isinstance(s, Named) else None
        prelude = d is not None and d.module == "fortis.prelude" and d.name in self.LENGTH_METHODS.get(m, ())
        by_name = (iv.fault("len-by-name") and m == "count") or (iv.fault("scalars-bytes") and m in ("scalarCount", "byteCount"))
        if not prelude and not by_name:
            return t
        if prelude and d.name == "Array" and len(s.args) > 1:
            n = capacity_value(s.args[1])
            if n is not None:
                self.length_calls[(mtok.line, mtok.col)] = (n, n)
            return t
        hi = INT_TYPES["Int"][1]
        # the call keeps its declared type, as in v1.0: the interval proves what reads it (`fine_of`; D-2610)
        self.length_calls[(mtok.line, mtok.col)] = (1 if iv.fault("len-nonempty") else 0, hi - 1 if iv.fault("len-cap-low") else hi)
        if iv.fault("length-in-type"):
            return Refined(INT, *self.length_calls[(mtok.line, mtok.col)])   # the apparatus's fault: D-2610 again
        return t

    def optional_helper(self, s: OptionalT, mtok: Token, al, env: Env) -> Optional[Type]:
        """`maybe.map(f)` on a `T?` receiver (6.8, X-479): a call of the prelude's `Optional.map(value, f)` whose first
        argument is the receiver, so `T` is fixed by the receiver and the rest of the call is checked as written. The
        position is recorded for the interpreter, which cannot tell a present value from a plain one at run time."""
        d = self.dc.decl_by_module("Optional", "fortis.prelude")
        sig = d.methods.get(mtok.text) if d is not None else None
        if sig is None or sig.receiver is not None or not sig.params:
            return None
        self.conversions[(mtok.line, mtok.col)] = {"kind": "receiver_method", "type": "Optional"}
        self.receiver = None
        self.call_decl, self.call_label = d, self.method_label(d, mtok.text)
        rest = dataclasses.replace(sig, params=list(sig.params[1:]))
        # an optional loan (`(alias T from xs)?`) lends its value: the callback sees a `T`, as it does for a `T?`
        return self.check_call(rest, al, env, {"T": strip(s.inner)}, f"Optional.{mtok.text}", mtok)

    def method_call_named(self, recv: Type, mtok: Token, al, env: Env, optional=False) -> Type:
        # A marked receiver (`editable p.m(...)`) belongs to this call only: it is handed back on the path that
        # reaches check_call and dropped on every other exit, so it cannot attach to a later call (7.6; X-114).
        marked, self.receiver = self.receiver, None
        span, self.receiver_span = self.receiver_span, None              # the receiver expression's tokens (D-1595)
        fresh_recv, self.fresh_receiver = self.fresh_receiver, False    # the chain's own: not an argument's (D-937)
        s = concrete(strip(recv))
        forwarded = self.collection_representation(s)
        if forwarded is not None:
            s = forwarded[1]
        if isinstance(s, Refined):
            s = s.base
        if isinstance(s, Named) and not s.package and s.name == "Shared" and s.args and mtok.text not in ("retain", "downgrade"):
            s = strip(s.args[0])
        http_kit.shown_field(self, s, mtok, al)
        # a method call reads its receiver as T only where a null test, an `&&` conjunct or a diverging guard narrowed
        # the place (6.8); `||` and function calls do not narrow (6.3), so an unnarrowed T? receiver is rejected (D-51.6)
        if isinstance(s, OptionalT) and not isinstance(s.inner, Unknown):
            if mtok.text in OPTIONAL_HELPERS:
                helped = self.optional_helper(s, mtok, al, env)
                if helped is not None:
                    return helped
            self.typ("E-TYP-040", f"method `{mtok.text}` of an optional {s.show()}: narrow it with a null test, or match on it", mtok, s.inner.show(), s.show(), mtok.text, "LANG-06-08")
            self.infer(al, env) if al is not None else None
            return Unknown()
        # a `dynamic I` receiver's methods are I's (X-124: they were looked up after an early unknown return)
        d = self.dc.resolve_type(s.iface) if isinstance(s, DynamicT) else self.decl_of(s)
        if isinstance(s, TypeParam):
            for tp, bound in self.where_in_scope:
                bd = self.decl_of(bound)
                if tp == s.name:
                    found = self.effect_member(bd, mtok.text)
                    if found is not None:
                        d = found
                        break
        if d is None and isinstance(s, TypeParam):
            # a type parameter has the methods its in-scope bounds declare and no others: a call no bound proves would
            # be a dynamic lookup that fails for a type without the method (6.10, X-750; D-913)
            self.typ("E-TYP-040", f"method `{mtok.text}` on the type parameter {s.name}, which no bound in scope declares: add `where {s.name} implements I` for an interface I that declares `{mtok.text}` (6.10)",
                     mtok, f"a bound of {s.name} declaring `{mtok.text}`", s.name, mtok.text)
            self.infer(al, env) if al is not None else None
            return Unknown("method on an unbounded type parameter")
        if isinstance(s, RecordT):
            # a record has fields, not methods: `holder.work(args)` calls the field's value (X-790; D-932); a fresh
            # record is read for the call and destroyed with the statement (D-937)
            if marked is None and fresh_recv:
                self.charge_fresh(recv, mtok)
            # a record that is not a place is only read for the call and destroyed with the statement: a linear one is
            # lost, as a class method's linear temporary receiver is (10.1; v0.2.0-rc.3 A2)
            if marked is None and self.coll_path is None and self.is_linear(recv):
                self.obl_err("E-OBL-001", f"the linear receiver of `{mtok.text}` is only loaned for the call and dropped afterwards; bind it and consume it after the call", mtok, f"{mtok.line}:{mtok.col}", "temporary receiver")
            return self.record_field_call(s, mtok, al, env)
        if d is None or isinstance(s, Unknown):
            self.unfixed_receiver(s, mtok, fresh_recv)
            self.infer(al, env) if al is not None else None
            return Unknown("method on unknown")
        m = mtok.text
        if m == "count" and al is None and d.module == "fortis.prelude" and d.name == "Array" and isinstance(s, Named) and len(s.args) > 1:
            n = capacity_value(s.args[1])
            if n is not None:
                self.array_counts[(mtok.line, mtok.col)] = n
        if d.module == "fortis.host" and d.name == "Console" and m == "printed" and not self.in_test_code:
            self.typ("E-TYP-120", "`Console.printed()` outside a `test` or `property` body: it is test code (14)", mtok,
                     "a test or property body", self.current_label or "a function body", "printed", "LANG-14-04")
        sig = d.methods.get(m)
        if sig is None and d.kind == "mixin":
            sig = d.methods.get("requires:" + m)
        if sig is None:
            for mx in d.mixins:
                md = self.dc.resolve_type(mx)
                if md is not None and m in md.methods:
                    sig = md.methods[m]
            for iface in d.implements:
                idecl = self.dc.resolve_type(iface)
                if sig is None and idecl is not None and m in idecl.methods:
                    sig = idecl.methods[m]
            if sig is None and m == "to":
                self.infer(al, env) if al is not None else None
                if self.result_expected is not None and known(self.result_expected):
                    target = self.result_expected
                    result = self.convert_once(s, target, mtok, env)
                    self.conversions[(mtok.line, mtok.col)] = {"kind": "legacy_to", "to": target.show()}
                    return result
                return Unknown("to[T]")
            if sig is None and m == "toJson" and self.applies_json(d, "JsonSerialised"):
                # the JSON format's method (6.10, Platform 4.5): a class that applies `JsonSerialised` has it; it allocates
                if not self.dc.proves_interface(s, "Encodable"):
                    display_0, display_1 = diagnostic_types(s, Named("Encodable"))
                    self.typ("E-TYP-090", f"`toJson` needs {display_0} to be {display_1}", mtok, display_1, display_0, m, "LANG-06-10")
                if al is not None:
                    self.infer(al, env)
                self.eff.add("alloc", "proved", mtok)
                return STRING
            if sig is None and m in ("toText", "toBytes"):
                # the canonical pair (6.10): every Encodable type has them; both allocate
                if not self.dc.proves_interface(s, "Encodable") and not __import__("checker.models",fromlist=["codec_allowed"]).codec_allowed(self.dc,mtok,s):
                    display_0, display_1 = diagnostic_types(s, Named("Encodable"))
                    self.typ("E-TYP-090", f"`{m}` needs {display_0} to be {display_1}", mtok, display_1, display_0, m, "LANG-06-10")
                if al is not None:
                    self.infer(al, env)
                self.eff.add("alloc", "proved", mtok)
                return STRING if m == "toText" else Named("Bytes")
            if sig is None and m in ("equals", "compare", "hash", "display", "encode") and (self.dc.implements(s, "Equatable") or self.dc.implements(s, "Encodable") or self.dc.implements(s, "Displayable")):
                # a written `equals`, `hash`, `compare`, `display` or `encode` needs its interface, judged as `==`, `<`, a
                # hole and a key judge it: at the receiver's instantiation, and in a generic body by its `where` bounds. A
                # type that only displays or encodes has no `equals` (an `Instant` no `compare`), and a tuple or a record
                # satisfies no interface, through a type argument too (6.9, 6.10; X-916, D-1896, D-2982, D-2983, D-3063)
                iface = {"equals": "Equatable", "hash": "Hashable", "compare": "Comparable", "display": "Displayable", "encode": "Encodable"}[m]
                if self.bound_holds(s, Named(iface)) is False:
                    display_0, display_1 = diagnostic_types(s, Named(iface))
                    self.typ("E-TYP-040", f"`{m}` needs {display_1}; {display_0} does not implement it", mtok, display_1, display_0, m)
                    self.infer(al, env) if al is not None else None
                elif m in ("display", "encode") and not self.dc.proves_interface(s, iface):
                    # `display` and `encode` write the value's fields: a derived one is the interface's only where every
                    # field proves it, so `ShowBox[PasswordHash]` shows no hash (6.10; D-3066)
                    display_0, display_1 = diagnostic_types(s, Named(iface))
                    self.typ("E-TYP-090", f"`{m}` needs {display_0} to be {display_1}", mtok, display_1, display_0, m, "LANG-06-10")
                    self.infer(al, env) if al is not None else None
                else:
                    self.interface_argument(m, iface, s, al, env, mtok, f"{d.name}.{m}")
                return {"equals": BOOL, "compare": Named("Ordering")}.get(m, VOID)
        ext = None
        if sig is None and not (m == "cleanup" and d.has_cleanup) and m not in d.fields and not isinstance(s, (TypeParam, DynamicT)):
            # no member of the type has the name: an extension method in scope that the receiver reaches (9.9)
            ext = self.extension_for(recv, m)
            if ext is not None:
                sig = ext.sig
                d = ExtensionDecl(ext)
                self.extension_receiver(ext, recv, mtok, env)
        if sig is None:
            if m == "cleanup" and d.has_cleanup:
                self.typ("E-TYP-040", f"`cleanup` of {d.name} runs at destruction and cannot be called directly (9.4)", mtok, "destruction", "direct call", m)
            elif m in d.fields:
                self.typ("E-TYP-040", f"`{m}` is a field of {d.name}, not a method", mtok, "a method", "field", m)
            elif m in self.table.test_only_imports and not self.in_test_code:
                # a test-only module's extension method, in a build that leaves the module out (4.3, 9.9)
                path = self.table.test_only_imports[m]
                self.rec("E-TYP-120", f"test-only import `{m}` from {path} used outside a test or property body", "LANG-14-04", mtok,
                         {"expected_type": "a test or property body", "actual_type": "program code", "primary_span": m, "import": path})
            else:
                self.rec("E-NAM-001", f"{d.name} has no method `{m}`", "LANG-04-08", mtok, {"name": m, "candidates": sorted(d.methods)})
            self.infer(al, env) if al is not None else None
            return Unknown()
        if optional and (sig.receiver != "self" or "try" in sig.modifiers):
            self.typ("E-TYP-040", f"`?.{m}` requires a read, non-try method: test for null, then call with its receiver mode and handle its outcome", mtok, "a read, non-try method", sig.receiver or "associated function", m, "LANG-06-08")
            return Unknown()
        if forwarded is not None and ext is None and sig.receiver in ("editable self", "owned self"):
            nd, rep = forwarded
            if self.foreign(nd):
                self.rec("E-NAM-004", f"`{m}` of {nd.name} is visible only in its declaring module {nd.module}", "LANG-04-09", mtok, {"name": m, "candidates": []})
            if sig.receiver == "editable self" and isinstance(rep, Refined) and rep.kind == "length":
                self.ref("E-REF-003", f"{nd.name} represents {rep.show()}, which may not be loaned editable", mtok, "violated", rep.show(), "")
        if sig.receiver is None:
            self.typ("E-TYP-040", f"`{m}` is an associated function of {d.name}: call it as {d.name}.{m}(…)", mtok, f"{d.name}.{m}", "method call", m)
        if ext is None:
            self.check_member(d, m, mtok, "method")
        if isinstance(strip(recv), DynamicT) and "async" in sig.modifiers:
            self.eff.add("alloc", "proved", mtok)        # an async call through `dynamic` boxes its future (C.3; X-122)
        mm = self.recv_subst(s, d) if ext is None else {}  # an extension's target is concrete (9.9)
        if isinstance(s, TypeParam):
            mm["$effect_receiver"] = s
        rp = self.coll_path
        if marked is None and rp is None and sig.receiver in ("self", "editable self") and self.is_linear(recv):
            self.obl_err("E-OBL-001", f"the linear receiver of `{m}` is only loaned for the call and dropped afterwards; bind it and consume it after the call", mtok, f"{mtok.line}:{mtok.col}", "temporary receiver")
        if d.name == "Outcome" and d.module == "fortis.prelude" and sig.receiver is not None:
            # the value of an outcome is its success or its failure, so a run-time receiver does not say it is one
            self.conversions[(mtok.line, mtok.col)] = {"kind": "receiver_method", "type": "Outcome"}
        self.call_decl, self.call_label = d, self.method_label(d, m)
        # a launched method's `self`, as the call passes it: a `Shared` handle before its auto-dereference (pool_placement.py)
        self.pool_receivers[(mtok.line, mtok.col)] = strip(recv)
        # `clear()` on a list of linear elements would drop them (10.7); `consumeEach` and `pop` are the consuming ways
        if d.name == "List" and m == "clear" and library_decl(d):
            rt = strip(s)
            if isinstance(rt, Named) and rt.args and self.is_linear(rt.args[0]):
                self.obl_err("E-OBL-001", f"`clear()` on a List of {rt.args[0].show()} drops its linear elements (10.7): consume them (`consumeEach`, `pop`) instead", mtok, f"{mtok.line}:{mtok.col}", "elements")
        if d.name == "Scope" and library_decl(d) and m in ("launchParallel", "launchBlocking"):
            self.check_pool_launch(m, al, env, mtok)
        self.receiver = marked
        if self.receiver is None and rp is None and sig.receiver is not None and self.lends_from_self(sig) \
                and (self.temporary_receiver or (self.is_bearing(recv) and not isinstance(recv, LoanT) and not self.loan_carrying_or_cursor(recv))):
            self.temporary_borrows.append(mtok)
        if self.receiver is None and fresh_recv and sig.receiver in ("self", "editable self") and self.is_bearing(recv) and not isinstance(recv, LoanT):
            self.charge_drop(recv, mtok)         # a temporary receiver is destroyed with the statement (7.9, 11.3; D-393, D-937)
        if self.receiver is None and rp is not None and sig.receiver == "editable self":
            # reached only on a root `editable` could not be written on (X-345; D-303: whatever the receiver's type, a
            # trivial value or a read loan included): a `let` binding, a read parameter, capture or loan, a read `self`
            self.own_err("E-OWN-001", f"`{m}` takes `editable self`, and `{rp}` cannot change: declare it `let mut` or take it `editable`", mtok, rp, "editable receiver on an immutable root", "LANG-07-01")
        elif self.receiver is None and rp is not None and sig.receiver is not None and (
                self.is_bearing(recv) or "async" in sig.modifiers and sig.receiver != "owned self" and self.holds_loan(recv)):
            # A bound loan is not ownership-bearing, but an async call keeps its receiver loan (D-1572).
            if sig.receiver == "owned self":
                self.own_err("E-OWN-001", f"`{m}` takes `owned self`: write `move {rp}.{m}(…)`", mtok, rp, "move receiver marker required", "LANG-07-01")
            else:
                self.receiver = (rp, "alias")        # implicit read loan of the receiver for the call
        elif self.receiver is None and rp is None and sig.receiver == "editable self" and self.coll_element is not None \
                and not self.unmarked_editable_root(self.coll_element, env):
            # a list's element is a place (7.2): unmarked, an `editable self` call on it is `editable p.m(…)`, which a root
            # that cannot change refuses, whatever the element's type (X-345; D-303, D-2369)
            ep = self.coll_element
            shown = self.coll_element_text if "[*]" in ep and self.coll_element_text else ep.replace(".[", "[")
            self.own_err("E-OWN-001", f"`{m}` takes `editable self`, and `{shown}` cannot change: declare `{root_of(ep)}` `let mut` or take it `editable`",
                         mtok, shown if "[*]" in ep else ep, "editable receiver on an immutable root", "LANG-07-01")
        elif self.receiver is None and rp is None and sig.receiver == "owned self" and self.coll_element is not None and self.element_asks_marker(recv):
            # a list's element is a place the list keeps (7.2): `owned self` would consume it there, and `move` of it is a
            # partial move (E-OWN-040), so only a copy, or the element taken out of the list, gives the call its value (D-2369)
            ep = self.coll_element
            shown, lst = ep.replace(".[", "["), ep[:ep.index(".[")].replace(".[", "[")
            if "[*]" in ep and self.coll_element_text:
                shown = self.coll_element_text
            told = (f"copy it first (`let c = copy {shown}`, then `move c.{m}(…)`)" if self.dc.is_copyable(strip(recv))
                    else f"{strip(recv).show()} is not Copyable, so only taking the element out of the list (`pop`) gives a value of its own")
            self.own_err("E-OWN-001", f"`{m}` takes `owned self`: `{shown}` is an existing ownership-bearing place, kept by the list `{lst}`: {told}",
                         mtok, shown if "[*]" in ep else ep, "move receiver marker required", "LANG-07-01")
        if "async" in sig.modifiers and sig.receiver == "self" and self.is_bearing(recv) and (
                (self.receiver is None and rp is None) or (self.receiver is not None and self.receiver[1] == "copy")):
            self.carried_temps.append((mtok, self.call_depth + 1))   # a temporary receiver is lent to the future (12.3; D-31)
        elif self.receiver is not None and sig.receiver is not None:
            rmk = self.receiver[1]
            if sig.receiver == "editable self" and rmk != "editable":
                self.own_err("E-OWN-001", f"`{m}` takes `editable self`: the receiver needs `editable`, not `{rmk}`", mtok, self.receiver[0], "wrong receiver marker", "LANG-07-01")
            elif sig.receiver == "owned self" and rmk != "move":
                self.own_err("E-OWN-001", f"`{m}` takes `owned self`: the receiver needs `move`, not `{rmk}`", mtok, self.receiver[0], "wrong receiver marker", "LANG-07-01")
            elif sig.receiver == "self" and rmk == "move":
                self.own_err("E-OWN-001", f"`{m}` takes a read loan of self: `move` is not permitted on the receiver", mtok, self.receiver[0], "wrong receiver marker", "LANG-07-01")
        self.pending_owner_where = tuple(getattr(d, "where", ()) or ())
        if self.result_expected is not None:
            self.pending_call_expected = self.result_expected   # copied here, after every early return (8.4)
        if d.module == "fortis.prelude" and sig.params and (
                (d.name in ("Map", "OrderedMap", "FixedMap") and m in ("get", "containsKey", "remove") and mm.get("K") == STRING)
                or (d.name == "Set" and m in ("contains", "remove") and mm.get("T") == STRING)):
            # these only read their key: on a Map[String, V] or Set[String] the key is a StringView, so no copy makes
            # one (6.7, X-345; X-479 for `containsKey`, `remove` and the Set's)
            sig = dataclasses.replace(sig, params=[(sig.params[0][0], STRING_VIEW, sig.params[0][2])] + list(sig.params[1:]))
        logger = d.name == "Logger" and d.module == "fortis.http.server" and m in LOG_LEVELS and sig.receiver == "self"
        if logger and not self.log_arguments_shape(self.arg_nodes(al), mtok, f"Logger.{m}", env):
            self.receiver, self.pending_call_expected = None, None
            return VOID
        if sig.receiver == "owned self" and isinstance(recv, LoanT) and self.holds_loan(recv) and (self.receiver is None or self.receiver[1] == "move"):
            # a loan cannot give up the value it borrows: `owned self` would consume the owner's value through it, in
            # synchronous code as in async (7.6; D-1598, D-1842)
            shown = (self.receiver[0] if self.receiver is not None else rp) or "the receiver"
            self.own_err("E-OWN-001", f"`{m}` takes `owned self`, but `{shown}` is a loan of {strip(recv.inner).show()}, which cannot give up the value it borrows: copy it first (`let c = copy {shown}`, then `move c.{m}(…)`)",
                         mtok, shown, "loan into owned self", "LANG-07-01")
        elif "async" in sig.modifiers and sig.receiver is not None and self.holds_loan(recv):
            self.retain_receiver_loans(recv, rp, span, mtok)
        saved_optional = self.optional_arguments
        self.optional_arguments |= optional
        n_carried = len(self.carried)
        try:
            if logger:
                self.call_args_limit = 1             # the message is the method's argument; its fields follow (X-907)
            t = self.check_call(sig, al, env, mm, f"{d.name}.{m}", mtok)
        finally:
            self.optional_arguments = saved_optional
        if "async" in sig.modifiers and sig.receiver is not None and isinstance(t, Named) and t.deferred is not None:
            # Method lookup strips a `from` result's loan, but the future still holds that receiver (D-1539).
            t = replace(t, deferred=replace(t.deferred, pool_safe=t.deferred.pool_safe and self.pool_value(recv)))
        if d.name == "Scope" and library_decl(d):
            if m in ("launch", "launchBlocking"):
                self.launch_loans[(mtok.line, mtok.col)] = list(self.carried[n_carried:])   # what its task carries (X-956)
            elif m == "detach":
                self.check_detach(al, env, rp)       # after its argument is inferred: a launch written there (X-956)
        if logger:
            self.log_fields(self.arg_nodes(al)[1:], env)
        if d.module == "fortis.prelude" and d.name == "Outcome" and m == "map":
            t = replace(t, failures=failure_set(recv))
        if d.name == "Scope" and library_decl(d) and m in ("launch", "launchParallel") and al is not None:
            # a future launched directly owns its call's own temporaries (its arguments and receiver): they live as
            # long as the task; a nested future's are not the launched call's (12.3, X-251)
            ats = tokens(al)
            lo, hi = (ats[0].line, ats[0].col), (ats[-1].line, ats[-1].col)
            launched = self.call_depth + 2
            self.carried_temps = [c for c in self.carried_temps if not (c[1] == launched and lo <= (c[0].line, c[0].col) <= hi)]
        return t

    def place_prefix_type(self, pl, env: Env, drop_last: bool) -> Type:
        """The declared type of a marked place, without its last member when `drop_last` (the method a marked receiver
        calls, `editable us[0].fill(6)`): its fields, a tuple's elements and a list's elements at a literal or a variable
        index, which `place_type` proved where the marker stands (7.2, 7.5; D-2549)."""
        kids = children(pl)[1:]
        last = max((n for n, k in enumerate(kids) if name(k) == "memberName"), default=None) if drop_last else None
        t = self.root_type(direct_tokens(pl)[0], env)
        for n, k in enumerate(kids):
            if n == last:
                break
            if name(k) == "memberName":
                t = self.member_type(t, tokens(k)[0])
            elif isinstance(k, Token) and k.kind in ("INT", "LOWER"):
                st = strip(t)
                st = st.base if isinstance(st, Refined) else st
                if isinstance(st, TupleT) and k.kind == "INT":
                    t = st.items[int(k.text)] if int(k.text) < len(st.items) else Unknown("tuple field")
                elif isinstance(st, Named) and not st.package and st.name in ("List", "Array", "FixedList") and st.args:
                    t = st.args[0]
                else:
                    t = Unknown("element")
        return t

    def marker_call_field(self, pl, mk: str, mtok: Token, rest, env: Env):
        """`move make().a` marks the function name. A function is not a place, and neither is its result (7.2)."""
        if not any(self.field_postfix(pf) is not None for pf in rest):
            return
        root = direct_tokens(pl)[0].text
        if root == "self" or self.binding_kind(root, env) is not None:
            return
        path = self.path_of_place(pl)
        d = self.table.get(path) or self.table.get(root)
        if d is None or d.kind != "func":
            return
        self.own_err("E-OWN-001", f"`{mk} {root}` applies a marker to `{root}`, which is not a place; a call result is not a place either (7.2)", mtok, root, "marker on a non-place", "LANG-07-01")

    def field_postfix(self, pf):
        """The field a `.` or `?.` postfix projects, and the token that names it. None for a call or an index."""
        if name(pf) != "postfix":
            return None
        kids = children(pf)
        if not kids or not isinstance(kids[0], Token) or kids[0].text not in (".", "?.") or len(kids) < 2:
            return None
        second = kids[1]
        if name(second) == "memberName":
            tok = tokens(second)[0]
            return tok.text, tok
        if isinstance(second, Token) and second.kind == "INT":
            return second.text, second
        return None

    def aggregate_fields(self, recv: Type):
        """Fields of a class, a record or a tuple, in declaration order. A field type is substituted."""
        s = strip(recv)
        if isinstance(s, TupleT):
            return [(str(i), t) for i, t in enumerate(s.items)]
        if isinstance(s, RecordT):
            return list(s.fields)
        d = self.decl_of(s)
        if d is None or d.kind != "class":
            return []
        mm = self.recv_subst(s, d)
        return [(f, self.subst(ft, mm)) for f, (ft, _, _) in d.fields.items()]

    def temp_field_siblings(self, recv: Type, pf):
        """Projecting a field from a value that is not a place drops the other fields at the end of the
        statement (7.9). A linear one has no consumer (10.2). The projected field itself is the expression's
        result; a statement that drops that result is E-OBL-001."""
        got = self.field_postfix(pf)
        if got is None:
            return
        taken, tok = got
        # `?.` projects a field of the value inside the optional. One layer, as the member lookup does.
        base = strip(recv)
        if children(pf)[0].text == "?.":
            if not isinstance(base, OptionalT):
                return
            base = base.inner
        for fname, ft in self.aggregate_fields(base):
            if fname == taken or not self.is_linear(ft):
                continue
            self.obl_err("E-OBL-007", f"projecting `{taken}` from this temporary drops field `{fname}` ({ft.show()}), which is linear", tok, fname, fname, "LANG-10-02")

    def lent_member(self, recv: Type, r: Type) -> Type:
        """The type of a field read through a loan: a loan of the field, in the loan's mode and origin, since a field
        reached through a loan is lent too (7.9), where the receiver is a loan and the field bearing (D-356). A trivial
        field is its value."""
        if not isinstance(recv, LoanT) or not known(r):
            return r
        core = r.inner if isinstance(r, OptionalT) else r
        if isinstance(core, LoanT) or not self.is_bearing(core):
            return r
        lent = LoanT(core, recv.mode, recv.origin)
        return OptionalT(lent) if isinstance(r, OptionalT) else lent

    def temp_postfix(self, t: Type, pf, env: Env, fresh: bool, temporary=False, for_receiver=False) -> Tuple[Type, bool]:
        """One postfix applied to a value, and whether its result is fresh. A fresh value is one the statement owns: not
        a place, not a loan, not an element of a place. It is destroyed with the statement unless it is handed on, so
        its drop is charged where it is used up: a field projected from it takes that field and drops the rest, an
        index or a call of it drops it whole, and a method call charges a read or `editable` receiver
        (method_call_named; an `owned self` receiver is handed on). A call's owned result is fresh, a field of a
        fresh value is fresh, an element is not (7.9, 11.3; D-393, D-936, D-937)."""
        fresh = fresh and not isinstance(t, LoanT)
        got = self.field_postfix(pf)
        k = children(pf)
        index = name(pf) == "postfix" and bool(k) and isinstance(k[0], Token) and k[0].text == "["
        if fresh and got is not None:
            base = strip(t)
            if k[0].text == "?." and isinstance(base, OptionalT):
                base = base.inner
            self.charge_drop(base, got[1], skip=got[0])
        elif fresh and (index or (name(pf) == "postfix" and bool(k) and isinstance(k[0], Token) and k[0].text == "(")):
            self.charge_drop(t, k[0])
        saved, self.fresh_receiver = self.fresh_receiver, fresh
        try:
            r = self.apply_postfix(t, pf, env, temporary, for_receiver=for_receiver)
        finally:
            self.fresh_receiver = saved
        if isinstance(r, LoanT) or index:
            return r, False
        return r, fresh if got is not None else True

    def apply_postfix(self, t: Type, pf, env: Env, temporary=False, for_receiver=False) -> Type:
        saved, self.temporary_receiver = self.temporary_receiver, temporary
        result = self.apply_postfix_raw(t, pf, env, for_receiver)
        self.temporary_receiver = saved
        if not self.borrows_value(result):
            self.temporary_borrows = []
        return result

    def apply_postfix_raw(self, t: Type, pf, env: Env, for_receiver=False) -> Type:
        kids = children(pf)
        if name(pf) == "methodCall":
            return self.method_call(t, pf, env)
        if kids and name(kids[0]) == "methodCall":
            return self.method_call(t, kids[0], env)
        first = kids[0]
        if isinstance(first, Token) and first.text in (".", "?."):
            second = kids[1]
            if name(second) == "memberName":
                mt = tokens(second)[0]
                s = strip(t)
                if first.text == "?.":
                    if known(s) and not isinstance(s, OptionalT):
                        self.typ("E-TYP-040", f"`?.` on {s.show()}, which is not optional", mt, "T?", s.show(), "?.", "LANG-06-08")
                        return Unknown()
                    base = s.inner if isinstance(s, OptionalT) else s
                    self.unfixed_receiver(base, mt, self.fresh_receiver)
                    member = self.member_type(base, mt, as_value=True)
                    if for_receiver and self.coll_path is not None and not isinstance(base, LoanT):
                        base = LoanT(base, "alias", root_of(self.coll_path))
                        if self.is_bearing(member):
                            loan = self.own.add_loan(self.coll_path, "alias", None, self.depth, mt.line)
                            loan.nested = True
                            self.carried.append(loan)
                    r = self.lent_member(base, member)
                    return r if isinstance(r, OptionalT) or not known(r) else OptionalT(r)   # `a?.f` is T? even when f is itself T? (6.8)
                if isinstance(s, OptionalT):
                    self.typ("E-TYP-040", f"member `{mt.text}` of an optional {s.show()}: use `?.` or match on it", mt, s.inner.show(), s.show(), mt.text, "LANG-06-08")
                    return Unknown()
                self.unfixed_receiver(s, mt, self.fresh_receiver)
                return self.lent_member(t, self.member_type(s, mt, as_value=True))
            if isinstance(second, Token) and second.kind == "INT":
                s = strip(t)
                if isinstance(s, TupleT):
                    i = int(second.text)
                    if i < len(s.items):
                        return s.items[i]
                    self.typ("E-TYP-040", f"tuple {s.show()} has no field .{i}", second, f".0 to .{len(s.items) - 1}", f".{i}", f".{i}")
                    return Unknown()
                if known(s):
                    self.typ("E-TYP-040", f".{second.text} on {s.show()}, which is not a tuple", second, "a tuple", s.show(), f".{second.text}")
                return Unknown("tuple field")
        if isinstance(first, Token) and first.text == "(":
            return self.call_value(t, find(pf, "argList"), env, first)
        if isinstance(first, Token) and first.text == "[":
            e = find(pf, "expr")
            cp = self.coll_path                 # captured before the index expression is typed (it resets the chain state)
            it = self.infer(e, env)
            self.coll_path = cp
            coll_t = strip(t)
            s = coll_t.base if isinstance(coll_t, Refined) else coll_t
            if isinstance(s, Named) and not s.package and s.name in ("Map", "OrderedMap", "FixedMap") and len(s.args) >= 2:
                close = find_tokens_close(pf)
                # an optional is wanted where one is expected, or where the read is the whole left operand of `??`
                wanted = self.result_expected is not None and isinstance(strip(self.result_expected), OptionalT)
                wanted = wanted or (close is not None and self.chain_span is not None and self.chain_span == self.optional_left and self.chain_span[1] == (close.line, close.col))
                self.map_index_refused(s, first, e, close, wanted)
                return Unknown("index")
            if isinstance(s, Named) and not s.package and s.name == "VariantMap" and len(s.args) >= 2:
                # a VariantMap is read with `get(variant)` (6.9), not by an index: one record, not an integer index's too
                self.typ("E-TYP-040", f"{s.show()} is read with `get(variant)`, not by an index: `v[k]` is defined only on a List, ListView, Array or FixedList (6.7, 6.9)", first, "a List, ListView, Array or FixedList", s.show(), "index")
                return Unknown("index")
            if known(strip(it)) and int_bounds(strip(it)) is None:
                display_0, display_1 = diagnostic_types(it, Named("Int"))
                self.typ("E-TYP-040", f"index has type {display_0}, expected an integer", tokens(e)[0], display_1, display_0, "index")
            if isinstance(s, Named) and not s.package and s.name in ("List", "ListView", "Array", "FixedList") and s.args:
                self.index_proof(coll_t, s, it, e, first)
                if s.name != "ListView":
                    self.element_indexes.add((first.line, first.col))   # its element, at a literal index, is a place (7.2; D-2369)
                return s.args[0]
            if known(s):
                shown = "String" if is_strlit(s) else s.show()       # a literal's internal type is a String to the reader
                self.typ("E-TYP-040", f"indexing a value of type {shown}", first, "a List, ListView, Array or FixedList", shown, "index")
            return Unknown("index")
        return Unknown("postfix")

    def map_index_refused(self, s: Named, open_tok: Token, e, close_tok: Optional[Token], wanted: bool = False):
        """`m[k]` on a `Map`, `OrderedMap` or `FixedMap` is E-TYP-040: a map is read with `get(key)`, which lends the
        entry or gives null (6.7), and no backend indexes a map (D-1675). The correction writes `.get(k)`, only where an
        optional is wanted (expected, or the left operand of `??`), since elsewhere `get`'s `V?` is refused in turn and no single
        edit fixes it (D-1893)."""
        self.typ("E-TYP-040", f"{s.show()} is read with `get(key)`, not by an index: `m[k]` is defined only on a List, ListView, Array or FixedList (6.7)", open_tok, "a List, ListView, Array or FixedList", s.show(), "index")
        ts = tokens(e) if e is not None else []
        if ts and close_tok is not None and wanted and open_tok.line == close_tok.line == ts[0].line == ts[-1].line:
            self.records[-1]["correction"] = {"kind": "read a map entry with get", "edits": [{
                "file": self.dc.file, "line": open_tok.line, "column": open_tok.col,
                "end_line": close_tok.line, "end_column": close_tok.col + len(close_tok.text), "replacement": f".get({spelled(ts)})"}]}

    def record_field_call(self, s: RecordT, mtok: Token, al, env: Env) -> Type:
        """`holder.work(args)` on an anonymous record calls the value of its field `work` exactly as
        `(holder.work)(args)` does: the field's signature, effects, outcome and result (8.x, X-790; D-932). A record has
        no methods, so a member that is not a field is E-NAM-001 and a field that is not a function is not callable."""
        ft = self.member_type(s, mtok)
        saved = self.coll_path
        self.coll_path = f"{saved}.{mtok.text}" if saved is not None else None
        try:
            return self.call_value(ft, al, env, mtok)
        finally:
            self.coll_path = saved

    def call_value(self, t: Type, al, env: Env, first: Token) -> Type:
        """A call of a function value, `f(args)` or `(h.work)(args)`: its kind decides the marker the place needs."""
        s = strip(t)
        if isinstance(s, FnT):
            cp = self.coll_path
            if cp is not None and s.kind == "fn mut" and self.unmarked_editable_root(cp, env):
                # X-345: a `fn mut` held by a binding that shows it may change is called as `editable f(…)` (8.2)
                self.unmarked_editable(cp, first, env)
                info = self.closures.get(root_of(cp), {})
                for cap, cm in info.get("captures", []):
                    if cm == "editable":
                        self.facts.invalidate(cap)        # a reachable editable capture of a called closure (6.3)
                return self.call_fn(s, al, env, "closure", first, info.get("eff"))
            if cp is not None and s.kind == "fn mut":
                self.own_err("E-OWN-001", f"a `fn mut` closure is called `editable {cp}(…)`", first, cp, "editable call marker required", "LANG-08-02")
            elif cp is not None and s.kind == "fn once":
                self.own_err("E-OWN-001", f"a `fn once` closure is called `move {cp}(…)` and consumed", first, cp, "move call marker required", "LANG-08-02")
            return self.call_fn(s, al, env, "closure", first)
        if al is not None:
            self.infer(al, env)
        if known(s):
            self.typ("E-TYP-040", f"call of a value of type {s.show()}", first, "a function type", s.show(), "call")
        return Unknown("call")

    def index_proof(self, coll_t: Type, s: Named, it: Type, e, tok: Token, writing: bool = False, setting: bool = False, index_path: Optional[str] = None):
        """`list[i]` needs i >= 0 and i below the length (6.7): from the type, a `i < p.count()` fact, or Array[T, N].
        A write through an index place (`xs[0] = v`, whose index is a literal: 7.2) needs the same proof (D-1674);
        `e` is None for it. `Array.set`'s index needs it too (`setting`), since `set` replaces in place and cannot
        fail (D-1891). The index's interval is the first cut's (`fine_of`; X-1402)."""
        ii = self.fine_of(e, it) if e is not None else self.interval_of(it)
        ip = self.path_of_expr(e) if e is not None else index_path       # a marked place's index is a binding (D-2545)
        if ii is None:
            return
        cp = self.coll_path
        fixed = self.facts.ints.get(below_key(ip)) if ip is not None else None   # `i < N` from an Array's count (D-1891)
        if setting:
            upper = capacity_value(s.args[1]) if len(s.args) > 1 else None
            below = (upper is not None and (ii[1] < upper or (fixed is not None and fixed[1] <= upper))) or (ip is not None and cp is not None and self.facts.is_below(ip, cp))
            if ii[0] < 0 or not below:
                status = "violated" if ii[1] < 0 or (upper is not None and ii[0] >= upper) else "unproved"
                array = shown_place(cp) if cp else "array"
                self.ref("E-REF-002", f"the index of `{array}.set` has interval {self.show_iv(ii)}, not proved in [0, {upper if upper is not None else 'N'}): `Array.set` needs the proof an index needs (6.7); test `0 <= i && i < {array}.count()` first", tok, status, f"[0, {upper if upper is not None else 'N'})", self.show_iv(ii))
            return
        if ii[0] < 0:
            self.ref("E-REF-002", f"index interval {self.show_iv(ii)} is not proved non-negative; test `i >= 0` or use get/at", tok, "unproved" if ii[1] >= 0 else "violated", "[0, length)", self.show_iv(ii))
            return
        upper = None
        if not s.package and s.name == "Array" and len(s.args) > 1:
            upper = capacity_value(s.args[1])       # any integer spelling (6.2, 3.5): `Array[T, 0x10]` has 16
        maximum = upper
        if isinstance(coll_t, Refined) and coll_t.kind == "length":
            # Every value has at least lo elements; hi is only a maximum (LR 6.3).
            upper = coll_t.lo
            maximum = coll_t.hi
        if ip is not None and cp is not None and self.facts.is_below(ip, cp):
            return
        if ip is None and cp is not None and ii[0] == ii[1] and any(
                k.startswith("#") and cp in v and int(k[1:]) >= ii[0] for k, v in self.facts.below.items()):
            return                                  # a literal index below a literal one proved below the count (D-1674)
        if upper is not None:
            if ii[1] < upper or (fixed is not None and fixed[1] <= upper):
                return
            self.ref("E-REF-002", f"index interval {self.show_iv(ii)} is not below the length {upper}", tok, "violated" if maximum is not None and ii[0] >= maximum else "unproved", f"[0, {upper})", self.show_iv(ii))
            return
        if writing:
            shown = shown_place(cp) if cp else None
            call = f"{shown or 'list'}.set({ii[0] if ii[0] == ii[1] else 'i'}, value)"
            how = f"write `{call} or fail`, which fails `collection.index`" if self.in_try else \
                f"write `{call}`, which fails `collection.index`, and handle its outcome (`or recover`, `catch`, or `or fail` in a `try` function)"
            self.ref("E-REF-002", f"the index place is not proved below the length of {shown or 'the list'}: an index write needs the proof a read needs (6.7); {how}", tok, "unproved", "[0, length)", self.show_iv(ii))
            return
        self.ref("E-REF-002", f"index is not proved below the length: no `{ip or 'i'} < {cp or 'list'}.count()` fact is in force; use get/at or test the bound", tok, "unproved", "[0, length)", self.show_iv(ii))

    def postfix_chain(self, node, env: Env, expected) -> Type:
        saved_result, saved_span = self.result_expected, self.chain_span
        ts = tokens(node)
        self.chain_span = ((ts[0].line, ts[0].col), (ts[-1].line, ts[-1].col)) if ts else None
        try:
            return self.postfix_chain_at(node, env, expected)
        finally:
            self.result_expected, self.chain_span = saved_result, saved_span

    def postfix_chain_at(self, node, env: Env, expected) -> Type:
        kids = children(node)
        prim = kids[0]
        pk = children(prim)
        # module alias member: alias.member or alias.member(args)
        if len(pk) == 1 and isinstance(pk[0], Token) and pk[0].kind == "LOWER" and pk[0].text in self.aliases and env.lookup(pk[0].text) is None and len(kids) > 1:
            mn = find(kids[1], "memberName")
            if mn is not None:
                mtok = tokens(mn)[0]
                d = self.table.get(pk[0].text + "." + mtok.text)
                exported = sorted(k.split('.', 1)[1] for k, v in self.table.decls.items() if k.startswith(pk[0].text + '.') and v.exported)
                if d is not None and not d.exported and d.kind != "unknown" and not __import__("checker.models", fromlist=["intrinsic_allowed"]).intrinsic_allowed(self.dc.file, mtok, self.aliases[pk[0].text], mtok.text):
                    self.rec("E-NAM-004", f"{self.aliases[pk[0].text]} does not export `{mtok.text}`", "LANG-04-09", mtok, {"name": mtok.text, "candidates": exported})
                elif d is None and self.dc.lib.modules.get(self.aliases[pk[0].text]) is not None:
                    # a member the module does not declare (D-36), reported as the same name in a type position is
                    # (names.py); a module the corpus does not contain has no declarations to judge against
                    self.rec("E-NAM-001", f"{self.aliases[pk[0].text]} declares no {mtok.text}", "LANG-04-03", mtok, {"name": mtok.text, "candidates": exported})
                t: Type = Unknown("module member")
                al = find(kids[1], "argList")
                self.entry_main_ref(d, mtok)
                if d is not None and d.kind == "func" and d.sig is not None and name(kids[1]) == "postfix" and name(children(kids[1])[0]) == "methodCall":
                    # every call names its callee (D-37): an alias call never inherits an earlier call's
                    self.call_decl, self.call_label = d, self.function_label(d)
                    if len(kids) == 2:
                        self.pending_call_expected = expected   # the call is the chain's result
                    t = self.check_call(d.sig, al, env, {}, f"{pk[0].text}.{mtok.text}", mtok)
                elif d is not None and d.kind == "func" and d.sig is not None:
                    t = self.function_value(d.sig, {}, d, mtok)
                elif d is not None and d.kind == "const":
                    used = self.const_use_type(d)
                    if used is not None:
                        t = used
                elif al is not None:
                    self.infer(al, env)
                self.coll_path = None                   # a call's result is not a place (7.2): what follows has a temporary receiver
                if d is not None and d.kind == "const" and not (name(kids[1]) == "postfix" and name(children(kids[1])[0]) == "methodCall"):
                    self.coll_path = f"{pk[0].text}.{mtok.text}"    # a module constant is a place no code changes (7.2; X-1333)
                fresh = d is not None and d.kind == "func" and d.sig is not None and name(kids[1]) == "postfix" and name(children(kids[1])[0]) == "methodCall"
                for i, pf in enumerate(kids[2:]):
                    self.temp_field_siblings(t, pf)
                    self.receiver_span = [x for q in kids[:2 + i] for x in tokens(q)]
                    t, fresh = self.temp_postfix(t, pf, env, fresh)
                self.chain_fresh[id(node)] = fresh
                return t
        # a module function called directly
        if len(pk) == 1 and isinstance(pk[0], Token) and pk[0].kind == "LOWER" and env.lookup(pk[0].text) is None and len(kids) > 1:
            fd = self.table.get(pk[0].text)
            first_pf = children(kids[1])
            if fd is not None and fd.kind == "func" and fd.sig is not None and first_pf and isinstance(first_pf[0], Token) and first_pf[0].text == "(":
                self.entry_main_ref(fd, pk[0])
                self.call_decl, self.call_label = fd, self.function_label(fd)
                if len(kids) == 2:
                    self.pending_call_expected = expected   # the call is the chain's result
                t = self.check_call(fd.sig, find(kids[1], "argList"), env, {}, pk[0].text, pk[0])
                if len(kids) > 2:
                    t = self.unwrap_call(pk[0], t, env)        # a receiver in a test body (14)
                self.coll_path = None                           # a call's result is not a place (7.2)
                fresh = True
                for i, pf in enumerate(kids[2:]):
                    self.temp_field_siblings(t, pf)
                    self.receiver_span = [x for q in kids[:2 + i] for x in tokens(q)]
                    t, fresh = self.temp_postfix(t, pf, env, fresh)
                    ct = postfix_call_token(kids[1:], i + 1, prim)
                    if ct is not None and i + 3 < len(kids):
                        t = self.unwrap_call(ct, t, env)
                self.chain_fresh[id(node)] = fresh and not isinstance(t, LoanT)
                return t
        t = self.primary(prim, env, expected if len(kids) == 1 else None)
        if len(kids) > 1:
            self.hand_on(prim)                  # the postfix rules below account for the receiver (D-937; R28)
        self.note_row_use(prim, kids[1:], expected)
        path = self.path_of_expr(prim)
        temporary = self.temporary_value(prim, t)
        # a value the statement owns and destroys unless it hands it on: not a place, not a loan, not a type name
        fresh = path is None and not isinstance(t, LoanT) and not (len(pk) == 1 and isinstance(pk[0], Token) and pk[0].kind == "UPPER")
        member_toks: List[Token] = []
        pfs = kids[1:]
        # a read of the root through `?.`, an index or a call's result is a read of the root: a moved binding there is
        # E-OWN-020 as it is in a member path (7.4); a method call's receiver is checked below
        first_mc = bool(pfs) and (name(pfs[0]) == "methodCall" or (children(pfs[0]) and name(children(pfs[0])[0]) == "methodCall"))
        if path is not None and not self.in_marker and pfs and self.path_of_expr(node) is None and not first_mc:
            self.use_place(path, tokens(prim)[0], "read", env)
        if pfs and self.test_body:
            pt0 = call_name_token(("postfixExpr", [prim]))
            if pt0 is not None:
                t = self.unwrap_call(pt0, t, env)          # `Type.m(a).n()` in a test body (14)
        epath = path
        for i, pf in enumerate(pfs):
            if i > 0 and self.test_body:
                ct = postfix_call_token(pfs, i - 1, prim)
                if ct is not None:
                    t = self.unwrap_call(ct, t, env)       # the receiver of the next postfix, in a test body (14)
            # only the last call's result is the chain's result; an earlier `List.of` must not see it (8.4)
            self.result_expected = expected if i == len(pfs) - 1 else None
            self.coll_path = path
            is_mc = name(pf) == "methodCall" or (children(pf) and name(children(pf)[0]) == "methodCall")
            if path is not None and not self.in_marker and is_mc:
                mc = pf if name(pf) == "methodCall" else children(pf)[0]
                if self.receiver_mode(t, tokens(find(mc, "memberName"))[0].text) == "editable self" and self.unmarked_editable_root(path, env):
                    # X-345: the declaration shows the receiver is editable; checked as `editable p.m(…)` (7.5), whatever
                    # the receiver's type: a trivial value or a binding holding a loan takes the same exclusive loan (D-303)
                    saved_f, self.facts = self.facts, Facts()
                    decl_t = self.root_type(tokens(prim)[0], env)
                    for mt in member_toks:
                        if mt.kind == "INT":      # a tuple's element (D-1593)
                            st = strip(decl_t)
                            decl_t = st.items[int(mt.text)] if isinstance(st, TupleT) and int(mt.text) < len(st.items) else Unknown("tuple field")
                        else:
                            decl_t = self.member_type(decl_t, mt)
                    self.facts = saved_f
                    decl_t = strip(decl_t)
                    if isinstance(decl_t, Refined) and decl_t.kind == "length":
                        self.ref("E-REF-003", f"`{path}` has a length refinement and may not be loaned editable", tokens(prim)[0], "violated", decl_t.show(), "")
                    self.unmarked_editable(path, tokens(prim)[0], env)
                else:
                    self.use_place(path, tokens(prim)[0], "read", env)
            if path is None:
                self.temp_field_siblings(t, pf)
            for_receiver = any(name(q) == "methodCall" or children(q) and name(children(q)[0]) == "methodCall" for q in pfs[i + 1:])
            self.receiver_span = tokens(prim) + [x for q in pfs[:i] for x in tokens(q)]
            self.coll_element = epath if path is None and epath is not None and ".[" in epath else None
            self.coll_element_text = self.written_tokens(tokens(prim) + [x for q in pfs[:i] for x in tokens(q)]) if self.coll_element else None
            t, fresh = self.temp_postfix(t, pf, env, fresh and path is None, temporary, for_receiver=for_receiver)
            self.coll_element = None
            epath = self.element_step(epath, pf) if epath is not None else None
            temporary = self.is_bearing(t) and not self.borrows_value(t)
            k = children(pf)
            if path is not None and k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and name(k[1]) == "memberName":
                member_toks.append(tokens(k[1])[0])
                path = path + "." + tokens(k[1])[0].text
                if not is_mc:
                    t = self.fact_type(path, t)       # `d.p.read()` sees `d.p` as the null test narrowed it (6.8)
            elif path is not None and k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and isinstance(k[1], Token) and k[1].kind == "INT":
                member_toks.append(k[1])
                path = path + ".[" + k[1].text + "]"  # a tuple's element is a place (7.2; D-1593)
                if not is_mc:
                    t = self.fact_type(path, t)       # its value, when a fact gives it (6.3; D-2570)
            else:
                path = None
        self.coll_path = None
        self.chain_fresh[id(node)] = fresh and path is None and not isinstance(t, LoanT)
        full = self.path_of_expr(node)
        if full is not None and not self.in_marker:
            self.use_place(full, tokens(node)[0], "read", env)
        return t

    def block(self, node, token: Token, env: Env, expected) -> Type:
        """A fenced block (3.8): its installed binding checks and elaborates it, else `E-EMB-001`, whose correction
        imports the module that installs a known tag (conformance/tools/bindings.py; fortis-types `block`)."""
        import importlib
        tag = lexer_mod.scan_block(token.text, line=token.line, col=token.col).tag
        if tag not in getattr(self.dc, "block_bindings", frozenset()):
            self.rec("E-EMB-001", bindings.unbound_message(tag), "LANG-16-01", token, {"binding": tag, "context": f"{tag} block"})
            binding = bindings.BY_TAG.get(tag)
            if binding is not None:
                found = tree_mod.imports(self.module_tree) if self.module_tree is not None else []
                line = found[0]["token"].line if found else 1
                self.records[-1]["correction"] = {"kind": "import the binding's module", "edits": [{
                    "file": self.dc.file, "line": line, "column": 1, "end_line": line, "end_column": 1,
                    "replacement": f"import {binding.module} {{ {binding.anchor} }}\n"}]}
            return Unknown("unbound block")
        return importlib.import_module(bindings.BY_TAG[tag].checker).check_block(self, node, token, env, expected)

    def primary(self, node, env: Env, expected) -> Type:
        kids = children(node)
        first = kids[0]
        if isinstance(first, Token):
            if first.kind == "BLOCK":
                return self.block(node, first, env, expected)
            if first.text == "self":
                return self.self_type or Unknown("self")
            if first.kind == "LOWER":
                if first.text in self.aliases and env.lookup(first.text) is None:
                    # a module is not a value: its members are named as `alias.member`, where they are checked (4.5;
                    # D-36: a grouped or bound alias hid its members from that check)
                    self.rec("E-NAM-001", f"`{first.text}` names the module {self.aliases[first.text]}, which is not a value: name a member as `{first.text}.member`",
                             "LANG-04-03", first, {"name": first.text, "candidates": sorted(k.split('.', 1)[1] for k, v in self.table.decls.items() if k.startswith(first.text + '.') and v.exported)})
                    return Unknown("module")
                t = self.fact_type(first.text, self.root_type(first, env))
                if expected is not None and known(expected) and not self.has_free(expected) and isinstance(t, (TupleT, RecordT)):
                    t = self.with_part_facts(first.text, t)   # where a type is expected, its parts' values count (6.3; D-2570)
                return t
            if first.text == "null":
                return OptionalT(NEVER)
            if first.text == "present":
                inner_e = find(node, "expr")
                # The explicit constructor supplies one layer. Its payload receives
                # the remaining expected type, so null is absent at that layer (X-800).
                target = strip(expected) if expected is not None else None
                payload = target.inner if isinstance(target, OptionalT) else None
                inner = self.infer(inner_e, env, payload)
                self.hand_on(inner_e)                   # the optional holds the value (R28)
                if payload is not None:
                    self.expect(inner, payload, tokens(inner_e)[0], "present payload")
                if payload is not None and self.holds_loan(inner) and not self.holds_loan(payload):
                    pt = OptionalT(inner)               # a loan stays a loan: an owned payload is not met by erasing it (D-1840)
                else:
                    pt = OptionalT(self.with_closure(payload, inner) if payload is not None else inner)
                self.note_owned_part(node, pt, self.has_owned_part(inner_e))   # an optional holds nothing of its own (D-369)
                return pt
            if first.text == "fail":
                if self.defer_depth:
                    self.def_err("E-DEF-001", "`fail` inside a deferred block: a defer consumes its own failures (or recover, catch … recover, report) (12.1)", first, "fail")
                ft = self.infer(find(node, "expr"), env)
                self.hand_on(find(node, "expr"))        # the failure propagates (R28)
                fp = self.path_of_expr(find(node, "expr"))
                if fp is not None:
                    self.use_place(fp, first, "move", env)
                    self.own.move(fp)
                self.consume(fp)
                if not self.in_try:
                    self.rec("E-ERR-001", "`fail` outside a `try` function", "LANG-10-01", first, {"obligation_origin": f"{first.line}:{first.col}", "unconsumed_path": "fail"})
                    self.make_try()
                self.expect(ft, FAILURE, first, "failure")
                self.eff.fails_with(failure_set(ft), first)
                self.unwind_point(first, "fail", env)
                self.obs_exit("failure", first, f"the fail at line {first.line}")
                return NEVER
            if first.text == "(":
                return self.infer(find(node, "expr"), env, expected)
            return Unknown("primary token")
        n = name(first)
        if n == "literal":
            return self.infer(first, env, expected)
        if n == "typeRef":
            return self.type_primary(node, env, expected)
        if n in ("lambda", "matchExpr", "ifExpr", "tupleLit", "recordLit"):
            return self.infer(first, env, expected)
        return Unknown("primary")

    def qualify_variant(self, ed: Decl, vname: str) -> str:
        """The correction that names `ed`'s variant `vname` qualified: `write Enum.V` where the module reaches the enum
        by its name, `write alias.Enum.V` where only a module alias reaches it, and otherwise the import the qualified
        form needs first (D-928)."""
        bare = self.dc.table.decls.get(ed.name)
        if bare is not None and bare.kind == "enum" and bare.name == ed.name and bare.module == ed.module:
            return f"write `{ed.name}.{vname}`"
        alias = sorted(k for k, x in self.dc.table.decls.items() if k.endswith("." + ed.name) and x.kind == "enum" and x.name == ed.name and x.module == ed.module)
        if alias:
            return f"write `{alias[0]}.{vname}`"
        return f"import `{ed.name}` from {ed.module} and write `{ed.name}.{vname}`"

    def variant_owners(self, vname: str) -> List[str]:
        """The enums in scope that declare `vname` as a variant, reachable bare: the table's entries under their
        own name (the module's, braced imports', the prelude's). An alias import's enum sits under its
        `alias.name` key and does not make the bare name ambiguous (the resolver's `enum_variants` agrees)."""
        return sorted(dd.name for k, dd in self.dc.table.decls.items() if k == dd.name and dd.kind == "enum" and vname in dd.variants)

    def variant_constructor(self, d: Decl, vname: str, ret: Type, tok: Token) -> Type:
        """The constructor a variant name denotes where a function type is expected (LR 9.7): the payload fields
        are positional parameters and the result is that enum. `pure`, so it meets a `pure fn` position."""
        payload = d.variants.get(vname) or []
        mm = self.recv_subst(ret, d)
        ft = FnT(tuple(self.subst(ft, mm) for _, ft in payload), ret, "fn", ("pure",), deferred=Deferred(Summary(), Summary()))
        if set(d.type_params) - set(mm) or self.tparams_of(ft) - self.tparams_in_scope:
            self.typ("E-TYP-040", f"`{d.name}.{vname}` needs a complete expected function type, including the enum's type arguments: annotate it or wrap the call in a lambda", tok,
                     "a complete function type", "an unresolved variant constructor", vname)
            return Unknown("unresolved variant constructor")
        return ft

    def note_ctor_mismatch(self, have: Type, want: Type, tok: Token) -> None:
        """Explicit type arguments that are a different concrete instantiation from the expected result (LR 9.7)."""
        hs, ws = strip(have), strip(want)
        if not isinstance(hs, Named) or not isinstance(ws, Named) or (hs.name != ws.name or hs.package != ws.package or hs.origin != ws.origin) or len(hs.args) != len(ws.args) or not hs.args:
            return
        hk = tuple(self.nominal_key(a) for a in hs.args)
        wk = tuple(self.nominal_key(a) for a in ws.args)
        if None in hk or None in wk or hk == wk:
            return
        shown, wanted = diagnostic_types(hs, ws)
        self.typ("E-TYP-040", f"variant constructor has type {shown}, expected {wanted}: {shown} is not {wanted}", tok, wanted, shown, "variant constructor", "LANG-06-01")

    def nominal_key(self, t: Type):
        t = strip(t)
        if isinstance(t, Refined):
            t = t.base
        if isinstance(t, Named):
            args = tuple(self.nominal_key(a) for a in t.args)
            if None in args:
                return None
            return (t.name, args)
        return None

    def variant_ctor_result(self, d: Decl, tref: Type, es: FnT) -> Type:
        """The result of `Enum.Variant` where a function type is expected (LR 9.7). A reference that already carries
        type arguments keeps them. When the expected result is this enum, that result is used so its arguments flow
        (`Level.Low` where `fn() Level[Int]` is expected). Otherwise the enum itself, and the expected function is
        checked against this constructor. The result is `as_named`, so a core enum keeps its module: `money.Currency`
        is not this package's `Currency` (D-142)."""
        if isinstance(tref, Named) and (tref.args or not d.type_params):
            return d.as_named(tref.args)
        ret_d = self.decl_of(es.ret)
        if ret_d is not None and ret_d.kind == "enum" and ret_d.name == d.name and ret_d.type_identity == d.type_identity and ret_d.as_named().origin == d.as_named().origin:
            return es.ret
        if not d.type_params:
            return d.as_named()
        return d.as_named(tuple(TypeParam(p) for p in d.type_params))
    def tparam_call_err(self, tparam: str, member, tr_tok):
        """Language 1.0 (X-180): no associated call on a type parameter; it needs run-time type arguments."""
        what = f"{tparam}.{member.text}" if member is not None else tparam
        self.typ("E-TYP-170",
                 f"`{what}` is an associated call on the type parameter `{tparam}`, which Language 1.0 does not support "
                 f"(X-180); it comes with run-time type arguments in a later release. Take a value of `{tparam}`, or a "
                 f"function that makes one, as a parameter instead",
                 tr_tok, "an associated call on a concrete type", f"an associated call on type parameter {tparam}", what, "LANG-06-12")

    def const_tparams(self, ce, scope):
        """A constant expression of a generic declaration (a field default, a class constant, a parameter default) is
        not typed as a body is, so an associated call on a type parameter in it is found here, as `type_primary` finds
        one in a body (E-TYP-170, X-180)."""
        if ce is None or not scope:
            return
        for ct in find_all(ce, "constTerm"):
            kids = children(ct)
            if not kids or name(kids[0]) != "typeRef":
                continue
            called = any(isinstance(k, Token) and k.text == "(" for k in kids)
            member = None
            for k in kids[1:]:
                if name(k) == "memberName":
                    member = tokens(k)[0]
                elif isinstance(k, Token) and k.kind == "UPPER":
                    member = k
            first = direct_tokens(kids[0])[0]
            if first.kind == "UPPER" and first.text in scope and (member is not None or called):
                self.tparam_call_err(first.text, member, next(x for x in tokens(kids[0]) if x.kind == "UPPER"))

    def param_default_tparams(self, sig, scope):
        """Each parameter default of a signature, with the declaration's type parameters in scope (X-180)."""
        if sig is None or sig.node is None or not scope:
            return
        for p in find_all(sig.node, "param"):
            self.const_tparams(next((c for c in children(p) if name(c) == "constExpr"), None), scope)

    def decoder_unwritten(self, t, d, member: Token, tok: Token):
        """A decoder (`fromText`, `fromBytes`, `fromJson`) on a generic type written without its type arguments
        (`List.fromText(text)`): E-TYP-160, even where the expected type would fix them (6.10; D-1651, X-1314).
        fortis-types' `decoder_unwritten`."""
        form = f"{t.name}[{', '.join(d.type_params)}].{member.text}"
        self.typ("E-TYP-160", f"`{t.name}.{member.text}` leaves the type arguments of {t.name} unwritten: a decoder decodes the type it names, so write them all, `{form}` (6.10)",
                 tok, form, "unwritten type arguments", t.name, "LANG-06-11")

    def type_primary(self, node, env: Env, expected) -> Type:
        """typeRef [ "." (upperIdent | memberName) ] [ "(" argList ")" ]."""
        kids = children(node)
        tr = kids[0]
        al = find(node, "argList") if name(node) != "constTerm" else tree_mod.child(node, "constArgList")
        called = any(isinstance(k, Token) and k.text == "(" for k in kids)
        member = None
        for k in kids[1:]:
            if name(k) == "memberName":
                member = tokens(k)[0]
            elif isinstance(k, Token) and k.kind == "UPPER":
                member = k
        t = self.dc.type_of_ref(tr, receiver=True)
        self.dc.check_keys(t, tokens(tr)[0])
        self.check_stored_type(t, tokens(tr)[0])
        d = self.decl_of(t)
        rts = direct_tokens(tr)
        if rts[0].kind == "LOWER":
            # `alias.Type` names the declaration its module alias reaches (4.3), whatever a type of that name elsewhere is:
            # a core type and a single-file program's own type share the empty identity (D-140)
            dq = self.table.get(rts[0].text + "." + rts[2].text)
            if dq is not None and dq.kind != "unknown":
                d = dq
        tr_tok = next(x for x in tokens(tr) if x.kind == "UPPER")
        # a type parameter in scope: the body's `T` names it, whatever the table says and whatever arguments follow
        # (`T[Int].create()`); a qualified name (`mod.T`) starts with its module and is never one
        first = direct_tokens(tr)[0]
        tparam = t.name if isinstance(t, TypeParam) else (
            first.text if first.kind == "UPPER" and first.text in self.tparams_in_scope and first.text not in self.mixin_hidden else None)
        if tparam is not None and (member is not None or called):
            self.tparam_call_err(tparam, member, tr_tok)
            if al is not None:
                self.infer(al, env)
            return Unknown("associated call on a type parameter")
        # a bare variant where the expected type is that enum (9.7) whose name also reaches a declaration in scope is
        # ambiguous: the qualified form says which is meant, so a name never silently changes meaning (X-345). A type
        # parameter in scope is such a declaration: the body's `Blue` names it (D-922)
        shadow = ("type parameter", tparam) if tparam is not None else (d.kind, d.name) if d is not None else None
        if shadow is not None and member is None and isinstance(t, (Named, TypeParam)) and rts[0].kind == "UPPER" and expected is not None:
            es = strip(expected)
            ed = self.decl_of(es)
            if ed is not None and ed.kind == "enum" and t.name in ed.variants and not (tparam is None and d.kind == "enum" and d.name == ed.name):
                self.typ("E-TYP-040", f"`{t.name}` is ambiguous: the {shadow[0]} `{shadow[1]}` is in scope and {ed.name}, the expected type, declares `{t.name}` as a variant; {self.qualify_variant(ed, t.name)}",
                         tr_tok, f"{ed.name}.{t.name}", f"{shadow[0]} {shadow[1]}", t.name)
                if al is not None:
                    self.infer(al, env)
                return es
        if tparam is not None and member is None:
            # a type parameter names a type, never a value: `=> T`, `discard T`, `"${T}"` (6.10; D-958)
            self.typ("E-TYP-040", f"type parameter `{tparam}` is used as a value: a type parameter names a type, not a value (6.10)",
                     tr_tok, "a value", f"type parameter {tparam}", tparam)
            return Unknown("type parameter as a value")
        # a bare variant where the expected type is that enum (9.7)
        if d is None and member is None and isinstance(t, Named):
            es = strip(expected) if expected is not None else None
            ed = self.decl_of(es) if es is not None else None
            if ed is not None and ed.kind == "enum" and t.name in ed.variants:
                # the expected type names the enum by identity, imported or not; an import that binds it is used (D-905)
                self.bare_variant_uses[(tr_tok.line, tr_tok.col)] = (ed.module, ed.name)
                mm = self.variant_args(ed, t.name, al, env, tr_tok, es)
                if any(p not in self.tparams_in_scope for p in self.tparams_of(es)):
                    return self.subst(es, mm)
                return es
            # a variant name where a function type is expected denotes that enum's constructor (LR 9.7). The
            # result type picks the enum, as an expected enum picks the value form. One owner is unambiguous, so
            # the name denotes that enum's constructor and the expected function is checked against it. Several
            # owners otherwise stay ambiguous (D-253)
            if isinstance(es, FnT) and not called:
                ret_d = self.decl_of(es.ret)
                if ret_d is not None and ret_d.kind == "enum" and t.name in ret_d.variants:
                    self.bare_variant_uses[(tr_tok.line, tr_tok.col)] = (ret_d.module, ret_d.name)
                    return self.variant_constructor(ret_d, t.name, es.ret, tr_tok)
                owners = self.variant_owners(t.name)
                if len(owners) == 1:
                    only = self.table.get(owners[0])
                    if only is not None and only.kind == "enum" and t.name in only.variants:
                        self.bare_variant_uses[(tr_tok.line, tr_tok.col)] = (only.module, only.name)
                        own = only.as_named(tuple(TypeParam(p) for p in only.type_params))
                        return self.variant_constructor(only, t.name, own, tr_tok)
            owners = self.variant_owners(t.name)
            if owners and ed is not None and ed.kind == "enum":
                self.typ("E-TYP-040", f"`{t.name}` is not a variant of {ed.name}, the expected type", tr_tok,
                         ed.name, t.name, t.name)
                return Unknown("variant outside expected enum")
            if len(owners) > 1:
                # no expected type picks the enum and several in scope declare the name: the unprefixed form is
                # ambiguous (LR 9.7 lets it out only where the expected type is that enum, or the name is
                # unambiguous; D-253)
                listed = " and ".join(owners) if len(owners) == 2 else ", ".join(owners[:-1]) + " and " + owners[-1]
                forms = " or ".join(f"`{o}.{t.name}`" for o in owners)
                self.rec("E-NAM-001", f"`{t.name}` is ambiguous: {listed} declare it as a variant; write {forms}", "LANG-04-08", tr_tok,
                         {"name": t.name, "candidates": [f"{o}.{t.name}" for o in owners]})
            elif len(owners) == 1 and not self.unresolved_args and not isinstance(es, Unknown) and not isinstance(es.inner if isinstance(es, OptionalT) else es, FnT):
                # the bare form is read only where the expected type is the enum (9.7): with no such type the value has no
                # type, and no backend could build it (D-304, X-345). An unknown expected type is not a proof, and where a
                # function (or an optional one: an aspect's `fallback`) is expected the name is the variant's constructor.
                self.typ("E-TYP-040", f"`{t.name}` is a variant of {owners[0]}, but nothing here expects a {owners[0]}: the bare form is read only where the expected type is that enum; write `{owners[0]}.{t.name}`",
                         tr_tok, f"{owners[0]}.{t.name}", "a bare variant with no expected enum", t.name)
        if d is None:
            if al is not None:
                self.infer(al, env)
            return Unknown("type primary")
        json_decoder = member is not None and member.text == "fromJson" and called and self.applies_json(d, "JsonDeserialised")
        if member is not None and (member.text in ("fromText", "fromBytes") or json_decoder) and called:
            # the canonical decoders (6.10): associated on every Decodable type; fallible, allocating. `fromJson` is the
            # JSON format's decoder, which a class that applies `JsonDeserialised` has (6.10, Platform 4.5; X-903)
            # a decoder that leaves its type's arguments unwritten is E-TYP-160's (below): its fields are not proved here
            unwritten = isinstance(t, Named) and len(t.args) < len(d.type_params or ())
            decodable = self.dc.implements(t, "Decodable") if unwritten else self.dc.proves_interface(t, "Decodable")
            if not decodable and not __import__("checker.models",fromlist=["codec_allowed"]).codec_allowed(self.dc,member,t):
                display_0, display_1 = diagnostic_types(t, Named("Decodable"))
                self.typ("E-TYP-090", f"`{member.text}` needs {display_0} to be {display_1}", member, display_1, display_0, member.text, "LANG-06-10")
            elif isinstance(t, Named) and len(t.args) < len(d.type_params or ()):
                # decoding follows the written type, whose arguments every backend reads at run time: a decoder of a
                # generic type writes them all, as `T.fromText` names no type parameter (6.10, X-180; D-1651, X-1314);
                # each written argument is itself written whole (`List[List[Int]].fromText`; X-1319)
                self.decoder_unwritten(t, d, member, tr_tok)
            inp = STRING_VIEW if member.text in ("fromText", "fromJson") else Named("BytesView")
            sig = Sig(member.text, [("input", inp, "")], t, None, ("try",), (), True)
            self.call_decl, self.call_label = None, f"codec {member.text}"
            self.eff.add("alloc", "proved", member)
            self.pending_call_expected = expected
            return self.check_call(sig, al, env, {}, f"{t.show()}.{member.text}", member)
        if member is not None and d.kind == "type" and member.text == "validate":
            repr_t = d.alias.base if isinstance(d.alias, Refined) else d.alias
            args = self.arg_nodes(al)
            arg = self.arg_expr(args[0]) if args else None
            mk = find(arg, "markerExpr") if arg is not None else None
            transferred = self.path_of_expr(arg) is not None and mk is not None and tokens(mk)[0].text in ("move", "copy")
            copying = self.is_bearing(repr_t) and self.dc.is_copyable(repr_t) and not transferred
            mode = "owned" if self.is_bearing(repr_t) and not copying else ""
            if copying:
                self.eff.add("alloc", "proved", member)
                self.conversions[(member.line, member.col)] = {"kind": "legacy_validate_copy"}
            result = LoanT(d.as_named(), "alias", "value") if self.dc.view_newtype(d.as_named()) else d.as_named()
            sig = Sig("validate", [("value", repr_t, mode)], result, None, ("try",), (), True, failures=fx.conversion_failures("newtype_validate"))
            self.call_decl, self.call_label = d, f"validate {d.name}"       # every call names its callee (D-37, D-133)
            self.pending_call_expected = expected
            linear_check = self.is_linear(repr_t) and isinstance(d.alias, Refined)
            capture = linear_check and self.node_types is None
            if capture:
                self.node_types = {}
            result = self.check_call(sig, al, env, {}, f"{d.name}.validate", member)
            if self.dc.view_newtype(d.as_named()) and (path := self.path_of_expr(arg)) is not None:
                self.carried.append(self.own.add_loan(path, "alias", None, self.depth, member.line))
            if linear_check:
                source = self.node_types.get(id(arg), Unknown()) if self.node_types is not None else Unknown()
                conversion = self.newtype_conversion(source, d.as_named())
                if conversion is None or not conversion[3]:
                    self.obl_err("E-OBL-001", f"an unproved conversion to {d.name} would discard its linear representation on failure: prove the refinement before wrapping", member, f"{member.line}:{member.col}", "linear representation", "LANG-10-01")
            if capture:
                self.node_types = None
            return result
        if member is None:
            if called and d.name == "Void" and d.module == "fortis.prelude":
                self.typ("E-TYP-040", "Void has no constructor: use a block lambda `fn(n) { }` or a function returning nothing (4.5)", tr_tok, "a block lambda or a function returning nothing", "Void()", "Void", "LANG-06-01")
                return VOID
            if d.kind == "class" and called:
                if d.name == "Failure" and d.module == "fortis.prelude":
                    self.failure_constructed(node, al, tr_tok)
                return self.construct(d, t, al, env, tr_tok, expected, node)
            if d.kind == "type" and called:
                return self.construct_newtype(d, al, env, tr_tok, expected)
            if d.kind == "error" and called:
                payload = getattr(d, "payload", None) or {}
                if payload and fx.lowering_allocates("failure_payload"):
                    self.eff.add("alloc", "proved", tr_tok)
                seen_named = False
                for a in self.arg_nodes(al):
                    ats = tokens(a)
                    lbl = ats[0].text if len(ats) > 1 and ats[1].text == ":" else None
                    if lbl is None and seen_named and pun_name(a) is not None:
                        lbl = pun_name(a).text                    # `wanted` after a named argument is `wanted: wanted` (5.8, X-345)
                    seen_named = seen_named or lbl is not None
                    e = self.arg_expr(a)
                    want = payload.get(lbl) if lbl is not None else None
                    at = self.infer(e, env, expected=want) if e is not None else Unknown("arg")
                    if want is not None and known(at) and known(want):
                        self.expect(at, want, ats[0], f"payload field `{lbl}` of {d.name}")
                        self.loan_into_owned(at, want, ats[0], f"payload field `{lbl}` of {d.name}")
                    ft_ = want if want is not None else at
                    if known(strip(ft_)) and isinstance(base_type(ft_), Named) and base_type(ft_).name in ("String", "Bytes", "List", "Map", "Set"):
                        self.eff.add("alloc", "proved", ats[0])      # an unbounded payload allocates (10.3, noalloc try)
                return replace(FAILURE, failures=FailureSet(frozenset({d.as_named().interface_key()})))  # 10.3, X-805.
            if not called and d.name == "Void" and d.module == "fortis.prelude":
                return VOID
            if not called:
                # a type is not a value: there is no first-class type, so `let h = Host` names nothing a program can use
                # (4.5's qualified forms are `Type.associated` and `Enum.Variant`; D-141). `Void` alone is also its one value (6.2)
                self.typ("E-TYP-040", f"type `{d.name}` is used as a value: name a value, a constructor call, `{d.name}.associated(…)` or a variant", tr_tok,
                         "a value", f"type {d.name}", d.name)
            return Unknown("type value")
        m = member.text
        if isinstance(t, Refined) and m == "validate":
            # every refinement type has `validate(value: Base) Outcome[Refined]` (6.3)
            sig = Sig("validate", [("value", t.base, "owned" if not self.is_int(t.base) else "")], t, None, ("try",), (), True, failures=fx.conversion_failures("refine"))
            if called:
                if fx.lowering_allocates("failure_payload"):
                    self.eff.add("alloc", "proved", member)
                self.call_decl, self.call_label = None, f"validate {t.show()}"
                self.pending_call_expected = expected
                return self.check_call(sig, al, env, {}, f"{t.show()}.validate", member)
            return FnT((t.base,), Named("Outcome", (t,)), "fn", ("try",))
        if d.kind == "enum" and m in d.variants:
            # `Enum.Variant` where a function type is expected denotes the constructor (LR 9.7), as the bare name
            # does. Called, or where the expected type is not a function, it stays the enum value (D-54.5).
            if not called:
                es = strip(expected) if expected is not None else None
                if isinstance(es, FnT):
                    ret = self.variant_ctor_result(d, t, es)
                    # `Level[Int].High` is not `fn(Int) Level[String]`: explicit arguments that differ are a mismatch.
                    # Assignability leaves two concrete instantiations unknown, so the let would otherwise be accepted.
                    self.note_ctor_mismatch(ret, es.ret, member)
                    return self.variant_constructor(d, m, ret, member)
                if d.variants[m]:
                    self.typ("E-TYP-040", f"`{d.name}.{m}` needs an expected function type as a constructor value: annotate the binding, call it directly, or wrap the call in a lambda", member, "a function type", "a payload variant without arguments", m)
            mm = self.variant_args(d, m, al, env, member, t)
            result = t if isinstance(t, Named) and t.args else d.as_named(tuple(self.widened(mm.get(tp, TypeParam(tp))) for tp in d.type_params))
            if expected is not None and self.decl_of(strip(expected)) is d:
                self.unify(result, strip(expected), mm)
                result = self.subst(result, mm)
            self.dc.check_linear_instantiation(result, member)   # a constructor expression is judged where it is made, a temporary too (6.12; D-2010)
            return result
        if m == "from" and called and m not in d.methods:
            legacy = [c for c in self.dc.instantiated_conversions(d, t) if c.legacy]
            if len(legacy) == 1:
                sig = legacy[0].sig
                self.call_decl, self.call_label = d, self.method_label(d, sig.name)
                self.pending_call_expected = expected
                return self.check_call(sig, al, env, {}, f"{d.name}.from", member)
            if len(legacy) > 1:
                source_param = TypeParam("__FromSource")
                sig = Sig("legacy:from", [("source", source_param, "")], t, None, ("pure", "noalloc"), (), True, type_params=("__FromSource",))
                self.call_decl, self.call_label = None, "conversion argument"
                inferred = {}
                self.check_call(sig, al, env, inferred, f"{d.name}.from", member)
                source = strip(inferred.get("__FromSource", Unknown("conversion source")))
                if isinstance(source, LoanT):
                    source = strip(source.inner)
                if not any(self.dc.same_type(c.other, source) for c in legacy):
                    display_0, display_1 = diagnostic_types(source, t)
                    self.typ("E-TYP-180", f"no legacy From conversion from {display_0} to {display_1}", member, "a declared From pair", "none", "from", "LANG-06-14")
                    return Unknown("no legacy conversion")
                return self.convert_once(source, t, member, env)
        if m in d.methods:
            sig = d.methods[m]
            self.check_member(d, m, member, "associated function")
            if sig.receiver is not None:
                self.typ("E-TYP-040", f"`{m}` is a method of {d.name}: call it on a value", member, "a value receiver", f"{d.name}.{m}", m)
            mm: Dict[str, Type] = {"Self": d.as_named()}
            if isinstance(t, Refined) and m == "validate":
                if al is not None:
                    self.check_call(sig, al, env, mm, f"{t.show()}.validate", member)
                return Named("Outcome", (t,))
            family_refused = None
            if d.module == "fortis.prelude" and d.name in INT_TYPES and m in ("abs", "pow") and al is not None and called:
                # `Int.abs(u)` and `Int.pow(u, 2)` on a value of a type the operation's type does not contain are refused
                # as `Int.add`'s are, with the same correction (D-2516; Antigravity's review of 10 December)
                full = INT_TYPES[d.name]
                typed = [(x, self.infer(self.arg_expr(x), env)) for x in self.arg_nodes(al)[:1]]
                refused = [(x, t_) for x, t_ in typed if core_name(strip(t_)) in INT_TYPES and not self.fits(t_, full)]
                if refused:
                    family_refused = (len(self.records), refused)
            if iv.CHECKED_RESULT_INTERVAL and d.module == "fortis.prelude" and d.name in INT_TYPES and m in ("add", "sub", "mul", "div", "rem", "shiftLeft", "shiftRight") and al is not None and called:
                args = self.arg_nodes(al)
                # the interval of a call is the operation's on its operands in parameter order: a call that names an
                # argument binds it by name, so only the ordinary call check, which binds them, may judge it (Grok's
                # review of 10 December: `Int.div(b: 2, a: 8)` was proved as 2 / 8)
                named = any(len(x) > 1 and x[0].kind == "LOWER" and x[1].text == ":" for x in (direct_tokens(a) for a in args))
                if len(args) == 2:
                    a_t, b_t = self.infer(self.arg_expr(args[0]), env), self.infer(self.arg_expr(args[1]), env)
                    ai, bi = self.interval_of(a_t), self.interval_of(b_t)
                    full = INT_TYPES[d.name]
                    # an operation of `Int` or a sized type takes the values that fit its range, which widen as at any
                    # call (6.13): another type's go to the ordinary call check, which refuses them (X-1377), `Int`'s
                    # since 1.1 as well (D-2516)
                    if named:
                        ai = bi = None
                    if not (self.fits(a_t, full) and self.fits(b_t, full)):
                        ai = bi = None
                        family_refused = (len(self.records), [(x, t_) for x, t_ in zip(args, (a_t, b_t)) if core_name(strip(t_)) in INT_TYPES and not self.fits(t_, full)])
                    r = iv.arith({"add": "+", "sub": "-", "mul": "*", "div": "/", "rem": "%", "shiftLeft": "<<", "shiftRight": ">>"}[m], ai, bi) if ai is not None and bi is not None else None
                    if r is not None:
                        clipped = iv.meet(r, full)
                        if clipped is not None:
                            self.eff.imports(self.callee_summary(d, sig, self.method_label(d, m)), member, {"fail", "suspend"})
                            return Named("Outcome", (Refined(d.as_named(), clipped[0], clipped[1]),), failures=sig.failures)
            if d.type_params and isinstance(t, Named) and t.args:
                for p, a in zip(d.type_params, t.args):
                    mm[p] = a
            if self.is_host(d) and m == "capabilities":
                self.capabilities_use(member, called)
            if d.name == "Config" and d.kind == "class" and d.module == "fortis.config" and m == "load":
                mm["T"] = self.config_load_target(member, called)
            if called and http_kit.is_routes_of(d, m):
                group = http_kit.route_group(self, d, al, env, member)     # the kit's route group (Platform 4.1; v0.3 X-901)
                self.route_group_value(group, member, "`Routes.of(…)`")
                return group
            if not called:
                mm["Self"] = t
                return self.function_value(sig, mm, d, member)
            self.call_decl, self.call_label = d, self.method_label(d, m)
            self.pending_owner_where = tuple(getattr(d, "where", ()) or ())
            # the expected result of a generic associated call fills its type parameters before the arguments are
            # typed (LR 6.10). `List.of(Red)`, where the call is expected `List[Light]`, then sees `Red` as `Light`,
            # so 9.7's unprefixed form is the variant that type picks (D-253). A binding that still names an unsolved
            # type parameter (the caller's, not this body's) is dropped: the arguments infer it. `List.of` passed to
            # `Outcome.collect` is expected `List[Outcome[T]]` while T is collect's parameter. Several owners and no
            # expected result stay ambiguous.
            #
            # A binding to a function type is dropped as well, dynamic or not, with optional and loan wrappers peeled
            # (8.4). `List[fn(Int) Int]` would otherwise fix the element before either argument, so
            # `List.of(lamA, lamB)` would accept the second lambda; left unbound, the first lambda pins the parameter
            # and the second conflicts. `dynamic fn` is not installed here either. `seed_dynamic_fn` binds that one,
            # and it peels present-injection optionals this unification does not (`(List[dynamic fn]?)?`,
            # `List[(dynamic fn)?]`). An enum, or any other non-function expected type, still binds.
            if expected is not None:
                pat = self.subst(sig.ret, mm)
                # A bare result parameter is fixed by the arguments (see seed_expected_result).
                if not isinstance(strip(pat), TypeParam):
                    before = set(mm)
                    # present injection (6.8): an optional expected type fixes a result that is not optional (D-2011)
                    self.unify(pat, strip(expected) if isinstance(strip(pat), OptionalT) else self._peel_expected(expected), mm)
                    for k in list(mm):
                        if k in before:
                            continue
                        bound = mm[k]
                        while isinstance(bound, (OptionalT, LoanT)):
                            bound = bound.inner
                        if isinstance(bound, FnT) or any(p not in self.tparams_in_scope for p in self.tparams_of(mm[k])):
                            del mm[k]
            self.pending_call_expected = expected
            result = self.check_call(sig, al, env, mm, f"{d.name}.{m}", member)
            if family_refused is not None:
                self.family_argument_correction(d.name, *family_refused)
            return result
        if m == "default" and any(n == "Default" for n, _ in d.derives):
            # `derive Default` generates the associated `default()` from each field's initialiser (6.10, 9.2; D-170)
            self_t = t if isinstance(t, Named) else d.as_named()
            if not called:
                sig = Sig("default", [], self_t, None, ("pure",), (), True)
                return self.function_value(sig, self.recv_subst(t, d), d, member)
            if any(not self.dc.is_trivial(ft) for ft, _, _ in d.fields.values()):
                self.eff.add("alloc", "proved", member)          # a field that owns heap storage is created (C.3)
            self.call_decl, self.call_label = None, f"derived {d.name}.default"
            self.pending_call_expected = expected
            self.dc.check_linear_instantiation(self_t, member)   # a constructor expression (6.12; D-2010)
            return self.check_call(Sig("default", [], self_t, None, ("pure",), (), True), al, env, {}, f"{d.name}.default", member)
        if m in d.constants:
            # an associated constant is typed and visibility-checked as a module constant is (4.4, 9.3; X-1317, X-1318)
            self.check_member(d, m, member, "associated constant")
            return self.assoc_const_type(d, m) if d.kind in ("class", "enum") else d.constants[m]
        if d.kind == "enum":
            self.rec("E-NAM-001", f"{d.name} has no variant `{m}`", "LANG-04-08", member, {"name": m, "candidates": sorted(d.variants)})
        else:
            self.rec("E-NAM-001", f"{d.name} has no associated member `{m}`", "LANG-04-08", member, {"name": m, "candidates": sorted(k for k, s in d.methods.items() if s.receiver is None) + sorted(d.constants)})
        if al is not None:
            self.infer(al, env)
        return Unknown("associated")

    def variant_args(self, d: Decl, vname: str, al, env: Env, tok: Token, expected=None):
        payload = d.variants[vname]
        args = self.arg_nodes(al)
        if not payload and args:
            self.typ("E-TYP-130", f"variant {d.name}.{vname} has no payload", tok, "no arguments", f"{len(args)}", vname, "LANG-05-09")
        # a payload is passed as a read parameter is, but the variant owns it: a loan there needs `copy` (D-341)
        sig = Sig(vname, [(f, t, "payload") for f, t in payload], d.as_named(), None, (), (), True)
        if payload and al is not None:
            self.call_decl, self.call_label = d, f"variant {d.name}.{vname}"
            mm = {k: v for k, v in self.recv_subst(expected, d).items() if self.tparams_of(v) <= self.tparams_in_scope}
            self.check_call(sig, al, env, mm, f"{d.name}.{vname}", tok)
            return mm
        return {}

    def construct_newtype(self, d: Decl, al, env: Env, tok: Token, expected) -> Type:
        """`Name(x)` builds a newtype's value (6.9, X-511): checked as a call of `func Name(value: Representation) Name`, so
        `x` is a literal the checker proves in range, a value of the representation type, or a value whose interval the
        rules of 6.3 prove in range (E-REF-001 otherwise, E-TYP-040 for another type); the representation is taken
        `owned` where it is ownership-bearing (D-131, D-63, D-50.1)."""
        repr_t = d.alias
        if repr_t is None or not known(strip(repr_t)):
            if al is not None:
                self.infer(al, env)
            return d.as_named()
        base = repr_t.base if isinstance(repr_t, Refined) else repr_t
        args = self.arg_nodes(al)
        arg = self.arg_expr(args[0]) if args else None
        literal = [t for t in tokens(arg) if t.text not in ("(", ")")] if arg is not None else []
        if self.dc.same_type(base, STRING) and len(literal) == 1 and literal[0].kind in ("STR", "RAW"):
            self.eff.add("alloc", "proved", tok)  # D-521: the representation owns a String, even from a literal
        mode = "owned" if self.is_bearing(repr_t) else ""
        result = LoanT(d.as_named(), "alias", "value") if self.dc.view_newtype(d.as_named()) else d.as_named()
        sig = Sig(d.name, [("value", repr_t, mode)], result, None, ("pure",), (), True)
        self.call_decl, self.call_label = d, f"newtype {d.name}"       # every call names its callee (D-37, D-133)
        self.pending_call_expected = expected
        result = self.check_call(sig, al, env, {}, d.name, tok)
        if self.dc.view_newtype(d.as_named()) and (path := self.path_of_expr(arg)) is not None:
            self.carried.append(self.own.add_loan(path, "alias", None, self.depth, tok.line))
        return result

    def failure_constructed(self, node, al, tok: Token):
        """`Failure(…)` is E-TYP-040, as `Void()` is (10.3; D-2015): a failure is made only by an `error` declaration's
        constructor, which gives it its kind, its identity and its payload; no backend builds a bare one. Where the call
        is `Failure(code: "a.b")` on one line, the correction declares `error AB { code: "a.b" }` at the end of the
        module and writes `AB()`, when that name is free (fortis-types `failure_constructed`). Two calls on one line are
        two records, each with its own correction (D-2053), and the module declares each name once
        (`one_error_declaration`)."""
        record = self.dc.rec("E-TYP-040", "`Failure` has no constructor: a failure is made by an `error` declaration's constructor; declare `error Name { code: \"…\" }` and write `Name()` (10.3)",
                             "LANG-06-01", tok, {"expected_type": "an error declaration's constructor", "actual_type": "a bare Failure", "primary_span": "Failure"}, distinct=True)
        ts = [t for t in tokens(node) if t.kind != "NL"]
        args = [t for t in tokens(al) if t.kind != "NL"] if al is not None else []
        _, upper_uses, last = self.module_names()
        if len(args) != 3 or args[0].text != "code" or args[1].text != ":" or args[2].kind != "STR" or not ts or ts[0].line != ts[-1].line or last is None:
            return
        code = args[2].text[1:-1]
        if not re.fullmatch(r"[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+", code):
            return
        error = "".join(w[:1].upper() + w[1:] for w in re.split(r"[._]", code) if w)
        if error in upper_uses or self.table.get(error) is not None:
            return
        end = last.col + len(last.text)
        record["correction"] = {"kind": "declare an error", "edits": [
            {"file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[-1].line,
             "end_column": ts[-1].col + len(ts[-1].text), "replacement": f"{error}()"},
            {"file": self.dc.file, "line": last.line, "column": end, "end_line": last.line, "end_column": end,
             "replacement": f"\n\nerror {error} {{\n  code: \"{code}\"\n}}"}]}

    def one_error_declaration(self):
        """One `error` declaration per name per module (10.3; D-2053): where several `Failure(code: …)` records' corrections
        declare the same name, the first in the module declares it and the others only write `Name()`, so the corrections
        applied together declare it once; one whose code differs from that declaration's keeps no correction, as its
        `Name()` would make a failure of the other code (fortis-types `one_error_declaration`)."""
        declared: Dict[Tuple[str, str], str] = {}
        for r in sorted((r for r in self.records if (r.get("correction") or {}).get("kind") == "declare an error"), key=lambda r: (r["line"], r["column"])):
            edits = r["correction"]["edits"]
            if len(edits) != 2:
                continue
            key = (edits[0]["file"], edits[0]["replacement"])
            if key not in declared:
                declared[key] = edits[1]["replacement"]
            elif declared[key] == edits[1]["replacement"]:
                r["correction"] = {"kind": "use the declared error", "edits": [edits[0]]}
            else:
                del r["correction"]

    @staticmethod
    def zero_literal(d: Decl, expected) -> Optional[str]:
        """The literal that writes the zero of a core literal type where `expected` takes it (3.4-3.6; D-2961): `0` for an
        integer type, `0.0` for a `Float` (a `Float32` has no literal of its own), `0d`, `false`, `""` for a `StringView`.
        A literal alone has `Int`, `Float`, `Decimal`, `Bool`
        or `StringView`, so another type's zero is offered only where that type is expected, and a refinement's only when
        it holds 0 (`Int()` where `Int<1..10>` is expected has none; Grok's review of 10 December). fortis-types'
        `zero_literal`."""
        if not library_decl(d) or d.module != "fortis.prelude":       # the library's by identity, never by its spelling (D-3020)
            return None
        literal = "0" if d.name in INT_TYPES or d.name == "Byte" else {"Float": "0.0", "Decimal": "0d", "Bool": "false", "StringView": '""'}.get(d.name)
        if literal is None:
            return None
        e = strip(expected) if expected is not None else None
        e = strip(e.inner) if isinstance(e, OptionalT) else e
        if e is None or isinstance(e, (Unknown, TypeParam)):
            return literal if d.name in ("Int", "Float", "Decimal", "Bool", "StringView") else None
        if isinstance(e, Named):
            return literal if e.name == d.name and not e.package else None
        if isinstance(e, Refined) and isinstance(e.base, Named) and e.base.name == d.name and literal == "0":
            return literal if (e.lo is None or e.lo <= 0) and (e.hi is None or 0 <= e.hi) else None
        return None

    def factory_of(self, d: Decl, nargs: int):
        """(the associated function that makes a value of class `d` where its constructor is not callable, its
        signature, whether it takes `nargs` arguments) (9.2, 4.4; D-1182, D-2330, D-2961), or (None, None, False): the
        first exported associated function that returns `d`'s type and takes that many arguments (`Client.create`,
        `List.default` for none, `List.of` for some), else the first that returns it, else its one exported associated
        function (`Sqlite.open`, which gives the `Database` it opens). Only one that takes the arguments given is written
        by a correction; the record names any. A factory-only class of any module, the standard library's or a
        program's, is helped alike. fortis-types' `factory_of`."""
        exported = [(n, sg) for n, sg in d.methods.items() if sg.receiver is None and sg.exported]

        def takes(sg) -> bool:
            fixed = [p for p in sg.params if not p[2].startswith("...")]
            required = sum(1 for p in fixed if not self.has_default(sg, p[0]))
            return required <= nargs and (len(fixed) < len(sg.params) or nargs <= len(fixed))

        returns = [(n, sg) for n, sg in exported if isinstance(strip(sg.ret), Named) and strip(sg.ret).name == d.name]
        fit = [(n, sg) for n, sg in returns if takes(sg)]
        if fit:
            return fit[0][0], fit[0][1], True
        if returns:
            return returns[0][0], returns[0][1], False
        if len(exported) == 1:
            return exported[0][0], exported[0][1], takes(exported[0][1])
        return None, None, False

    def made_with(self, d: Decl, al, expected):
        """(the factory the record names, its signature, whether a correction may write it, the literal) for a
        construction of class `d` from `al` that is not callable: a core literal type's zero literal for a construction
        with no arguments where the expected type takes it, and no factory (`Int()` is `0`, never `Int.abs(…)`);
        otherwise its factory (`factory_of`). fortis-types' `made_with`."""
        nargs = len(self.arg_nodes(al))
        if d.module == "fortis.prelude" and (d.name in INT_TYPES or d.name in ("Byte", "Float", "Float32", "Decimal", "Bool", "StringView")):
            return None, None, False, self.zero_literal(d, expected) if nargs == 0 else None
        name, sig, fits = self.factory_of(d, nargs)
        return name, sig, fits, None

    def token_after(self, tok: Token) -> Optional[Token]:
        """The module's token after `tok`, line breaks aside, or None (a correction's look past the expression it
        rewrites). fortis-types' `token_after`."""
        mtree = self.module_tree
        if mtree is None:
            return None
        if getattr(self, "_after_tree", None) is not mtree:
            self._after_tree = mtree
            self._after_toks = [t for t in tokens(mtree) if t.kind not in ("NL", "EOF")]
            self._after_at = {(t.line, t.col): i for i, t in enumerate(self._after_toks)}
        i = self._after_at.get((tok.line, tok.col))
        return self._after_toks[i + 1] if i is not None and i + 1 < len(self._after_toks) else None

    def factory_correction(self, d: Decl, node, al, tok: Token, before: int, expected=None) -> None:
        """The correction of an `E-NAM-004` at a constructor that is not callable because of a field that is not visible:
        the class's factory (`made_with`) after its name and written type arguments, `Client.create(…)`,
        `List[Int].default()`, with the arguments as written and ` or fail` after a `try` factory's call where that may
        stand and the source has none (`Path.parse("a/b") or fail`), or a core literal type's zero literal in place of
        the whole construction (`Int()` is `0`). None is offered where the factory does not take the arguments given, a
        field is given by name, the construction takes a spread or it is continued (`Sqlite().open(…)`), or a `try`
        factory's outcome could not be handled there. fortis-types' `factory_correction`."""
        factory, sig, fits, literal = self.made_with(d, al, expected)
        if (literal is None and (factory is None or not fits)) or node is None or len(self.records) <= before:
            return
        ts = [t for t in tokens(node) if t.kind != "NL"]
        at = next((i for i, t in enumerate(ts) if t.line == tok.line and t.col == tok.col), None)
        if at is None:
            return
        # the class's type arguments, if written, stay with its name: the factory's call takes them
        # (`List[Int]()` is `List[Int].default()`)
        last = at
        if last + 1 < len(ts) and ts[last + 1].text == "[":
            depth = 0
            for i in range(last + 1, len(ts)):
                depth += {"[": 1, "]": -1}.get(ts[i].text, 0)
                if depth == 0:
                    last = i
                    break
        if last + 1 >= len(ts) or ts[last + 1].text != "(" or any(t.text == "..." for t in ts):
            return
        if any(len(x) > 1 and x[0].kind == "LOWER" and x[1].text == ":" for x in (direct_tokens(a) for a in self.arg_nodes(al))):
            return
        if self.chain_span is not None and self.chain_span[0] == (ts[0].line, ts[0].col) and self.chain_span[1] != (ts[-1].line, ts[-1].col):
            return
        close = ts[-1]
        if literal is not None:
            if close.line != tok.line:
                return
            self.records[before]["correction"] = {"kind": "write it as a literal", "edits": [{
                "file": self.dc.file, "line": tok.line, "column": tok.col, "end_line": tok.line, "end_column": close.col + len(close.text),
                "replacement": literal}]}
            return
        end = ts[last]
        if end.line != tok.line:
            return
        edits = [{"file": self.dc.file, "line": tok.line, "column": tok.col, "end_line": tok.line, "end_column": end.col + len(end.text),
                  "replacement": f"{spelled(ts[at:last + 1])}.{factory}"}]
        if sig is not None and "try" in sig.modifiers:
            following = self.token_after(close)
            if following is None or following.text != "or":
                if not self.or_fail_offered() or close.text != ")":
                    return
                stop = close.col + len(close.text)
                edits.append({"file": self.dc.file, "line": close.line, "column": stop, "end_line": close.line, "end_column": stop, "replacement": " or fail"})
        self.records[before]["correction"] = {"kind": "make it with its factory", "edits": edits}

    def construct(self, d: Decl, t: Type, al, env: Env, tok: Token, expected=None, node=None) -> Type:
        if self.dc.implements_core_authority(d):
            sources = self.dc.authority_sources(d)
            if self.dc.std_module_name(d.module) or d.module != self.module or not sources:
                self.eff_err("E-EFF-010", f"authority {d.name} has no source constructor here: use the runtime capability or its adapter's minting function (11.6)", tok,
                             "authority minting provenance", "io", self.current_label or d.name, "LANG-11-07")
            else:
                self.eff.add("io", "proved", tok)
                self.eff.needs_auth = True
                self.eff.auth_paths |= sources
        if d.type_params and not (isinstance(t, Named) and t.args) and expected is not None:
            # a generic class's constructor takes its type arguments from the written type, else from the expected type,
            # and each argument is checked against them (6.10, 9.2, X-513; D-66)
            es = strip(expected)
            es = es.inner if isinstance(es, OptionalT) else es
            # an expected type still holding a type parameter that is not in scope is an outer constructor's own,
            # not yet inferred: it fixes nothing, and the arguments decide (`Sorted2(inner: Queue2(items: [1, 2]))`; D-991)
            if isinstance(es, Named) and es.args and self.decl_of(es) is d and self.tparams_of(es) <= self.tparams_in_scope:
                t = es
        # a constructor that is not callable here is one finding, E-NAM-004: its arguments' shape and the fields it lacks
        # are not reported beside it (4.4, 9.2; D-2961)
        refused = False
        if self.foreign(d) and not bindings.privileged(tok, d.module, d.name):
            hidden = [f for f, (ft, exp, _) in d.fields.items() if not exp]
            if hidden:
                refused = True
                before = len(self.records)
                factory, _, _, literal = self.made_with(d, al, expected)
                made = f"; make one with `{d.name}.{factory}(…)`" if factory is not None else f"; write it as a literal, `{literal}`" if literal is not None else ""
                self.rec("E-NAM-004", f"constructor of {d.name} is not callable here: field{'s' if len(hidden) > 1 else ''} {', '.join('`' + h + '`' for h in hidden)} not exported ({d.name} is declared in {d.core_home or d.module}){made}",
                         "LANG-09-02", tok, {"name": d.name, "candidates": hidden})
                self.factory_correction(d, node, al, tok, before, expected)
        given: Dict[str, Token] = {}
        local_fields = {}
        local_proof = not d.has_cleanup
        n_hand = len(self.handing)
        has_callable = False
        mm = self.recv_subst(t, d) if isinstance(t, Named) and t.args else {"Self": t}
        infer_args = not (isinstance(t, Named) and t.args)
        for a in self.arg_nodes(al):
            ts = direct_tokens(a)
            e = self.arg_expr(a)
            if ts and ts[0].text == "...":
                local_proof = False
                pl = find(a, "place")
                if pl is not None:
                    self.use_place(self.path_of_place(pl), tokens(a)[0], "move" if ts[1].text == "move" else "copy", env)
                    if ts[1].text == "move":
                        self.own.move(self.path_of_place(pl))
                st = strip(self.place_type(pl, env)) if pl is not None else Unknown()
                if ts[1].text == "copy" and known(st) and not self.dc.is_trivial(st):
                    self.eff.add("alloc", "proved", tokens(a)[0])     # `...copy` of a heap-owning value deep-copies it (6.11; X-116)
                sd = self.decl_of(st)
                if isinstance(st, RecordT):
                    src_fields = dict(st.fields)
                    src_decl = None
                elif sd is not None:
                    # only the fields visible here are spread (9.2, 4.4): another module's private field is none of
                    # this module's to take (Antigravity's review of 10 December)
                    src_fields = {k: v[0] for k, v in sd.fields.items() if v[1] or not self.foreign(sd)}
                    src_decl = sd
                else:
                    src_fields = None
                    src_decl = None
                if src_fields is None:
                    return d.as_named()       # unknown source: nothing provable
                src_mm = self.recv_subst(st, src_decl) if src_decl is not None and isinstance(st, Named) else {}
                for f, ft in src_fields.items():
                    if f in d.fields:
                        if f in given:
                            if not refused:
                                self.typ("E-TYP-130", f"field `{f}` of {d.name} is given by the spread and explicitly", tokens(a)[0], "each field once", f, f, "LANG-09-02")
                        given[f] = tokens(a)[0]
                        declared = self.subst(d.fields[f][0], mm)
                        # a class field's declared type has no identity; the session pin is the lambda it holds (8.4)
                        value_ty = self._overlay_pins(src_decl, f, self.subst(ft, src_mm), "") if src_decl is not None else ft
                        judge = self.judged_now(d.fields[f][0], mm, declared)
                        if infer_args:
                            self.unify(d.fields[f][0], value_ty, mm)
                            if not judge:
                                declared, judge = self.rejudged(d.fields[f][0], mm)
                        if judge:
                            self.expect(value_ty, declared, tokens(a)[0], f"field `{f}`")
                        else:
                            self.charge_boxing(value_ty, declared, tokens(a)[0])     # D-1102
                            self.free_dynamic_checks(value_ty, declared, tokens(a)[0], f"field `{f}`")   # D-1135
                        self.note_field_closure(d, f, declared, value_ty, tokens(a)[0])
                    elif ts[1].text == "move" and self.is_linear(ft):
                        self.obl_err("E-OBL-007", f"`...move` drops field `{f}` ({ft.show()}), which is linear and has no counterpart in {d.name}", tokens(a)[0], f"{tokens(a)[0].line}:{tokens(a)[0].col}", f, "LANG-10-02")
                continue
            pun = pun_name(a)                                # `sku` is `sku: sku`: constructor arguments are named (9.2, X-345)
            if pun is not None:
                ts = [pun, Token("PUNCT", ":", pun.line, pun.col)]
                self.punned.add((pun.line, pun.col))
            if not (ts and ts[0].kind == "LOWER" and len(ts) > 1 and ts[1].text == ":"):
                if not refused:
                    self.typ("E-TYP-130", f"constructor arguments of {d.name} are named (field: value)", tokens(a)[0], "field: value", "positional", d.name, "LANG-09-02")
                self.infer(e, env)
                continue
            f = ts[0].text
            if f not in d.fields:
                why = f" (`{f}` stands for `{f}: {f}`)" if pun is not None else ""
                if not refused:
                    self.typ("E-TYP-130", f"{d.name} has no field `{f}`{why}", ts[0], ", ".join(d.fields), f, f, "LANG-09-02")
                self.infer(e, env)
                continue
            if f in given:
                if not refused:
                    self.typ("E-TYP-130", f"field `{f}` of {d.name} is given twice", ts[0], "each field once", f, f, "LANG-09-02")
            given[f] = ts[0]
            ft = self.subst(d.fields[f][0], mm)
            fmode = "loan" if isinstance(ft, LoanT) else "owned"       # a stored loan takes alias/editable (7.7); a field takes ownership (9.2)
            self.arg_mode = fmode
            et = self.infer(e, env, expected=self.expected_of(d.fields[f][0], mm))
            self.arg_mode = None
            judge = self.judged_now(d.fields[f][0], mm, ft)
            if infer_args:
                self.unify(d.fields[f][0], et, mm)
                if not judge:
                    ft, judge = self.rejudged(d.fields[f][0], mm)
            self.check_arg_marker(e, f, fmode, et, tokens(e)[0], env)
            if judge:
                self.expect_value(self.fine_type(e, et), ft, e, f"field `{f}`")
            else:
                self.charge_boxing(et, ft, tokens(e)[0])        # D-1102
                self.free_dynamic_checks(et, ft, tokens(e)[0], f"field `{f}`")   # D-1135
            self.note_field_closure(d, f, ft, et, tokens(e)[0])
            declared = self.subst(d.fields[f][0], mm)
            if isinstance(strip(et), FnT):
                has_callable = True
                literal = find(e, "lambda")
                info = self.closure_info.get(id(literal)) if literal is not None else None
                fn_token = next((t for t in direct_tokens(literal) if t.text == "fn"), None) if literal is not None else None
                identity = f"{self.module}:{fn_token.line}:{fn_token.col}" if fn_token is not None else ""
                safe = not strip(et).dynamic and not (isinstance(strip(declared), FnT) and strip(declared).dynamic) and strip(et).identity == identity and info is not None and not info['captures']
                local_proof = local_proof and safe
                local_fields[f] = et if safe else declared
            else:
                local_fields[f] = declared
        self.hand_over(n_hand)                          # the value takes its fields (D-881)
        missing = [f for f, (ft, _, has_default) in d.fields.items() if f not in given and not has_default]
        if missing and not refused:
            self.typ("E-TYP-050", f"constructor of {d.name} lacks field{'s' if len(missing) > 1 else ''} {', '.join('`' + f + '`' for f in missing)}", tok, ", ".join(missing), "absent", d.name, "LANG-09-02")
        self.activate(tok, d.lifetime is not None, env)   # the constructor takes ownership of every argument (9.2); a lifetime class keeps the loans it stores (7.7)
        result = t if isinstance(t, Named) and t.args else d.as_named(tuple(self.widened(mm.get(tp, TypeParam(tp))) for tp in d.type_params))
        if local_proof and has_callable and len(local_fields) == len(d.fields):
            saved, self.eff = self.eff, Summary()
            for ft in local_fields.values(): self.charge_drop(ft, tok)
            destruction, self.eff = self.eff, saved
            result = dataclasses.replace(result, deferred=Deferred(Summary(), destruction))
        self.check_interface_terms(d, result, tok)
        self.dc.check_linear_instantiation(result, tok)   # a constructor expression is judged where it is made, a temporary too (6.12; D-2010)
        # a construction refused for visibility is that one finding: its value is unknown, so nothing follows from it
        # (`Int()` where `Int<1..10>` is expected, `Sqlite() or fail`; Grok's review of 10 December)
        return Unknown("a constructor that is not callable here") if refused else result

    def infer_lambda_captures(self, node, env: Env, expected):
        """Type a private probe activation to discover free places, then use the ordinary written-capture rules.

        The probe's diagnostics, flow and effect state never reach the checking activation. Binding identities
        (not token spelling) distinguish local declarations and parameters from free places, including in holes.
        """
        import copy
        dc = copy.copy(self.dc)
        dc.records = []
        dc.session = copy.copy(self.dc.session)
        dc.session.field_closures = dict(self.dc.session.field_closures)
        probe = self.share_module_names(Typer(dc))
        probe.aliases = dict(self.aliases)
        probe.summaries = dict(self.summaries)
        probe.tparams_in_scope = set(self.tparams_in_scope)
        probe.where_in_scope = list(self.where_in_scope)
        probe.self_type, probe.self_mode = self.self_type, self.self_mode
        probe.capture_probe_node = id(node)
        outer = Env()
        frame = env
        while frame is not None:
            for n, b in frame.vars.items():
                if n not in outer.vars:
                    outer.set(n, b.type, mutable=True, kind="capture-probe")
            frame = frame.parent
        if self.self_type is not None:
            outer.set("self", self.self_type, mutable=True, kind="capture-probe")
        mark = len(iv.LOG)
        probe.lambda_type(node, outer, expected)
        del iv.LOG[mark:]
        # A receiver chain reads prefixes while finding its method. Keep its full place at that source use.
        uses = [(p, h, t) for p, h, t in probe.capture_uses if not any(
            q.startswith(p + ".") and (t.line, t.col) == (u.line, u.col) for q, _, u in probe.capture_uses)]
        chosen = {}
        rank = {"alias": 0, "copy": 0, "read": 0, "write": 1, "editable": 1, "move": 2}
        for path, how, tok in uses:
            if path not in chosen or rank.get(how, 0) > rank.get(chosen[path][0], 0):
                chosen[path] = (how, tok)
        if not chosen:
            return
        words = [t.text for t in direct_tokens(node)]
        eligible = self.infer_capture_node == id(node) and not any(w in words for w in ("mut", "once"))
        if not eligible:
            for path, (_, tok) in chosen.items():
                self.rec("E-FUN-011", f"`{path}` is not in the lambda's capture list; only a directly loaned callback infers its captures (8.2)", "LANG-08-03", tok,
                         {"violation": "uncaptured name", "capture_span": path, "use_span": path})
            return
        entries = []
        kind = "fn"
        for path, (how, tok) in chosen.items():
            if how == "move":
                self.rec("E-FUN-010", f"moving capture `{path}` out is not inferred: write its capture list and `fn once` (8.3)", "LANG-08-02", tok,
                         {"violation": "inferred move capture", "capture_span": path, "use_span": path})
                mk, kind = "move", "fn once"
            elif how in ("editable", "write"):
                mk = "editable"
                if kind == "fn": kind = "fn mut"
            else:
                pl = self.dc.lib.rec.parse(lexer_mod.lex(path), "place")
                self.parsed_trees.append(pl)    # D-2173
                ct = probe.place_type(pl, outer)
                mk = "" if "." not in path and self.dc.is_trivial(strip(ct)) else "alias"
            entries.append((mk + " " + path).strip())
        if kind == "fn once":
            return                                  # rejection must be repeated on every pass, never elaborated
        head = self.dc.lib.rec.parse(lexer_mod.lex(kind + "[" + ", ".join(entries) + "]() => 0"), "lambda")
        # Only the head is semantic; the source tokens and body identity stay intact for formatting and records.
        for t in tokens(head):
            t.line, t.col = tokens(node)[0].line, tokens(node)[0].col
        node[1].append(("inferredLambdaHead", head))
        first = next(t for t in direct_tokens(node) if t.text == "fn")
        self.inferred_heads[(first.line, first.col)] = head

    def lambda_type(self, node, env: Env, expected) -> Type:
        # A probe finds the captures of the lambda it probes, whose body types each lambda inside it: those find their
        # own captures when the checking activation types them, so a probe never starts another, which doubled the
        # work at each level of lambdas nested in one another (D-2387)
        if tree_mod.child(node, "captureList") is None and self.capture_probe_node is None:
            self.infer_lambda_captures(node, env, expected)
        semantic = next((c[1] for c in node[1] if name(c) == "inferredLambdaHead"), None)
        if semantic is not None:
            if self.infer_capture_node != id(node) and self.capture_probe_node != id(node):
                self.rec("E-FUN-011", "this lambda must write its capture list: only a directly loaned callback infers captures (8.2)", "LANG-08-03", tokens(node)[0],
                         {"violation": "uncaptured name", "capture_span": "lambda", "use_span": "lambda"})
            first = next(t for t in direct_tokens(node) if t.text == "fn")
            self.inferred_heads[(first.line, first.col)] = semantic
        e = Env(env)
        exp = strip(expected) if expected is not None else None
        exp_fn = exp if isinstance(exp, FnT) else None
        params: List[Type] = []
        modes = []
        lp = tree_mod.child(node, "lambdaParams")       # the lambda's own, not a nested lambda's (D-34)
        if lp is not None:
            for i, p in enumerate(find_all(lp, "lambdaParam")):
                ts = direct_tokens(p)
                pt = find(p, "paramType")
                if pt is not None:
                    t = self.dc.type_of(find(pt, "type"))
                elif exp_fn is not None and i < len(exp_fn.params):
                    t = exp_fn.params[i]
                else:
                    t = Unknown("inferred lambda parameter")
                if pt is None and (not known(t) or self.tparams_of(t) - self.tparams_in_scope):
                    self.typ("E-TYP-040", f"lambda parameter `{ts[0].text}` needs a type: no known function type gives it one here (8.2)", ts[0], "an explicit type or a known function type", "uninferred lambda parameter", ts[0].text, "LANG-08-02")
                mode = next((x.text for x in direct_tokens(pt) if x.text in ("editable", "owned")), "") if pt is not None else (exp_fn.mode(i) if exp_fn is not None else "")
                modes.append(mode)
                params.append(t)
                e.set(ts[0].text, t, kind=mode or "param")
                if exp_fn is not None and i < len(exp_fn.params) and mode != exp_fn.mode(i):
                    self.typ("E-TYP-040", f"lambda parameter `{ts[0].text}` has mode {mode or 'read'}, expected {exp_fn.mode(i) or 'read'} (8.4)", ts[0], exp_fn.mode(i) or "read", mode or "read", "lambda parameter", "LANG-08-04")
        kinds = [k.text for k in children(node) if isinstance(k, Token)]
        kind = "fn once" if "once" in kinds else ("fn mut" if "mut" in kinds else "fn")
        cl = tree_mod.child(node, "captureList")
        captures: List[Tuple[str, str]] = []
        owned_capture_types = []
        cap_loans = []
        linear_capture = False
        if cl is not None:
            for cap in find_all(cl, "capture"):
                pl = find(cap, "place")
                ctok = tokens(cap)[0]
                root_name = direct_tokens(pl)[0].text if pl is not None else ctok.text
                if root_name != "self" and env.lookup(root_name) is None:
                    continue        # not a local or parameter: the resolver rejects the entry (E-FUN-011), and the body names it directly
                if pl is not None and any(isinstance(k, Token) and k.kind == "LOWER" for k in children(pl)[1:]):
                    # a capture names a binding or a field path; an element at a variable index is bound first (8.3; D-2545)
                    shown = spelled(tokens(pl))
                    self.own_err("E-OWN-001", f"`{ctok.text} {shown}` in a capture list: a capture takes a binding or a field path, not an element at a variable index; bind it first (`let e = {ctok.text} {shown}`) and capture `e`",
                                 ctok, shown, "element at a variable index in a capture list", "LANG-08-02")
                    continue
                if pl is not None:
                    mk = ctok.text
                    path = self.path_of_place(pl)
                    self.in_marker = True
                    ct = self.place_type(pl, env)
                    self.in_marker = False
                    self.use_place(path, ctok, "copy" if mk == "copy" else mk, env)
                    if mk == "copy" and known(strip(self.declared_type(pl, env))) and not self.dc.is_copyable(strip(self.declared_type(pl, env))):
                        self.own_err("E-OWN-002", f"`copy {path}` in a capture list: {strip(ct).show()} is not Copyable", ctok, path, "copy of a non-copyable place", "LANG-07-01")
                    captures.append((path, mk))
                    if mk in ("move", "copy"):
                        owned_capture_types.append(futures.forget_local_cleanup(ct))
                    root_tok = direct_tokens(pl)[0]
                    saved_f, self.facts = self.facts, Facts()
                    root_t = self.root_type(root_tok, env)          # the body sees the captured root by its declared type (facts stay outside)
                    self.facts = saved_f
                    prev = e.vars.get(root_tok.text)
                    e.set(root_tok.text, root_t, mutable=(mk in ("editable", "move", "copy")) or (prev is not None and prev.mutable), kind="capture-" + mk if prev is None or prev.kind == "capture-alias" else prev.kind)
                else:
                    ct_t = env.get(ctok.text) or Unknown()
                    self.use_place(ctok.text, ctok, "copy", env)
                    if known(strip(ct_t)) and not self.dc.is_trivial(strip(ct_t)):
                        self.own_err("E-OWN-001", f"bare capture `{ctok.text}`: only a trivial value may be listed without a marker (8.3)", ctok, ctok.text, "marker required in a capture list", "LANG-08-02")
                    captures.append((ctok.text, "copy"))
                    e.set(ctok.text, ct_t, mutable=False, kind="capture-copy")
            # an editable capture and any other capture of the same owner conflict (8.3)
            for i, (pa, ma) in enumerate(captures):
                for pb, mb in captures[i + 1:]:
                    if (ma == "editable" or mb == "editable") and root_of(self.own.owner_path(pa)) == root_of(self.own.owner_path(pb)):
                        self.own_err("E-OWN-010", f"captures `{ma} {pa}` and `{mb} {pb}` loan one owner and one of them is exclusive", tokens(node)[0], pa, f"{mb} {pb}", "LANG-08-02")
            linear_capture = False
            for path, mk in captures:
                if mk in ("alias", "editable") and self.use_ok:
                    self.invalidate_local_cleanup(path, tokens(node)[0], env)
                    if self.res_stack:
                        self.reserve(path, mk, tokens(node)[0])
                    cap_loans.append(self.own.add_loan(path, mk, None, self.depth, tokens(node)[0].line))
                elif mk == "move":
                    if path in self.own.obligations:
                        linear_capture = True
                    self.own.move(path)
            if linear_capture and kind != "fn once":
                self.obl_err("E-OBL-006", f"this `{kind}` lambda captures a linear value by move: a closure owning a linear value must be `fn once`", tokens(node)[0], f"{tokens(node)[0].line}:{tokens(node)[0].col}", "closure", "LANG-10-02")
        rt_node = next((c for c in children(node) if name(c) == "type"), None)
        rt = self.dc.type_of(rt_node) if rt_node is not None else (VOID if tree_mod.child(node, "lambdaBlock") is not None else Unknown("lambda result"))
        # a result declared `from` a capture lends what the capture holds: an `alias` or `editable` capture is a loan
        # the closure holds, but a `move` or `copy` capture (a bare one copies) is the closure's own value, destroyed with
        # the closure, so a loan of it would outlive its owner (7.6, 7.9; D-379)
        origins = {rt.origin} if isinstance(rt, LoanT) else set(self.nested_origins(rt))
        for cpath, cmk in captures:
            if root_of(cpath) in origins and cmk in ("move", "copy"):
                otok = next((tk for tk in tokens(rt_node) if tk.text == root_of(cpath)), tokens(rt_node)[0])
                self.own_err("E-OWN-051", f"the result is declared `from {root_of(cpath)}`, a `{cmk}` capture: the closure owns its capture and destroys it when the closure ends, so a loan of it cannot be returned; return the owned value, or capture `alias {root_of(cpath)}` (7.6, 8.3)",
                             otok, root_of(cpath), "loan of a capture the closure owns", "LANG-07-06")
        # an expression body may leave out its return type (8.2, X-345): the callee's parameter type decides it when
        # that type names one, otherwise the body's type does, widened as an unannotated `let` widens its initialiser
        inferred_rt = rt_node is None
        if inferred_rt and tree_mod.child(node, "lambdaBlock") is None and exp_fn is not None and known(strip(exp_fn.ret)) and not self.has_free(exp_fn.ret):
            rt = exp_fn.ret
        mods = tree_mod.child(node, "modifiers")
        written = tuple(t.text for t in tokens(mods)) if mods else ()
        lam_contracts = tuple(m for m in written if m[:1].isupper())
        modifiers = tuple(m for m in written if not m[:1].isupper())
        # a contract on a lambda binds it as its modifiers do (11.5): `P fn` with `contract P { pure }` is pure (D-145)
        modifiers += tuple(sorted(self.expanded_mods(Sig("lambda", [], VOID, None, modifiers, lam_contracts, True)) - set(modifiers)))
        for part in (tree_mod.child(node, "lambdaParams"), tree_mod.child(node, "type")):
            for q, n, qtok in (self.dc.shadowed_qualified_interfaces(part) if part is not None else []):
                self.typ("E-TYP-040", f"`{q}` is the interface {n}, which no value has: write `dynamic {q}`, `Shared[dynamic {q}]` or a type parameter bounded by it (9.5)", qtok, f"dynamic {q}", n, "lambda")
        for t in list(params) + [rt]:
            for i in self.dc.bare_interfaces(t):
                self.typ("E-TYP-040", f"a parameter or the result of this lambda has the interface type {i}, which no value has: write `dynamic {i}`, `Shared[dynamic {i}]` or a type parameter bounded by {i} (9.5)",
                         tokens(node)[0], f"dynamic {i}", i, "lambda")
            self.dc.check_keys(t, tokens(node)[0])
            for code, rule, shown, why in self.dc.dynamic_problems(t):
                self.typ(code, f"a parameter or the result of this lambda: {why}", tokens(node)[0], "a dynamic-eligible interface whose bounds hold", shown, "lambda", rule)
        if "pure" in modifiers:
            for t in params:
                if self.is_authority(t):
                    self.eff_err("E-EFF-001", f"lambda is declared `pure` but takes the capability {base_name(self.unshared(t))}: a pure function receives no authority (11.5)",
                                 tokens(node)[0], "pure", "io", "lambda", "LANG-11-06")
        body = lambda_body(node)
        if body is not None:
            saved_optional, self.optional_arguments = self.optional_arguments, False
            saved_scopes, self.optional_scopes = self.optional_scopes, []
            # the enclosing body's guards are its own: the lambda's blocks start again at depth 0, so they keep the guard
            # set apart rather than end the enclosing guards at their exit (12.3; D-1131)
            saved = (self.ret_type, self.in_try, self.ctx, self.loop_labels, self.facts, self.own, self.depth, self.arg_mode, self.pending, self.carried, self.res_stack, self.carried_temps, self.guards)
            self.ret_type, self.in_try, self.ctx, self.loop_labels, self.facts, self.own, self.depth, self.arg_mode, self.pending, self.carried, self.res_stack, self.carried_temps, self.guards = rt, "try" in modifiers, ["lambda"], [], Facts(), Owners(), 0, None, None, [], [], [], []
            for pn, pt, pm in zip([direct_tokens(p)[0].text for p in find_all(lp, "lambdaParam")] if lp is not None else [], params, modes):
                if pm == "owned" and self.is_linear(pt):
                    self.own.obligations[pn] = (tokens(node)[0], 0)
                elif pm != "owned" and self.is_bearing(pt):
                    self.own.holders[pn] = self.own.add_loan(pn, pm or "alias", pn, 0, tokens(node)[0].line)
            saved_parts, self.part_owners = self.part_owners, set()     # the body's bindings are its own (D-369)
            saved_built, self.built_values = self.built_values, set()
            # the lambda's parameters shadow the enclosing body's closures of the same name (11.3, D-903)
            saved_closures, self.closures = self.closures, dict(self.closures)
            for p in (find_all(lp, "lambdaParam") if lp is not None else []):
                self.closures.pop(direct_tokens(p)[0].text, None)
            self.lambda_kind.append(kind)
            self.lambda_fn_toks.append((next((t for t in direct_tokens(node) if t.text == "fn"), tokens(node)[0]), next((t for t in direct_tokens(node) if t.text == "mut"), None)))
            # the lambda body is a separate activation: its exits and defers are its own, and the places it writes are its
            # own (its invalidations are dropped from the log when it ends, D-74)
            outer_flow = (self.exit_frames, self.break_frames, self.defer_bodies, self.block_rest, self.linear_loops, len(iv.LOG))
            self.exit_frames, self.break_frames, self.defer_bodies, self.block_rest, self.linear_loops = [], [], [], [], []
            outer_gives, self.give_captures = self.give_captures, []
            outer_flight, self.in_flight = self.in_flight, []       # the body's unwinds leave the lambda only (D-881)
            outer_eff, self.eff = self.eff, Summary()
            for pt, pm in zip(params, modes):
                if pm == "owned":
                    self.charge_drop(pt, tokens(node)[0])
            outer_test, self.test_body = self.test_body, False      # a lambda's body is its own function, not the test's (14)
            self.pool_lambda_depth += 1                             # and not the enclosing function's for pool placement
            try:
                body_t = self.body(body, e, rt, tokens(node)[0], "lambda")
            finally:
                self.pool_lambda_depth -= 1
            self.test_body = outer_test
            if inferred_rt and not known(strip(rt)) and body_t is not None:
                rt = self.widened(body_t)
            self.exit_frames, self.break_frames, self.defer_bodies, self.block_rest, self.linear_loops, log_mark = outer_flow
            self.give_captures = outer_gives
            self.in_flight = outer_flight
            del iv.LOG[log_mark:]
            if isinstance(strip(rt), FnT):
                # natively, a closure's function result is boxed: a Rust closure cannot name an `impl Fn` result
                # (Appendix C.1), so returning one allocates (C.3; D-34)
                self.eff.add("alloc", "proved", tokens(node)[0])
            lam_eff = self.eff
            self.eff = outer_eff
            self.last_closure_eff = lam_eff
            self.lambda_kind.pop()
            self.lambda_fn_toks.pop()
            if self.final_pass:
                self.eff = lam_eff  # exclusions concern this body; authority_scope supplies the enclosing signature (D-1553)
                lam_names = [direct_tokens(p)[0].text for p in find_all(lp, "lambdaParam")] if lp is not None else []
                # a missing `recovers` is inserted before the lambda's `fn` (D-51.7, D-1667)
                self.lambda_fn_tok = next((t for t in direct_tokens(node) if t.text == "fn"), tokens(node)[0])
                ex = strip(expected) if expected is not None else None
                saved_breaks, self.lambda_recovers_breaks = self.lambda_recovers_breaks, isinstance(ex, FnT) and "recovers" not in ex.modifiers
                self.check_claims(Sig("lambda", [(n, t, "") for n, t in zip(lam_names, params)], rt, None, modifiers, lam_contracts, True, failures=self.dc.failure_clause(tree_mod.child(node, "failureClause"))), tokens(node)[0], "lambda")
                self.lambda_recovers_breaks = saved_breaks
                self.eff = outer_eff
            self.part_owners = saved_parts
            self.built_values = saved_built
            self.closures = saved_closures
            self.ret_type, self.in_try, self.ctx, self.loop_labels, self.facts, self.own, self.depth, self.arg_mode, self.pending, self.carried, self.res_stack, self.carried_temps, self.guards = saved
            self.optional_arguments = saved_optional
            self.optional_scopes = saved_scopes
        outer_effects, self.eff = self.eff, Summary()
        try:
            for capture_type in owned_capture_types:
                self.charge_drop(capture_type, tokens(node)[0])
            destruction = self.eff
        finally:
            self.eff = outer_effects
        capture_origins = {(l.owner, l.mode) for l in cap_loans}
        # Moving a loan-carrying closure captures its environment too.
        for path, mk in captures:
            if mk == "move":
                captured = env.get(root_of(path)) or Unknown()
                capture_origins.update(self.nested_origins(captured).items())
                capture_origins.update(self.captured_loans(captured).items())
        self.carried += cap_loans                    # the closure holds its capture loans; its binding owns the closure (8.3)
        self.last_closure = {"kind": kind, "captures": captures, "linear": linear_capture, "eff": getattr(self, "last_closure_eff", None)}
        self.closure_info[id(node)] = self.last_closure
        le = getattr(self, "last_closure_eff", None)
        if body is not None and le is not None and "pure" not in modifiers and not (set(le.effects) & set(fx.PURE_FORBIDS)):
            modifiers = tuple(modifiers) + ("pure",)   # a lambda literal's type carries its inferred purity (11.3: local summaries are inferred)
        if body is not None and le is not None:
            le.constrain(self.claim_constraints(Sig("lambda", [], rt, None, modifiers, lam_contracts, True)))
            self.instantiate_terms(le, {}, tokens(node)[0], execute=False)
        if le is not None:
            self.eff.cancel_guards.update(le.cancel_guards)  # construction does not execute the body
        fn_tok = next((t for t in direct_tokens(node) if t.text == "fn"), tokens(node)[0])
        self.lambda_modes[(fn_tok.line, fn_tok.col)] = tuple(modes)
        self.lambda_modifiers[(fn_tok.line, fn_tok.col)] = tuple(modifiers)
        # the closure's environment proof: its captures', a captured parameter value's waiting on its argument (D-1612)
        capture_proof = None if capture_origins or kind == "fn mut" else frozenset()
        for capture_type in owned_capture_types if capture_proof is not None else ():
            proof = self.pool_proof(strip(capture_type))
            capture_proof = None if proof is None else capture_proof | proof
            if capture_proof is None:
                break
        return FnT(tuple(params), rt, kind, modifiers, "", False, f"{self.module}:{fn_tok.line}:{fn_tok.col}", tuple(modes), tuple(sorted(capture_origins)), le.failures if le is not None else OPEN_FAILURES, Deferred(futures.flat(le) if le is not None else Summary(cancels=True), destruction, capture_proof is not None, capture_proof or frozenset()))

    @staticmethod
    def hole_tokens(tk: Token, k: int, src: str) -> List[Token]:
        """A hole's tokens moved to the hole's place in the file (its position in `tk.interps`, else the token's own), as
        fortis-types `parse_hole` moves them, so an effect site inside a hole names the file's line and column (D-143)."""
        line, col = (tk.interps[k][1], tk.interps[k][2]) if k < len(tk.interps) and tk.interps[k][0] == src else (tk.line, tk.col)
        toks = lexer_mod.lex(src)
        for t in toks:
            bindings.inherit(t, tk)
            if t.line == 1:
                t.col += col - 1
                t.interps = [(x, l + line - 1, c + (col - 1 if l == 1 else 0)) for x, l, c in t.interps]
            t.line += line - 1
        return toks

    def check_interpolation(self, tk: Token, env: Env):
        for k, src in enumerate(hole_sources(tk)):
            try:
                et = self.dc.lib.rec.parse(self.hole_tokens(tk, k, src), "expr")   # the hole's own positions (D-143)
                self.parsed_trees.append(et)    # ids stay unique while the typer lives (D-2173)
            except Exception:  # noqa: BLE001
                continue
            before = len(self.records)
            effects_before = set(self.eff.effects)
            self.hole_depth += 1
            try:
                t = concrete(strip(self.infer(et, env)))
            finally:
                self.hole_depth -= 1
            for r in self.records[before:]:
                r["line"], r["column"] = tk.line, tk.col
            bad = sorted((set(self.eff.effects) - effects_before) & {"fail", "suspend"})
            if bad:
                self.rec("E-TYP-040", f"interpolated `{src}` may {' and '.join(bad)}: an interpolated expression is evaluated once, in order, and is neither fallible nor suspending (3.6)", "LANG-03-06", tk,
                         {"expected_type": "an infallible, non-suspending expression", "actual_type": ", ".join(bad), "primary_span": "${" + src + "}"})
            hand = self.dc.hand_display(t) if self.const_string and known(t) else None
            if hand is not None:
                self.typ("E-TYP-040", f"`${{{src}}}` in a constant's string shows a {t.show()}, which runs the `display` {hand} writes by hand, and a constant runs no code of the program (5.1): show its fields, or derive `Displayable`",
                         tk, "a constant expression", f"the hand-written display of {hand}", "${" + src + "}", "LANG-04-02")
            display = self.operation_summary(t, "display", tk)
            self.eff.imports(display, tk)
            self.instantiate_terms(display, {}, tk)
            if known(t) and self.bound_holds(t, Named("Displayable")) is False:
                self.rec("E-TYP-040", f"interpolated `{src}` has type {t.show()}, which is not Displayable", "LANG-03-05", tk,
                         {"expected_type": "Displayable", "actual_type": t.show(), "primary_span": "${" + src + "}"})

    # ---- match and patterns (9.8) -------------------------------------------------------
    def _scrub_arm_breaks(self, marks, names, outer) -> None:
        """`break` states recorded during this arm name its bindings. Put back the facts those names had on entry, so a
        loop outside the match does not keep this arm's guard facts (the same rule as the arm's residual and exits)."""
        for frame, n in zip(self.break_frames, marks):
            for st in frame[2][n:]:
                st.restore_names(names, outer)

    def missing_arms(self, node, st: Type, missing, kw: Token) -> Optional[dict]:
        """A statement match's missing payload-free cases, each an empty arm before its closing brace (9.5; fortisc's
        `missing_arms`, D-1895); None when a case has a payload or the match is on one line."""
        d = self.decl_of(st)
        for v in missing:
            free = (len(d.variants.get(v) or ()) == 0 if v in d.variants else False) if d is not None and d.kind == "enum" else v in ("null", "true", "false")
            if not free:
                return None
        ts = [t for t in tokens(node) if t.kind != "NL"]
        if not ts or ts[-1].text != "}" or ts[-1].line == kw.line:
            return None
        close = ts[-1]
        ind = " " * (close.col - 1)
        text = "".join(f"{ind}  {v} => {{\n{ind}  }}\n" for v in missing)
        return {"kind": "add the missing arms", "edits": [{"file": self.dc.file, "line": close.line, "column": 1, "end_line": close.line,
                                                          "end_column": 1, "replacement": text}]}

    def match(self, node, env: Env, expected, as_statement: bool) -> Type:
        kids = children(node)
        moving = any(isinstance(k, Token) and k.text == "move" for k in kids)
        scrut = next((c for c in kids if name(c) in ("expr", "place")), None)
        form = kids[0].rewritten if isinstance(kids[0], Token) else None
        if form is None:
            self.mark_consumed(scrut)               # a `match` consumes its outcome itself (14); an `if let` tests only an optional (D-2818)
        scrut_type = self.infer(scrut, env)
        st = strip(scrut_type)
        if is_strlit(st): st = STRING_VIEW
        sp = self.path_of_place(scrut) if name(scrut) == "place" else self.path_of_expr(scrut)
        st = self.with_part_facts(sp, st)          # a place's parts' values (D-2570)
        if sp is not None and ((not moving and marker_of(scrut) == "copy") or self.marked_place(scrut, "copy")):
            sp = None                       # `match copy p` takes apart a duplicate of its own, as of a fresh value (7.5, 9.8; D-2571, D-2811)
        if sp is not None and not moving and self.marked_place(scrut, "move"):
            moving = True                               # `(move p)`: parentheses keep the marker, so the match consumes `p` (5.6, 9.8; D-2814)
            self.pending = None
        quiet = form is not None and self.if_let_quiet(node, form, scrut, st, sp)
        if quiet:
            st = Unknown()                              # the one record is given: the arms see an unknown scrutinee
        # A consuming match transfers nested loans to its payload bindings, just as a lending temporary does.
        # Keep their origins before releasing the consumed holder, including loans that an arm passes onward
        # (7.3; X-802; D-402, D-768). Other holders of the same owner remain live.
        scrut_loans = [l for l in self.carried if l.holder is None] if sp is None else []
        if sp is not None and moving:
            self.use_place(sp, tokens(scrut)[0], "move", env)
            self.own.move(sp)
            if self.use_ok:
                scrut_loans = [l for l in self.own.loans if l.holder == sp]
                self.own.loans = [l for l in self.own.loans if l.holder != sp]
                self.own.holders.pop(sp, None)
        owning = moving or sp is None
        if sp is None:
            self.hand_on(scrut)                         # the match takes the value apart (R28)
            self.charge_fresh(scrut_type, tokens(scrut)[0])
        handed: List[Loan] = []
        owned_arm = False
        kw = kids[0]
        arms = [_a for _a in children(node) if name(_a) == "matchArm"]
        covered: Set[str] = set()
        catch_all: Optional[Token] = None
        arm_results: List[Tuple[Type, Token]] = []
        closed = self.closed_variants(st)
        # a refined integer scrutinee (9.8, X-518): the arms' range intervals together cover its interval, or the
        # uncovered values are named (E-MAT-001); an unrefined integer keeps the catch-all rule
        pst = self.int_view(st)                     # an arithmetic newtype is matched as its representation (6.9, X-1404)
        scrut_iv = int_bounds(pst) if isinstance(pst, Refined) else None
        covered_iv: List[iv.Interval] = []
        # D-76: each arm runs from the state left when the arms before it did not match (a failed `when` guard keeps its
        # effects); the state after the match joins the arms that complete
        entry = self.facts
        residual = entry.copy()
        ends: List[Facts] = []
        # each arm starts from the ownership state of the paths that have not matched yet, and the state after the
        # match joins the arms that continue (a move in one arm is not a move in another; D-159 review)
        own_entry = self.snapshot_own(self.own)
        own_residual = self.snapshot_own(own_entry)
        own_ends: List[Owners] = []
        for arm in arms:
            self.facts = entry.copy() if iv.fault("match-arms-independent") else residual.copy()
            # the live arm does not carry the residual's half: an inner join would report it early or drop it
            self.own = own_residual.copy()
            e = Env(env)
            pats = self.arm_patterns(arm)
            pat = pats[0]
            guard = next((c for c in children(arm) if name(c) == "expr" and children(arm).index(c) < len(children(arm)) - 1 and any(isinstance(k, Token) and k.text == "when" for k in children(arm))), None)
            # A fact about a name this arm binds belongs to this binding only (6.8, 9.8). Drop what an earlier arm
            # recorded under that name before this pattern and its guard establish their own facts. `outer` is what the
            # name meant on entry; residual and exit states put it back, so a later arm or the code after the match
            # does not inherit this binding's guard (a field path of the name included).
            bound = [b for p in pats for b in self.names_in(p)]
            outer = self.facts.split_off_names(bound)
            if len(pats) > 1:
                self.check_alternatives(pats, next((k for k in children(arm) if isinstance(k, Token) and k.text == "when"), None))
            cov, is_catch = set(), False
            for p in pats:
                arm_st = replace(st, failures=FailureSet(failure_set(st).identities - covered, failure_set(st).open)) if core_name(st) == "Failure" else st
                if quiet:
                    for b in self.names_in(p):
                        e.set(b, Unknown(), kind="pattern")
                    continue
                saved_owner = self.pattern_owner
                self.pattern_owner = (owning, p if closed is not None and guard is None else None)
                c, k = self.pattern(p, arm_st, e, moving)
                self.pattern_owner = saved_owner
                cov |= c
                is_catch = is_catch or k
            arm_guards = self.note_guards(bound, e, tokens(pats[0])[0] if pats else tokens(arm)[0])   # an arm's guard (12.3; D-1157)
            arm_ivs = [i for i in (self.pattern_interval(p, st) for p in pats) if i is not None]   # the arm's ranges (9.8)
            arm_holders = []
            arm_obligations = []
            if owning:
                for b in bound:
                    if b in e.vars and self.is_linear(e.vars[b].type):
                        self.own.obligations[b] = (tokens(pat)[0], self.depth + 1)
                        arm_obligations.append(b)
                for p in pats:
                    pt = direct_tokens(p)
                    if pt and pt[0].text == "is" and "as" not in [t.text for t in pt] and isinstance(st, Named) and not st.package and st.name == "Failure":
                        self.discharges.append({"line": pt[0].line, "kind": "is-arm without as"})   # discharged: recovers effect (DEL-19)
                        self.eff.add("recovers", "proved", pt[0])
            saved_if_let_loans = dict(self.if_let_loans)
            for b in bound:
                self.if_let_loans.pop(b, None)
            if sp is not None and not moving:
                for b in bound:
                    if b in e.vars:
                        e.vars[b].kind = "pattern-loan"
                        self.own.holders[b] = self.own.add_loan(sp, "alias", b, self.depth + 1, tokens(pat)[0].line)
                        arm_holders.append(b)
                        if form is not None:
                            self.if_let_loans[b] = (form, b, sp)   # its messages name the form written (5.2; X-1414)
            elif scrut_loans:
                for b in bound:
                    if b in e.vars and (self.holds_loan(e.vars[b].type) or
                                        (not moving or isinstance(scrut_type, LoanT)) and self.is_bearing(e.vars[b].type)):
                        for l in scrut_loans:
                            c = Loan(l.owner, l.mode, b, self.depth + 1, l.line, True, l.via, parent=l.parent)
                            self.own.loans.append(c)
                            self.own.holders.setdefault(b, c)
                        arm_holders.append(b)
            if sp is not None and arm_ivs:
                # the arm sees the scrutinee narrowed to the arm's ranges, as a `when` guard narrows (6.3, 9.8, X-518)
                arm_iv = arm_ivs[0]
                for wider in arm_ivs[1:]:
                    arm_iv = iv.hull(arm_iv, wider)
                base_iv = self.facts.ints[sp] if sp in self.facts.ints else self.interval_of(pst)
                met = iv.meet(base_iv, arm_iv)
                if met is not None:
                    self.facts.ints[sp] = met
            if guard is not None:
                # the arm sees the guard's true state, as an `if` body sees its condition's (6.8, 9.8); a later arm
                # sees the false state, effects included (D-76)
                before = len(self.records)
                true_f, false_f, _ = self.condition_states(guard, e)
                for r in self.records[before:]:
                    if r["code"] == "E-TYP-010" and r["message"].startswith("condition has type"):
                        r["message"] = "guard" + r["message"][len("condition"):]
                        r["fields"]["primary_span"] = "when"
                residual = false_f.copy() if (is_catch or any(self.irrefutable(p) for p in pats)) else residual.join(false_f)
                # own_outside_arm and the own_residual update read self.own, not self.facts. condition_states has
                # typed the guard, so self.own is the post-guard state master snapshotted before the arm body. Take
                # that before the body, and before self.facts becomes the true state the body sees.
                guarded = self.own_outside_arm(arm_holders, arm_obligations)
                if is_catch or any(self.irrefutable(p) for p in pats):
                    own_residual = self.retain_half(own_residual, guarded)   # replacing the residual must keep a half already found
                else:
                    own_residual = self.join_own(own_residual, guarded)
                self.facts = true_f
            else:
                covered |= cov
                covered_iv += arm_ivs                  # a guarded arm counts for no coverage, range or not (9.8)
                if is_catch and catch_all is None:
                    catch_all = tokens(pat)[0]
                if sp is not None and arm_ivs:
                    # a later arm knows the scrutinee did not match this arm's ranges (9.8, X-518)
                    cur = residual.ints[sp] if sp in residual.ints else self.interval_of(pst)
                    for cut in arm_ivs:
                        nxt = self.minus_interval(cur, cut)
                        if nxt is None:
                            break                      # wholly cut: no one interval says it, so `cur` stands
                        cur = nxt
                    residual.ints[sp] = cur
            residual.restore_names(bound, outer)
            body_nodes = [c for c in children(arm) if name(c) in ("expr", "block")]
            body_node = body_nodes[-1] if body_nodes else None
            if body_node is None:
                continue
            completes = False
            arm_frame = None                       # the frame the arm leaves with, at its `give`s and its end (13; D-1823)
            break_at = [len(f[2]) for f in self.break_frames]
            if name(body_node) == "block":
                self.ctx.append("arm")
                self.arm_types.append([])
                self.arm_loans.append([])
                self.arm_owned.append(False)
                self.exit_frames.append((self.depth, []))
                self.give_captures.append([])
                self.give_seen.append(False)
                self.branch_expected.append(expected)
                self.walk_block(body_node, e)
                self.branch_expected.pop()
                gives = self.arm_types.pop()
                handed += self.arm_loans.pop()
                owned_arm = self.arm_owned.pop() or owned_arm
                _, gave = self.exit_frames.pop()
                gave_frames = self.give_captures.pop()
                self.ctx.pop()
                self.give_seen.pop()
                falls = not self.terminates(body_node)     # D-76: an early `give` does not stop the arm falling through
                if gave_frames:
                    arm_frame = self.frame_meet(gave_frames + ([dict(self.own.captured)] if falls else []))
                if not as_statement:
                    if falls:
                        self.typ("E-TYP-110", "match arm block in expression position does not end in `give`", tokens(body_node)[0], "give value", "no give", "match arm", "LANG-05-05")
                    arm_results += gives
                ends += [f.sealed(bound, outer) for f in gave]   # D-76: the state at every `give`, an early one included
                if falls:
                    ends.append(self.facts.sealed(bound, outer))
                completes = bool(gave) or falls
            else:
                # the arm's own marker is not the enclosing expression's: a `move` already evaluated beside this
                # match stays pending for its consumer (D-159 review)
                outer_pending = self.pending
                self.pending = None
                t = self.infer(body_node, e, expected)
                if not as_statement:
                    self.hand_on(body_node)                # the match expression takes the arm's value (R28)
                handed += self.handed_on(body_node, t)[len(self.carried):]   # what the arm's bindings lend; its calls' loans are carried already
                owned_arm = owned_arm or self.owns_value(body_node, t, e) or self.has_owned_part(body_node)
                self.branch_value(body_node, t, "=>")   # an expression arm is its `give` (9.8): the value is handed on (D-159)
                if self.pending is None:
                    self.pending = outer_pending
                arm_results.append((t, tokens(body_node)[0]))
                if strip(t) != NEVER:
                    ends.append(self.facts.sealed(bound, outer))
                    completes = True
            self._scrub_arm_breaks(break_at, bound, outer)
            self.if_let_loans = saved_if_let_loans
            self.guards = [g for g in self.guards if not any(g is a for a in arm_guards)]   # an arm's guard ends with it
            for b in arm_holders:                    # payload loans last for the arm (9.8)
                self.own.loans = [l for l in self.own.loans if l.holder != b]
                self.own.holders.pop(b, None)
            for b in arm_obligations:
                if b in self.own.obligations:
                    tok0 = self.own.obligations.pop(b)[0]
                    self.obl_err("E-OBL-001", f"the failure `{b}` bound by this arm is not consumed (report, fail, move or match it)", tok0, f"{tok0.line}:{tok0.col}", b)
            if completes:
                arm_end = self.snapshot_own(self.own)
                if arm_frame is not None:
                    arm_end.captured = arm_frame
                own_ends.append(arm_end)
        # exhaustiveness
        exhaustive = True
        if closed is not None:
            if catch_all is not None and core_name(st) != "Failure":
                self.rec("E-MAT-002", f"catch-all arm over the closed type {st.show()}: name every case instead", "LANG-09-05", catch_all, {"missing_variants": [], "arm_set": st.show()})
            elif catch_all is None:
                missing = [v for v in closed if not self.covers(v, covered, st)]
                exhaustive = not missing
                corr = self.missing_arms(node, st, missing, kw) if as_statement else None
                # a failure's case is its error, named as the program names it, never by its identity key
                # (`B@<single>/main`); its arm is `is B` (10.5; D-2016)
                failure = core_name(st) == "Failure"
                names = [v.split("@")[0] for v in missing] if failure else missing
                for i, v in enumerate(names):
                    self.rec("E-MAT-001", f"match over {st.show()} does not cover `{'is ' + v if failure else v}`", "LANG-09-05", kw, {"missing_variants": names, "arm_set": st.show()})
                    if i == 0 and corr is not None:
                        self.records[-1]["correction"] = corr
        elif scrut_iv is not None and catch_all is None and not self.irrefutable_present(arms):
            # a refined integer scrutinee (9.8, X-518): exhaustive exactly when the arms' range intervals together
            # cover the scrutinee's interval; the values left out are named with their intervals (E-MAT-001)
            missing_iv = self.uncovered(covered_iv, scrut_iv)
            exhaustive = not missing_iv
            names = [f"{a}..{b}" for a, b in missing_iv]
            for nm in names:
                self.rec("E-MAT-001", f"match over {st.show()} does not cover `{nm}`", "LANG-09-05", kw, {"missing_variants": names, "arm_set": st.show()})
        elif known(st) and catch_all is None and not self.irrefutable_present(arms):
            exhaustive = False
            self.rec("E-MAT-001", f"match over the open type {st.show()} has no catch-all arm", "LANG-09-05", kw, {"missing_variants": ["otherwise"], "arm_set": st.show()})
        elif not known(st) and catch_all is None and not self.irrefutable_present(arms):
            exhaustive = False
        if not exhaustive:
            ends.append(residual)              # D-79: no arm may run; the state is the residual
            own_ends.append(self.snapshot_own(own_residual))
        self.facts = Facts.join_all(ends) if ends else entry.copy()
        if own_ends:
            joined_own = own_ends[0]
            for o in own_ends[1:]:
                joined_own = self.join_own(joined_own, o)
            self.own = joined_own
        else:
            self.own = self.snapshot_own(own_entry)
        self.retain_half(own_residual, self.own)   # a guard's half lives on the residual, not on the arms that continue
        self.report_half()
        if as_statement:
            return VOID
        self.take_handed(node, handed)             # the arms' loans go to the expression's consumer (7.3; D-355)
        res = self.unify_branches(arm_results, "match arm", expected)
        self.note_owned_part(node, res, owned_arm)   # an arm's own value beside a lent one (7.9; D-389)
        return res

    def marked_place(self, e, marker: str) -> bool:
        """Whether an expression is `copy p` or `move p` of a place (`marker`), through parentheses, which keep a marker
        (5.6): `copy p` is an independent duplicate (7.5), which a match over it owns as it owns a fresh value (9.8;
        D-2811), and `move p` consumes the place (D-2814). fortis-types `marked_place` is the same test."""
        while e is not None:
            kids = children(e)
            if name(e) in ("expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr",
                           "equalityExpr", "relationalExpr", "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr",
                           "unaryExpr", "postfixExpr", "primaryExpr") and len(kids) == 1:
                e = kids[0]
            elif name(e) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                e = kids[1]                             # `(copy p)` is `copy p` (5.6; D-2815)
            else:
                break
        return e is not None and name(e) == "markerExpr" and len(children(e)) == 2 and tokens(children(e)[0])[0].text == marker

    def if_let_quiet(self, node, form: str, scrut, st: Type, sp) -> bool:
        """The judgements of a match the parse layer wrote for an `if let` or a `while let` (5.2, 5.3; X-1414): its
        pattern is `present(name)`, else the match is one E-MAT-006 at the pattern, with the correction for Swift's
        `if let x = e` and for `present(_)` (rule 1); and its scrutinee is optional, else it is one E-TYP-040 at the
        pattern (rule 2). True when either record is given: the arms are then typed against an unknown scrutinee, so
        that the generated `null` arm and the match's coverage add none. fortis-types `if_let_quiet` is the same."""
        arm = next(a for a in children(node) if name(a) == "matchArm")
        pat = self.arm_patterns(arm)[0]
        ts = direct_tokens(pat)
        inner = [c for c in children(pat) if name(c) == "pattern"]
        bound = children(inner[0]) if len(inner) == 1 else []
        named = len(bound) == 1 and isinstance(bound[0], Token) and bound[0].kind == "LOWER"
        shown = "".join(t.text for t in tokens(pat))
        fields = {"missing_variants": [], "arm_set": shown}
        if ts and ts[0].text == "present" and named and bound[0].text != "_":
            pass
        elif len(ts) == 1 and len(children(pat)) == 1 and ts[0].kind == "LOWER" and ts[0].text != "_":
            x = ts[0]
            self.rec("E-MAT-006", f"{'an' if form == 'if let' else 'a'} `{form}` pattern is `present({x.text})`: `{form} present({x.text}) = …` (5.2)", "LANG-05-03", x, fields)
            self.records[-1]["correction"] = {"kind": "test the optional", "edits": [{
                "file": self.dc.file, "line": x.line, "column": x.col, "end_line": x.line, "end_column": x.col + len(x.text),
                "replacement": f"present({x.text})"}]}
            return True
        elif ts and ts[0].text == "present" and named:
            self.rec("E-MAT-006", f"`{form} present(_) = …` binds nothing: test `… != null` (5.2)", "LANG-05-03", ts[0], fields)
            kids = children(node)
            brace = next(k for k in kids[kids.index(scrut) + 1:] if isinstance(k, Token) and k.text == "{")   # at `let`
            written = self.written_test(scrut)
            first, last = tokens(written)[0], tokens(written)[-1]
            simple = self.null_test_operand(written)
            self.records[-1]["correction"] = {"kind": "test for null", "edits": [
                {"file": self.dc.file, "line": brace.line, "column": brace.col, "end_line": first.line, "end_column": first.col,
                 "replacement": "" if simple else "("},
                {"file": self.dc.file, "line": last.line, "column": last.col + len(last.text), "end_line": last.line,
                 "end_column": last.col + len(last.text), "replacement": " != null" if simple else ") != null"}]}
            return True
        else:
            self.rec("E-MAT-006", f"`{form}` tests an optional; match an enum, an outcome or a failure with `match`, whose arms name every case (9.8)",
                     "LANG-05-03", tokens(pat)[0], fields)
            return True
        if known(st) and not isinstance(st, OptionalT):
            what = f"`{sp}`" if sp is not None else "the value"
            joined = "; test the condition inside the block" if self.null_test_operand(scrut) is None else ""
            self.typ("E-TYP-040", f"`{form} present(…)` tests an optional; {what} is {st.show()}{joined}", ts[0], "T?", st.show(), "present", "LANG-05-03")
            return True
        return False

    @staticmethod
    def written_test(scrut):
        """An `if let` test's expression as written: the parentheses the reading puts around a test that moves more
        than a place (parser.py `if_let_tokens`, marked "paren") are no tokens of the source, so a correction edits
        inside them (D-2819). fortis-types `written_test` is the same."""
        e = scrut
        while e is not None and not isinstance(e, Token) and len(children(e)) == 1:
            e = children(e)[0]
        kids = children(e) if e is not None and not isinstance(e, Token) else []
        if len(kids) == 3 and isinstance(kids[0], Token) and kids[0].rewritten == "paren":
            return kids[1]
        return scrut

    def null_test_operand(self, e):
        """Whether `e != null` reads as a test of `e`: True for an expression no looser than `!=` binds (a primary, a
        call, a marker, a unary or an arithmetic expression), None for `&&` or `||` (whose test belongs inside the block),
        False for another looser one (it needs parentheses)."""
        while e is not None and len(children(e)) == 1 and name(e) in ("expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr",
                                                                    "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr"):
            e = children(e)[0]
        if e is None:
            return False
        if name(e) in ("orExpr", "andExpr"):
            return None
        return name(e) not in ("expr", "outcomeExpr", "coalesceExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr")

    def covers(self, v: str, covered: Set[str], st: Type) -> bool:
        """Whether the arms cover case `v` of the scrutinee type: an arm covers it whole, or the arms' nested patterns cover
        every case of its payload together (D-79)."""
        if v in covered:
            return True
        inner: Optional[Type] = None
        if isinstance(st, OptionalT) and v == "present":
            inner = st.inner
        elif isinstance(st, Named) and not st.package and st.name == "Outcome" and st.args and v in ("success", "failure"):
            inner = st.args[0] if v == "success" else replace(FAILURE, failures=failure_set(st))
        else:
            d = self.decl_of(st)
            if d is not None and d.kind == "enum" and v in d.variants and len(d.variants[v]) == 1:
                inner = self.subst(list(dict(d.variants[v]).values())[0], self.recv_subst(st, d))
        if inner is None:
            return False
        sub = {c[len(v) + 1:] for c in covered if c.startswith(v + "/")}
        cases = self.closed_variants(strip(inner)) if sub else None
        return cases is not None and all(self.covers(x, sub, strip(inner)) for x in cases)

    def irrefutable_present(self, arms) -> bool:
        return any(any(self.irrefutable(p) for p in self.arm_patterns(arm)) and not any(isinstance(k, Token) and k.text == "when" for k in children(arm)) for arm in arms)

    @staticmethod
    def arm_patterns(arm) -> list:
        """An arm's patterns: one, or the alternatives of an or-pattern `A | B` (9.8, X-345)."""
        return [c for c in children(arm) if name(c) == "pattern"]

    def check_alternatives(self, pats, when_tok):
        """The alternatives of an or-pattern bind no names and are not `otherwise`, and the arm takes no guard (9.8,
        X-345): the arm body sees the same bindings, none, whichever alternative matched, and nothing runs twice."""
        if when_tok is not None:
            self.rec("E-MAT-003", "an or-pattern arm takes no `when` guard: match the guarded cases in arms of their own", "LANG-09-05", when_tok,
                     {"missing_variants": [], "arm_set": " | ".join("".join(t.text for t in tokens(q)) for q in pats)})
        for p in pats:
            ts = direct_tokens(p)
            if ts and ts[0].text == "otherwise":
                self.rec("E-MAT-003", "`otherwise` cannot be an alternative of an or-pattern: write it as its own last arm", "LANG-09-05", ts[0],
                         {"missing_variants": [], "arm_set": "otherwise"})
                continue
            for b in dict.fromkeys(self.names_in(p)):
                bt = next((t for t in tokens(p) if t.text == b), ts[0] if ts else tokens(p)[0])
                self.rec("E-MAT-003", f"an alternative of an or-pattern binds `{b}`: alternatives bind no names; match the cases apart, or use `_`", "LANG-09-05", bt,
                         {"missing_variants": [], "arm_set": " | ".join("".join(t.text for t in tokens(q)) for q in pats)})

    def irrefutable(self, pat) -> bool:
        ts = direct_tokens(pat)
        words = [t.text for t in ts]
        if not words:
            return False
        if words[0] in ("_", "otherwise") or (len(ts) == 1 and ts[0].kind == "LOWER"):
            return True
        if words[0] in ("(", "{"):
            return all(self.irrefutable(p) for p in [c for c in children(pat) if name(c) == "pattern"])
        return False

    def closed_variants(self, st: Type) -> Optional[List[str]]:
        if isinstance(st, OptionalT):
            return ["present", "null"]
        if isinstance(st, Refined):
            st = st.base
        if isinstance(st, Named):
            if not st.package and st.name == "Failure" and not failure_set(st).open: return sorted(failure_set(st).identities)
            if not st.package and st.name == "Outcome": return ["success", "failure"]
            if not st.package and st.name == "Bool": return ["true", "false"]
            d = self.decl_of(st)
            if d is not None and d.kind == "enum":
                return list(d.variants)
        return None

    def pattern(self, pat, st: Type, env: Env, moving: bool) -> Tuple[Set[str], bool]:
        """Bind the pattern's names in env against the scrutinee type; return (covered cases, is catch-all)."""
        for b in self.names_in(pat):
            self.own.reinit(b)                        # a fresh binding each time the pattern runs (a loop re-entry included)
            self.own.obligations.pop(b, None)
        ts = direct_tokens(pat)
        words = [t.text for t in ts]
        subs = [c for c in children(pat) if name(c) == "pattern"]
        if not ts and children(pat) and name(children(pat)[0]) == "rangePattern":
            return self.range_pattern(children(pat)[0], st)
        if not ts and children(pat) and name(children(pat)[0]) == "literal":
            ts = tokens(children(pat)[0])
        if not ts:
            return set(), False
        head = ts[0]
        if head.text == "_":
            self.wildcard_drop(pat, st, head)
            return set(), True
        if head.text == "otherwise":
            if len(ts) >= 3:
                env.set(ts[2].text, st, kind="pattern")
            else:
                self.wildcard_drop(pat, st, head)
            return set(), True
        if len(ts) == 1 and head.kind == "LOWER":
            env.set(head.text, st, kind="pattern")
            return set(), True
        if head.text in ("true", "false"):
            if known(st) and core_name(st) != "Bool":
                shown, wanted = diagnostic_types(BOOL, st)
                self.typ("E-TYP-040", f"literal pattern {shown} against {wanted}", head, wanted, shown, "pattern")
            return {head.text}, False
        if name(children(pat)[0]) == "literal":
            if tokens(pat)[0].kind == "DEC" and fx.lowering_allocates("decimal_literal"):
                self.eff.add("alloc", "proved", tokens(pat)[0])
            lt = self.stamp_literal(literal_type(tokens(pat)[0]))
            if known(st):
                a = STRING_VIEW if is_strlit(lt) else lt
                # an integer literal over an arithmetic newtype is read as it, as its range patterns are (9.8, 6.9; X-1404)
                ok, _ = assignable(self.dc, a, self.int_view(st) if tokens(pat)[0].kind == "INT" else st)
                if ok is False and st not in (STRING,):
                    display_0, display_1 = diagnostic_types(a, st)
                    self.typ("E-TYP-040", f"literal pattern {display_0} against {display_1}", head, display_1, display_0, "pattern")
            if core_name(st) == "Bool":
                return {head.text}, False
            return set(), False
        if head.text == "null":
            if known(st) and not isinstance(st, OptionalT):
                self.typ("E-TYP-040", f"`null` pattern against {st.show()}, which is not optional", head, "T?", st.show(), "null", "LANG-06-08")
            return {"null"}, False
        if head.text == "present":
            if known(st) and not isinstance(st, OptionalT):
                self.typ("E-TYP-040", f"`present` pattern against {st.show()}, which is not optional", head, "T?", st.show(), "present", "LANG-06-08")
            inner = st.inner if isinstance(st, OptionalT) else Unknown()
            if not subs:
                return {"present"}, False
            # D-79: `present(0)` covers one present value, not every one; an irrefutable inner pattern covers the case, and
            # refutable ones cover it only together (`present(true)` and `present(false)` over Bool?)
            icov, icatch = self.pattern(subs[0], inner, env, moving)
            if icatch or self.irrefutable(subs[0]) or iv.fault("match-final-dropped"):
                return {"present"}, False
            return {"present/" + c for c in icov}, False
        if head.text in ("success", "failure"):
            inner: Type = Unknown()
            if isinstance(st, Named) and not st.package and st.name == "Outcome" and st.args:
                inner = st.args[0] if head.text == "success" else replace(FAILURE, failures=failure_set(st))
            elif known(st):
                self.typ("E-TYP-040", f"`{head.text}` pattern against {st.show()}, which is not an Outcome", head, "Outcome[T]", st.show(), head.text)
            if not subs:
                return {head.text}, False
            icov, icatch = self.pattern(subs[0], inner, env, moving)      # D-79, as for `present`
            if icatch or self.irrefutable(subs[0]):
                return {head.text}, False
            return {head.text + "/" + c for c in icov}, False
        if head.text == "is":
            ei = 3 if len(ts) > 3 and ts[1].kind == "LOWER" and ts[2].text == "." else 1
            ename = "".join(t.text for t in ts[1:ei+1])
            dyn = st.inner if isinstance(st, LoanT) else st
            if isinstance(dyn, DynamicT):
                return self.dynamic_is_pattern(pat, ts, words, ei, ename, dyn, st, env, moving)
            if known(st) and core_name(st) != "Failure":
                display_0, display_1 = diagnostic_types(st, Named("Failure"))
                self.typ("E-TYP-040", f"`is` pattern against {display_0}, which is not a {display_1}", head, display_1, display_0, "is")
            ed = self.table.get(ename)
            if ed is None or ed.kind != "error":
                self.rec("E-NAM-001", f"`{ename}` is not a declared error", "LANG-04-08", ts[1], {"name": ename, "candidates": self.error_candidates(ename)})
            self.pattern_fields(pat, ed.payload if ed is not None else {}, env, moving, ts[ei], ename)
            if "as" in words:
                env.set(ts[words.index("as") + 1].text, replace(FAILURE, failures=FailureSet(frozenset({ed.as_named().interface_key()}))) if ed is not None else FAILURE, kind="pattern")
            return {ed.as_named().interface_key()} if ed is not None else set(), False
        if head.text == "(":
            items = st.items if isinstance(st, TupleT) else [Unknown()] * len(subs)
            if isinstance(st, TupleT) and len(items) != len(subs):
                self.typ("E-TYP-040", f"tuple pattern of {len(subs)} against {st.show()}", head, st.show(), f"{len(subs)} elements", "pattern")
            elif known(st) and not isinstance(st, TupleT):
                self.typ("E-TYP-040", f"tuple pattern against {st.show()}", head, "a tuple", st.show(), "pattern")
            for p, t in zip(subs, items):
                self.pattern(p, t, env, moving)
            return set(), all(self.irrefutable(p) for p in subs)
        if head.text == "{":
            fields = dict(st.fields) if isinstance(st, RecordT) else {}
            if known(st) and not isinstance(st, RecordT):
                self.typ("E-TYP-040", f"record pattern against {st.show()}", head, "an anonymous record", st.show(), "pattern")
            keys = [t for t in ts if t.kind == "LOWER"]
            for k, p in zip(keys, subs):
                self.pattern(p, fields.get(k.text, Unknown()), env, moving)
            named = {k.text for k in keys}
            self.left_out_drop([(f, fields[f]) for f in sorted(fields) if f not in named], head, "the record pattern")
            return set(), all(self.irrefutable(p) for p in subs)
        if head.kind == "UPPER":
            d = self.decl_of(st)
            if d is not None and d.kind == "enum":
                if head.text not in d.variants:
                    self.rec("E-NAM-001", f"{d.name} has no variant `{head.text}`", "LANG-09-05", head, {"name": head.text, "candidates": sorted(d.variants)})
                    return set(), False
                payload = dict(d.variants[head.text])
                mm = self.recv_subst(st, d)
                covs = self.pattern_fields(pat, {k: self.subst(v, mm) for k, v in payload.items()}, env, moving, head, f"{d.name}.{head.text}", drops_rest=f"the variant pattern `{head.text}`")
                # D-79: a variant is covered by irrefutable payload patterns, or, for a one-field payload, by refutable
                # ones that cover the field's cases together (`Flag(true)` and `Flag(false)`)
                field_pats = self.field_patterns(pat)
                if all(fp is None or self.irrefutable(fp) for fp in field_pats):
                    return {head.text}, False
                if len(payload) == 1 and len(covs) == 1:
                    cov, catch = covs[0]
                    return ({head.text} if catch else {head.text + "/" + c for c in cov}), False
                return set(), False
            if d is not None and d.kind == "class":
                if self.table.get(head.text) is None or self.table.get(head.text).as_named() != d.as_named():
                    self.typ("E-TYP-040", f"pattern {head.text} against {st.show()}", head, st.show(), head.text, "pattern")
                    return set(), False
                self.class_pattern_uses.add((head.line, head.col))
                if not moving:
                    self.rec("E-MAT-002", f"destructuring class {d.name} needs `match move` / `let … = move` (9.8)", "LANG-09-06", head, {"missing_variants": [], "arm_set": d.name})
                if d.has_cleanup:
                    self.rec("E-MAT-002", f"class {d.name} has a cleanup and cannot be destructured", "LANG-09-06", head, {"missing_variants": [], "arm_set": d.name})
                if self.foreign(d):
                    # a class pattern names every field, so like the constructor it needs them all visible here (9.8; D-882)
                    hidden = [f for f, (ft, exp, _) in d.fields.items() if not exp]
                    if hidden:
                        self.rec("E-NAM-004", f"class pattern {d.name}(…) is not usable here: field{'s' if len(hidden) > 1 else ''} {', '.join('`' + h + '`' for h in hidden)} not exported ({d.name} is declared in {d.module})",
                                 "LANG-09-02", head, {"name": d.name, "candidates": hidden})
                mm = self.recv_subst(st, d)
                saved_owner = self.pattern_owner
                if not moving or d.has_cleanup:
                    self.pattern_owner = (False, None)      # the destructure is refused already (E-MAT-002)
                self.pattern_fields(pat, {k: self.subst(v[0], mm) for k, v in d.fields.items()}, env, moving, head, d.name, require_all=True)
                self.pattern_owner = saved_owner
                # D-79: a class destructure always matches only when every field pattern is irrefutable
                return set(), all(fp is None or self.irrefutable(fp) for fp in self.field_patterns(pat))
            if known(st):
                self.typ("E-TYP-040", f"pattern {head.text} against {st.show()}", head, st.show(), head.text, "pattern")
            else:
                for p in find_all(pat, "pattern"):
                    if p is not pat:
                        for b in self.names_in(p):
                            env.set(b, Unknown("pattern binding"), kind="pattern")
            return set(), False
        return set(), False

    def error_candidates(self, ename: str) -> List[str]:
        """The candidates of `is X` where X is no declared error: every error the table holds, as before, but of the
        standard library's failure kinds (fortis.prelude and fortis.host, 10.3; X-1401) only those within two edits
        of X, so a misspelt kind is named and every other record keeps the list it always had (fortis-types
        `error_candidates`)."""
        from names import levenshtein
        return sorted(k for k, v in self.table.decls.items() if v.kind == "error"
                      and (v.module not in ("fortis.prelude", "fortis.host") or levenshtein(ename, v.name) <= 2))

    def dynamic_is_pattern(self, pat, ts, words, ei, ename, dyn, st: Type, env: Env, moving: bool) -> Tuple[Set[str], bool]:
        """DQ1 (X-889, X-894): `is Class` over a `dynamic I` is the checked way out of `dynamic`. It matches when the value
        behind the interface is that class: a non-generic class that implements I. `as p` binds the value as the class,
        owned in a moving match and lent otherwise; field patterns destructure it as a class pattern does (9.8), so they
        need a moving match and name every field. It covers no case of its own: a `_` arm takes the rest."""
        head = ts[0]
        binding = ts[words.index("as") + 1].text if "as" in words else None
        def unbound():
            for fp in self.field_patterns(pat):
                if fp is not None:
                    self.pattern(fp, Unknown(), env, moving)
            if binding is not None:
                env.set(binding, Unknown(), kind="pattern")
            return set(), False
        d = self.table.get(ename)
        if d is None or d.kind != "class":
            what = "is not declared" if d is None else f"is {'an' if d.kind[0] in 'aeiou' else 'a'} {d.kind}"
            self.typ("E-TYP-040", f"`is {ename}` against {dyn.show()}: {ename} {what}; the checked pattern out of `dynamic` names a class (9.8)",
                     head, "a class", ename, "is", "LANG-09-06")
            return unbound()
        if d.type_params:
            self.typ("E-TYP-040", f"`is {ename}` against {dyn.show()}: {ename} is generic, and a `dynamic` value does not carry its type arguments (9.8)",
                     head, "a non-generic class", ename, "is", "LANG-09-06")
            return unbound()
        ct = d.as_named()
        if self.bound_holds(ct, dyn.iface) is False:
            shown, wanted = diagnostic_types(ct, dyn.iface)
            self.typ("E-TYP-040", f"`is {ename}` against {dyn.show()}: {shown} does not implement {wanted}, so no such value is ever one (9.8)",
                     head, wanted, shown, "is", "LANG-09-06")
            return unbound()
        if self.field_patterns(pat) or find(pat, "patternFields") is not None:
            if binding is not None:
                self.rec("E-MAT-002", f"`is {ename}(…) as {binding}` destructures the value, so nothing whole is left to bind: write the fields or `as`, not both (9.8)",
                         "LANG-09-06", head, {"missing_variants": [], "arm_set": d.name})
                return unbound()
            refutable = next((fp for fp in self.field_patterns(pat) if fp is not None and [t.text for t in tokens(fp)] != ["_"]
                              and not (len(tokens(fp)) == 1 and tokens(fp)[0].kind == "LOWER")), None)
            if refutable is not None:
                self.rec("E-MAT-002", f"`is {ename}(…)` against {dyn.show()}: each field binds a name or `_`; test a field in the arm's `when` (9.8)",
                         "LANG-09-06", tokens(refutable)[0], {"missing_variants": [], "arm_set": d.name})
                return unbound()
            self.class_pattern_uses.add((head.line, head.col))
            if not moving:
                self.rec("E-MAT-002", f"destructuring class {d.name} needs `match move` / `let … = move` (9.8)", "LANG-09-06", head, {"missing_variants": [], "arm_set": d.name})
            if d.has_cleanup:
                self.rec("E-MAT-002", f"class {d.name} has a cleanup and cannot be destructured", "LANG-09-06", head, {"missing_variants": [], "arm_set": d.name})
            if self.foreign(d):
                hidden = [f for f, (ft, exp, _) in d.fields.items() if not exp]
                if hidden:
                    self.rec("E-NAM-004", f"class pattern {d.name}(…) is not usable here: field{'s' if len(hidden) > 1 else ''} {', '.join('`' + h + '`' for h in hidden)} not exported ({d.name} is declared in {d.module})",
                             "LANG-09-02", head, {"name": d.name, "candidates": hidden})
            saved_owner = self.pattern_owner
            if not moving or d.has_cleanup:
                self.pattern_owner = (False, None)      # the destructure is refused already (E-MAT-002)
            self.pattern_fields(pat, {k: v[0] for k, v in d.fields.items()}, env, moving, ts[ei], d.name, require_all=True)
            self.pattern_owner = saved_owner
            return set(), False
        if binding is not None:
            env.set(binding, ct, kind="pattern")
        return set(), False

    def wildcard_drop(self, pat, st: Type, tok: Token):
        """A `_` or a bare `otherwise` binds nothing, so in a pattern that owns what it matches (an owning `match`, a
        destructuring `let`) it destroys the value or part it matches: a linear one is lost, E-OBL-001, at the top level
        or nested (9.8: `_` only for non-linear fields; D-976). A `Failure` is discharged there, as an `is` arm without
        `as` discharges it (10.5), so the function must be `recovers` (10.4; D-979), and a catch-all arm over a closed
        type is E-MAT-002 already."""
        owning, reported = self.pattern_owner
        if not owning:
            return
        if known(strip(st)) and core_name(strip(st)) == "Failure":
            self.discharges.append({"line": tok.line, "kind": "wildcard over a failure"})   # discharged: recovers effect (D-979)
            self.eff.add("recovers", "proved", tok)
            return
        if pat is reported or not known(strip(st)) or not self.is_linear(st):
            return
        self.obl_err("E-OBL-001", f"`{tok.text}` matches the linear value {strip(st).show()} and binds nothing, so it is destroyed here without being consumed: bind it to a name and consume it (`_` and `otherwise` discard only non-linear values; 9.8)", tok, f"{tok.line}:{tok.col}", "wildcard pattern")

    def range_pattern(self, rp, st: Type) -> Tuple[Set[str], bool]:
        """A range pattern (9.8, X-517): over the integer types only, with the bounds of a refinement (X-512). An
        empty or inverted range, a bound that does not fold and a bound outside the base's own range are E-MAT-005;
        a range over a scrutinee that is not an integer type is E-TYP-040. A range covers no named case and is never
        a catch-all: interval coverage is computed in match() (X-518)."""
        tok = tokens(rp)[0]
        shown = "".join(t.text for t in tokens(rp))
        st = self.int_view(st)                        # an arithmetic newtype's bounds are read as it (9.8, 6.9; X-1404)
        if known(st) and int_bounds(st) is None:
            self.typ("E-TYP-040", f"range pattern against {st.show()}, which is not an integer type", tok, "an integer type", st.show(), shown)
            return set(), False
        base = core_name(st)
        if base is None or base not in INT_TYPES:
            return set(), False                       # an unknown scrutinee: nothing judges the range against
        lo, hi, why = self.dc.range_of(rp, base)
        full = INT_TYPES[base]
        if why is None:
            for b in (lo, hi):
                if b is not None and not (full[0] <= b <= full[1]):
                    why = f"the bound {b} is outside {base}'s own range [{full[0]}, {full[1]}]"
                    break
        if why is None and (full[0] if lo is None else lo) > (full[1] if hi is None else hi):
            why = "the range is empty"
        if why is not None:
            self.rec("E-MAT-005", f"the range pattern `{shown}` is not well formed: {why}", "LANG-09-05", tok,
                     {"missing_variants": [], "arm_set": st.show()})
        return set(), False

    def pattern_interval(self, pat, st: Type) -> Optional[iv.Interval]:
        """The interval a range pattern matches over the scrutinee type, clipped to the base's own range (9.8), or
        None for every other pattern and for a range the typer has already rejected (E-MAT-005)."""
        if not (children(pat) and name(children(pat)[0]) == "rangePattern"):
            return None
        st = self.int_view(st)
        base = core_name(st)
        if base is None or base not in INT_TYPES:
            return None
        lo, hi, why = self.dc.range_of(children(pat)[0], base)
        full = INT_TYPES[base]
        if why is not None or any(b is not None and not (full[0] <= b <= full[1]) for b in (lo, hi)):
            return None
        low = full[0] if lo is None else lo
        high = full[1] if hi is None else hi
        return (low, high) if low <= high else None

    @staticmethod
    def minus_interval(cur: iv.Interval, cut: iv.Interval) -> Optional[iv.Interval]:
        """The interval `cur` less the values `cut` matches, where one interval can say it (9.8): cutting an end
        trims it, cutting the middle leaves `cur` (the domain has no unions) and a cut covering `cur` leaves
        nothing sayable (None)."""
        lo, hi = cur
        clo, chi = cut
        if clo <= lo and hi <= chi:
            return None
        if clo <= lo:
            return (chi + 1, hi)
        if chi >= hi:
            return (lo, clo - 1)
        return cur

    @staticmethod
    def uncovered(covered: List[iv.Interval], whole: iv.Interval) -> List[iv.Interval]:
        """The intervals of `whole` the covered intervals leave out, ascending (9.8, X-518)."""
        out: List[iv.Interval] = []
        cur = whole[0]
        for lo, hi in sorted(covered):
            if hi < cur:
                continue
            if lo > cur:
                out.append((cur, min(lo - 1, whole[1])))
            cur = max(cur, hi + 1)
            if cur > whole[1]:
                return out
        if cur <= whole[1]:
            out.append((cur, whole[1]))
        return out

    def let_refutable(self, pat, st: Type):
        """The first part of a `let` pattern that can fail to match a value of `st`, or None (5.1; D-243). A `let`
        destructures a class, tuple or record, so a variant, a literal, a range (9.8), `null`, `present(…)`,
        `success(…)`, `failure(…)` or `is …` pattern is refutable at any depth; `_` and a name always match. A
        pattern the typer has already rejected against its type is left to that record."""
        ts = direct_tokens(pat)
        subs = [c for c in children(pat) if name(c) == "pattern"]
        if not ts:
            if children(pat) and name(children(pat)[0]) == "rangePattern":
                return pat                            # a range pattern can fail to match (9.8; E-MAT-004)
            return pat if children(pat) and name(children(pat)[0]) == "literal" else None
        head = ts[0]
        if head.text in ("_", "otherwise") or (len(ts) == 1 and head.kind == "LOWER"):
            return None
        if head.text == "(":
            items = list(st.items) if isinstance(st, TupleT) else [Unknown()] * len(subs)
            return next((r for r in (self.let_refutable(p, t) for p, t in zip(subs, items)) if r is not None), None)
        if head.text == "{":
            fields = dict(st.fields) if isinstance(st, RecordT) else {}
            keys = [t for t in ts if t.kind == "LOWER"]
            return next((r for r in (self.let_refutable(p, fields.get(k.text, Unknown())) for k, p in zip(keys, subs)) if r is not None), None)
        if head.kind == "UPPER":
            d = self.decl_of(st)
            if d is None or (d.kind == "class" and d.name != head.text):
                return None
            if d.kind != "class":
                return pat if d.kind == "enum" else None
            mm = self.recv_subst(st, d)
            pfn = find(pat, "patternFields")
            for pf in [c for c in children(pfn) if name(c) == "patternField"] if pfn is not None else []:
                pts = direct_tokens(pf)
                sub = find(pf, "pattern")
                if sub is None:
                    continue
                named = len(pts) > 1 and pts[0].kind == "LOWER" and pts[1].text == ":" and pts[0].text in d.fields
                r = self.let_refutable(sub, self.subst(d.fields[pts[0].text][0], mm) if named else Unknown())
                if r is not None:
                    return r
            return None
        return pat

    def field_patterns(self, pat) -> List:
        """The pattern of each field of a variant or class pattern (None for a field written without one)."""
        pfs = find(pat, "patternFields")
        return [find(pf, "pattern") for pf in children(pfs) if name(pf) == "patternField"] if pfs is not None else []

    def pattern_fields(self, pat, fields: Dict[str, Type], env: Env, moving: bool, tok: Token, label: str, require_all=False, drops_rest: Optional[str] = None) -> List[Tuple[Set[str], bool]]:
        """Bind each field pattern; return each typed field pattern's (covered cases, is catch-all) in order (D-79). With
        `drops_rest` (a variant pattern), each payload field the pattern leaves out is matched by `_` (9.8; D-986)."""
        covs: List[Tuple[Set[str], bool]] = []
        pfn = find(pat, "patternFields")
        pfs = [c for c in children(pfn) if name(c) == "patternField"] if pfn is not None else []    # its own, not a nested pattern's
        names_ = list(fields)
        seen = set()
        for i, pf in enumerate(pfs):
            ts = direct_tokens(pf)
            sub = find(pf, "pattern")
            if ts and ts[0].kind == "LOWER" and len(ts) > 1 and ts[1].text == ":":
                fname = ts[0].text
                if fname not in fields:
                    self.rec("E-NAM-001", f"{label} has no field `{fname}`", "LANG-09-05", ts[0], {"name": fname, "candidates": names_})
                    continue
            else:
                if require_all:
                    self.typ("E-TYP-130", f"class destructure of {label} names every field", tokens(pf)[0], "field: pattern", "positional", label, "LANG-09-06")
                if i >= len(names_):
                    self.typ("E-TYP-130", f"{label} has {len(names_)} payload field{'s' if len(names_) != 1 else ''}", tokens(pf)[0], f"{len(names_)}", f"{i + 1}", label, "LANG-09-05")
                    continue
                fname = names_[i]
            seen.add(fname)
            covs.append(self.pattern(sub, fields[fname], env, moving))
        if require_all:
            missing = [f for f in names_ if f not in seen]
            if missing:
                self.typ("E-TYP-050", f"destructure of {label} lacks field{'s' if len(missing) > 1 else ''} {', '.join(missing)}", tok, ", ".join(missing), "absent", label, "LANG-09-06")
        if drops_rest is not None:
            self.left_out_drop([(f, fields[f]) for f in names_ if f not in seen], tok, drops_rest)
        return covs

    def left_out_drop(self, rest: List[Tuple[str, Type]], tok: Token, what: str):
        """A payload or record field that a variant or record pattern leaves out (a bare `Has`, `Both(a: a)`, `{ n: n }`)
        is matched by `_` (9.8, X-876; D-986): in a pattern that owns what it matches it is destroyed, so a linear one is
        E-OBL-001 and a `Failure` is discharged, adding `recovers` (10.4; D-979), as `_` written out would be."""
        if not self.pattern_owner[0]:
            return
        for fname, ft in rest:
            s = strip(ft)
            if not known(s):
                continue
            if core_name(s) == "Failure":
                self.discharges.append({"line": tok.line, "kind": "left-out failure field"})   # discharged: recovers effect (D-986)
                self.eff.add("recovers", "proved", tok)
            elif self.is_linear(ft):
                self.obl_err("E-OBL-001", f"{what} leaves out the linear field `{fname}` ({s.show()}), so it is destroyed here without being consumed: a left-out field is matched by `_`; name it in the pattern and consume it (9.8)", tok, f"{tok.line}:{tok.col}", fname)

    def names_in(self, pat) -> List[str]:
        out = []
        ts = direct_tokens(pat)
        words = [t.text for t in ts]
        if "as" in words:
            out.append(ts[words.index("as") + 1].text)
        if words and words[0] == "otherwise" and len(ts) >= 3:
            out.append(ts[2].text)
        if len(ts) == 1 and ts[0].kind == "LOWER" and ts[0].text != "_":
            out.append(ts[0].text)
        for sub in find_all(pat, "pattern"):
            if sub is not pat:
                out += self.names_in(sub)
        return out

    def if_expr(self, node, env: Env, expected) -> Type:
        results: List[Tuple[Type, Token]] = []
        entry = self.facts.copy()               # before the conditions' effects (as both checkers keep it)
        self.arm_loans.append([])
        self.arm_owned.append(False)
        entry_frame = dict(self.own.captured)
        frames: List[dict] = []
        ends = self.if_expr_paths(node, env, expected, results, frames)
        handed = self.arm_loans.pop()
        owned = self.arm_owned.pop()
        # D-76: each branch runs from its condition's state, and the expression's value comes from one of them; the state
        # after is the join of the branches that complete, never the last branch walked
        self.facts = Facts.join_all(ends) if ends else entry.copy()
        self.own.captured = self.frame_meet(frames) if frames else entry_frame   # the observation frame too (13; D-1823)
        self.take_handed(node, handed)          # the branches' loans go to the expression's consumer (7.3; D-355)
        res = self.unify_branches(results, "if-expression branch", expected)
        self.note_owned_part(node, res, owned)  # a branch's own value beside a lent one (7.9; D-389)
        return res

    def if_expr_paths(self, node, env: Env, expected, results, frames: List[dict]) -> List[Facts]:
        """Walk an if-expression's branches, each from the state its condition gives; return the end states of those
        that complete (D-76), and add their observation frames to `frames` (13; D-1823)."""
        ends: List[Facts] = []
        nxt = self.facts                       # the state the next block starts from
        other = self.facts                     # the state when every condition so far was false
        other_frame = dict(self.own.captured)  # the frame then: a branch does not see another's captures
        has_else = False
        for c in children(node):
            if isinstance(c, Token):
                if c.text == "else":
                    has_else = True
                continue
            if name(c) == "expr":
                self.facts = other
                self.own.captured = dict(other_frame)
                nxt, other, _ = self.condition_states(c, env)
                other_frame = dict(self.own.captured)
            elif name(c) == "block":
                self.facts = nxt
                self.own.captured = dict(other_frame)
                self.ctx.append("ifexpr")
                self.arm_types.append([])
                self.exit_frames.append((self.depth, []))
                self.give_captures.append([])
                self.branch_expected.append(expected)
                self.walk_block(c, env)
                self.branch_expected.pop()
                gives = self.arm_types.pop()
                _, gave = self.exit_frames.pop()
                frames += self.give_captures.pop()
                self.ctx.pop()
                falls = not self.terminates(c)             # D-76: an early `give` does not stop the branch falling through
                if falls:
                    self.typ("E-TYP-110", "if-expression branch does not end in `give`", tokens(c)[0], "give value", "no give", "if expression", "LANG-05-05")
                results += gives
                ends += gave                               # D-76: the state at every `give`, an early one included
                if falls:
                    ends.append(self.facts)
                    frames.append(dict(self.own.captured))
                nxt = other
            elif name(c) == "ifExpr":
                self.facts = other
                self.own.captured = dict(other_frame)
                sub: List[Tuple[Type, Token]] = []
                ends += self.if_expr_paths(c, env, expected, sub, frames)
                results.append((self.unify_branches(sub, "if-expression branch", expected), tokens(c)[0]))
        if not has_else:
            ends.append(other)
            frames.append(other_frame)
        return ends

    def condition(self, expr, env: Env):
        t = strip(self.infer(expr, env))
        if not known(t):
            return
        if core_name(t) != "Bool" or isinstance(t, OptionalT):
            tk = tokens(expr)[0]
            shown, wanted = diagnostic_types(t, BOOL)
            self.typ("E-TYP-010", f"condition has type {shown}, not {wanted}", tk, wanted, shown, " ".join(x.text for x in tokens(expr)[:6]), "LANG-05-03")

    # ---- statements (5) -----------------------------------------------------------------
    def walk_block(self, block, env: Env):
        e = Env(env)
        self.depth += 1
        n_deferred = len(self.deferred)
        n_bodies = len(self.defer_bodies)
        stmts = [c for c in children(block) if name(c) == "statement"]
        for i, st in enumerate(stmts):
            self.block_rest = stmts[i + 1:]          # what runs after a `defer` registered here, before it (D-75)
            if not self.inert_statement(st):
                self.drop_risk(None)
            frame = self.drops
            if frame is not None:
                frame["stack"].append({key for key, _ in self.own.cleanups.values()})
            outer_tag = self.begin_statement()
            try:
                self.statement(st, e)
            finally:
                if frame is not None:
                    frame["stack"].pop()
            self.end_statement(outer_tag)         # the statement's temporaries are destroyed at its end (7.9; R28)
            self.temporaries_escape(st)
            self.own.end_statement()
            self.pending = None
            self.carried = []
        if not self.terminates(block):
            self.deferred_cancellation(self.depth, tokens(block)[-1], e)
        # D-75: the block's deferred bodies run at its exit, last registered first
        for _, blk in reversed(self.defer_bodies[n_bodies:]):
            self.deferred_effects(self.facts, blk)
            self.merge_deferred_captures(self.own.captured, blk)   # their captures too (13; D-1449)
        del self.defer_bodies[n_bodies:]
        if not self.terminates(block):
            self.report_open(self.depth, "at the end of the block")
        else:
            for p, (tok, d) in list(self.own.obligations.items()):
                if d >= self.depth:
                    del self.own.obligations[p]
            for p, (_, d) in list(self.own.cleanups.items()):
                if d >= self.depth:
                    del self.own.cleanups[p]      # every path left the block through an exit that charged it (X-822)
        self.own.end_block(self.depth)
        del self.deferred[n_deferred:]           # the block's defers have run at its exit (12.1)
        self.guards = [g for g in self.guards if g[1] < self.depth]
        self.depth -= 1

    def statement(self, st, env: Env):
        inner = children(st)[0]
        n = name(inner)
        if n is None:
            self.bare_statement(st, env)
            return
        if n == "letStmt":
            self.let(inner, env)
        elif n == "assignStmt":
            self.assign(inner, env)
        elif n == "ifStmt":
            self.if_statement(inner, env)
        elif n == "whileStmt":
            blk = find(inner, "block")
            self.widen(blk)
            cond = find(inner, "expr")
            self.ctx.append("whilecond")              # the condition is evaluated on every iteration (11.6 counts it as the loop)
            yes, no, _ = self.condition_states(cond, env)
            self.ctx.pop()
            self.facts = yes
            breaks = self.loop_body(inner, blk, env, cond=cond)
            # D-72: the loop ends when the condition is false or at a `break` that targets it, with the state there
            self.facts = Facts.join_all([no] + breaks)
        elif n == "loopStmt":
            self.widen(find(inner, "block"))
            self.loop_body(inner, find(inner, "block"), env, exits_at_header=False)
        elif n == "forStmt":
            self.for_stmt(inner, env)
        elif n == "deferStmt":
            self.defer_stmt(inner, env)
        elif n == "scopeStmt":
            pool_placement.note_scope(self)
            e = Env(env)
            sname = direct_tokens(inner)[1].text
            e.set(sname, Named("Scope"), mutable=True, kind="mut")   # a scope handle (12.5)
            self.scope_depths.append((sname, self.depth + 1))
            self.walk_block(find(inner, "block"), e)
            self.scope_depths.pop()
        elif n == "captureStmt":
            self.capture_stmt(inner, env)
        elif n == "recordStmt":
            self.record_stmt(inner, env)
        elif n == "recordStmt_old":
            al = find(inner, "argList")
            if al is not None:
                self.infer(al, env)
        elif n == "expectStmt":
            if not self.in_test_code:
                # `expect` is test code (14; D-414): outside a `test` or `property` body it has no meaning
                self.typ("E-TYP-120", "`expect` outside a `test` or `property` body: it is test code, with no meaning in production code (14)", tokens(inner)[0], "a test or property body", self.current_label or "a function body", "expect", "LANG-14-04")
            words = [t.text for t in direct_tokens(inner)]
            if "fails" in words:
                self.expect_failure(inner, env)
            elif words[-3:-1] == ["matches", "snapshot"]:
                self.snapshot_value(inner, env)
            else:
                self.condition(find(inner, "expr"), env)
        elif n == "exprStmt":
            self.expr_statement(inner, env)
        elif n == "block":
            self.walk_block(inner, env)
        else:
            for c in children(inner):
                if name(c) == "expr":
                    self.infer(c, env)

    def snapshot_value(self, inner, env: Env):
        """`expect value matches snapshot "name"` compares a `String`, a `List[String]` (its lines joined by `\\n`) or a
        `Displayable` value's display text (14, X-859); anything else is E-TYP-040. The value is read, not consumed."""
        e = find(inner, "expr")
        tk = tokens(e)[0]
        t = concrete(strip(self.infer(e, env)))
        kind = snapshot_kind(t)
        if kind is None and known(t):
            if self.bound_holds(t, Named("Displayable")) is False:
                self.rec("E-TYP-040", f"a snapshot compares a String, a List[String] or a Displayable value; `{source_text(e)}` has type {t.show()} (14)", "LANG-14-07", tk,
                         {"expected_type": "String, List[String] or Displayable", "actual_type": t.show(), "primary_span": source_text(e)})
                kind = "invalid"
            else:
                kind = "display"
                display = self.operation_summary(t, "display", tk)
                self.eff.imports(display, tk)
                self.instantiate_terms(display, {}, tk)
        self.snapshot_kinds[(tokens(inner)[0].line, tokens(inner)[0].col)] = kind or "display"

    def temporaries_escape(self, st):
        """A future that keeps a loan of a temporary argument may not outlive it (12.3): the temporary ends with its
        statement (5.7), so a statement that binds, assigns, returns or gives such a future is rejected (D-31)."""
        # A nested statement ends only its own temporaries, not a surrounding match scrutinee's.
        ts = tokens(st)
        if ts:
            self.temporary_borrows = [t for t in self.temporary_borrows if not (ts[0].line, ts[0].col) <= (t.line, t.col) <= (ts[-1].line, ts[-1].col)]
        temps, self.carried_temps = self.carried_temps, []
        if not temps:
            return
        first = children(st)[0]
        n = name(first)
        words = [t.text for t in direct_tokens(st)]
        if n in ("letStmt", "assignStmt") or (n is None and words and words[0] in ("return", "give")):
            self.temporaries_kept(temps)

    def temporaries_kept(self, temps):
        for tok, _ in temps:
            self.own_err("E-OWN-051", "this argument is a temporary that ends with the statement, but the future that borrows it outlives the statement: bind it first, or take the parameter `owned` (12.3, 5.7)", tok, tok.text, "loan of a temporary kept by a future", "LANG-07-04")

    def widen(self, block):
        """At a loop header every place assigned or exclusively accessed in the body has its declared interval (6.3)."""
        for p in self.assigned_places(block):
            self.facts.invalidate(p)

    def if_statement(self, inner, env: Env):
        conds = [c for c in children(inner) if name(c) == "expr"]
        blocks = [c for c in children(inner) if name(c) == "block"]
        has_else = len(blocks) > len(conds)
        entry = self.facts.copy()               # before the conditions' effects (as both checkers keep it)
        ends: List[Facts] = []
        own_ends: List[Owners] = []
        own_entry = self.own
        fall = self.facts
        own_fall = own_entry
        for i, (cond, blk) in enumerate(zip(conds, blocks)):
            self.facts = fall
            self.own = own_fall.copy()
            pre = self.facts.copy()
            self.condition(cond, env)
            own_after_cond = self.own.copy()
            self.facts = pre
            yes, no, exact = self.narrow(cond, env)        # the condition's effects, applied once, are in both states
            self.facts = yes
            null_test = self.linear_null_test(cond, env)
            if null_test is not None and null_test[1] == "==":
                self.discharge_absent(null_test[0], cond)
            self.walk_block(blk, env)
            diverges = self.terminates(blk)
            if not diverges:
                ends.append(self.facts)
                own_ends.append(self.own)
            fall = no                                      # D-73: the false path keeps the condition's effects
            own_fall = own_after_cond
            if null_test is not None and null_test[1] == "!=":
                kept, self.own = self.own, own_fall.copy()
                self.discharge_absent(null_test[0], cond)
                own_fall, self.own = self.own, kept
        if has_else:
            self.facts = fall
            self.own = own_fall.copy()
            self.walk_block(blocks[-1], env)
            if not self.terminates(blocks[-1]):
                ends.append(self.facts)
                own_ends.append(self.own)
        else:
            ends.append(fall)              # the diverging-branch rule: the rest of the block sees the negation
            own_ends.append(own_fall)
        if not ends:
            self.facts = entry.copy()
            self.own = own_fall
            return
        joined = ends[0]
        for f in ends[1:]:
            joined = joined.join(f)
        self.facts = joined
        oj = own_ends[0]
        for o in own_ends[1:]:
            oj = oj.join(o)
        self.own = oj
        self.report_half()

    def linear_null_test(self, cond, env: Env) -> Optional[Tuple[str, str]]:
        """(binding, `==` or `!=`) when the condition is exactly a null test of a local binding of a linear optional that
        is still owed, else None (Q58, the owner's answer A of 9 December 2026; X-1400): on the path where it is null
        the optional holds nothing, so that path consumes it (10.1). fortis-types' `linear_null_test` is the same."""
        e = known_keys.peel(cond)
        if e is None or name(e) != "equalityExpr":
            return None
        kids = children(e)
        if len(kids) != 3 or not isinstance(kids[1], Token) or kids[1].text not in ("==", "!="):
            return None
        is_null = lambda k: [t.text for t in tokens(k) if t.kind != "NL"] == ["null"]
        side = kids[0] if is_null(kids[2]) else kids[2] if is_null(kids[0]) else None
        p = self.path_of_expr(side) if side is not None else None
        if p is None or "." in p or p not in self.own.obligations:
            return None
        t = env.get(p)
        if t is None or not isinstance(strip(t), OptionalT) or not self.is_linear(t):
            return None
        return p, kids[1].text

    def discharge_absent(self, path: str, cond):
        """The path on which the owed optional `path` is null consumes it: nothing is left to consume (Q58). The binding
        stays initialised, so a program that consumed it there anyway (`move o ?? fallback`), accepted before, still is."""
        self.consume(path)

    def expr_statement(self, inner, env: Env):
        e = children(inner)[0]
        m = find(e, "matchExpr")
        # a match used as a statement: arms are blocks or Void expressions
        if m is not None and name(children(e)[0]) == "outcomeExpr" and len(tokens(e)) and tokens(e)[0].text == "match":
            self.match(m, env, None, as_statement=True)
            return
        if self.log_statement(inner, env):
            return
        t = self.infer(e, env)
        if self.is_linear(t) and self.path_of_expr(e) is None:
            self.hand_on(e)                          # reported here, as the statement's own result (R28)
            self.obl_err("E-OBL-001", f"the {strip(t).show()} produced here is dropped at the end of the statement; consume it (or fail, or recover, catch, match, bind it)", tokens(e)[0], f"{tokens(e)[0].line}:{tokens(e)[0].col}", "statement result")
            # in a `try` function an outcome statement propagates its failure: ` or fail` after it, and `discard` before
            # one whose success value is not Void (10.1; fortisc's correction, D-1895)
            s, t0 = strip(t), tokens(e)[0]
            last = [x for x in tokens(e) if x.kind != "NL"][-1]
            if self.in_try and not self.defer_depth and isinstance(s, Named) and not s.package and s.name == "Outcome" and "lambda" not in self.ctx and last.line == t0.line:
                end = last.col + len(last.text)
                edits = [{"file": self.dc.file, "line": last.line, "column": end, "end_line": last.line, "end_column": end, "replacement": " or fail"}]
                if s.args and s.args[0] != VOID:
                    edits.append({"file": self.dc.file, "line": t0.line, "column": t0.col, "end_line": t0.line, "end_column": t0.col, "replacement": "discard "})
                self.records[-1]["correction"] = {"kind": "propagate the failure", "edits": edits}
        elif known(strip(t)) and strip(t) not in (VOID, NEVER) and not self.is_linear(t) and find(e, "matchExpr") is None and not self.ignorable_call(e):
            # each statement's own record, two on one line included (an if-expression's branches without `give`): its
            # correction edits its own span (5.5; D-2083, as D-2053)
            t0 = tokens(e)[0]
            r = self.dc.rec("E-TYP-140", f"the value of this statement ({strip(t).show()}) is unused: write `discard` to drop it (5.5)", "LANG-05-08", t0,
                            {"expected_type": "Void or `discard`", "actual_type": strip(t).show(), "primary_span": "expression statement"}, distinct=True)
            r["correction"] = {"kind": "discard the value", "edits": [{                # fortisc's correction (D-1403, D-1895)
                "file": self.dc.file, "line": t0.line, "column": t0.col, "end_line": t0.line, "end_column": t0.col, "replacement": "discard "}]}

    def expect_failure(self, node, env):
        """An outcome assertion consumes the outer outcome before implied propagation (14, X-771)."""
        expr = tree_mod.child(node, "expr")
        self.mark_consumed(expr)
        ops = region_operators(expr)
        if ops: self.regions.append({"ops": ops, "checked": []})
        try:
            t = strip(self.infer(expr, env))
            self.hand_on(expr)                      # the failure expectation consumes the outcome (14; R28)
        finally:
            region = self.regions.pop() if ops else None
        if region is not None and region["checked"]: t = Named("Outcome", (t,), failures=self.region_failures(region["checked"]))
        tok = tokens(expr)[0]
        if not (isinstance(t, Named) and not t.package and t.name == "Outcome" and t.args):
            self.typ("E-TYP-040", "`expect ... fails` requires a resolved Outcome", tok, "Outcome", t.show(), "failure expectation", "LANG-14-02")
        else:
            # A success must be droppable too: an assertion must not silently lose a linear success value.
            if self.is_linear(t.args[0]):
                self.typ("E-TYP-040", "a failure expectation cannot discard a linear success value; match the outcome", tok, "Outcome with a non-linear success", t.show(), "failure expectation", "LANG-14-02")
            path = self.path_of_expr(expr)
            self.consume(path)
            if path is not None:
                self.use_place(path, tok, "move", env)
                self.own.move(path)
        tr = tree_mod.child(node, "typeRef")
        if tr is not None:
            error = self.dc.resolve_type(self.dc.type_of_ref(tr))
            if error is not None and (error.kind != "error" or tree_mod.child(tr, "typeArgs") is not None or tree_mod.child(tr, "refinement") is not None):
                self.typ("E-TYP-040", "a failure expectation names an error declaration", tokens(tr)[0], "error declaration", error.kind, "failure expectation", "LANG-14-02")

    def test_region(self, node) -> set:
        """The operators of a checked region that a test body's arithmetic starts here (14, 6.4; X-345): integer
        arithmetic not already inside a region (the left operand of `or` or `catch` is C's own), outside lambdas."""
        if not self.test_body or isinstance(node, Token):
            return set()
        n, kids = name(node), children(node)
        root = (n in ARITH_RULES and len(kids) > 1) or (n == "unaryExpr" and len(kids) == 2 and isinstance(kids[0], Token) and kids[0].text == "-")
        if not root:
            return set()
        ops = region_operators(node)
        if not ops or (self.regions and ops & self.regions[-1]["ops"]):
            return set()
        return ops

    def mark_consumed(self, node):
        """The single-child chain under a consuming operand: a call there keeps its outcome in a test body (14)."""
        n = node
        while n is not None and not isinstance(n, Token):
            self.consumed_ops.add(id(n))
            kids = children(n)
            if name(n) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
                n = kids[1]                              # through parentheses: `(f()) or fail`
                continue
            n = kids[0] if len(kids) == 1 else None

    def implied_or_fail(self, node, t: Type, env: Env) -> Type:
        """In a `test` or `property` body, a call of a fallible function that nothing consumes is that call followed
        by `or fail` (14, LANG-14-03; X-345): it has its success type, and a failure fails the test."""
        tok = call_name_token(node)
        if tok is None:
            return t
        return self.unwrap_call(tok, t, env, self.path_of_expr(node))

    def unwrap_call(self, tok: Token, t: Type, env: Env, path: Optional[str] = None) -> Type:
        """The implied `or fail` of a test body's call named at `tok` (14): its success type, when the call fails."""
        s = strip(t)
        if not (self.test_body and isinstance(s, Named) and not s.package and s.name == "Outcome" and s.args):
            return t
        sig = self.call_sigs.get((tok.line, tok.col))
        if sig is not None and "try" not in sig.modifiers:
            return t                                  # a function that returns an Outcome it built is not a failing call
        self.consume(path)
        self.eff.fails_with(failure_set(s), tok)
        self.unwind_point(tok, "or fail", env)
        if self.defer_depth:
            self.def_err("E-DEF-001", "a failing call inside a deferred block: there is no outcome to propagate to (12.1)", tok, "or fail")
        self.implied_fails.append((tok.line, tok.col))
        return s.args[0]

    def log_statement(self, inner, env: Env) -> bool:
        """`log.info(m)`, `log.warn(m)`, `log.error(m)` (13, LANG-13-04; X-345): one `StringView` message, the `io`
        effect like `report` and no authority. `log` is the statement only where it names nothing in scope."""
        lc = log_call(inner)
        if lc is None or env.lookup("log") is not None or self.table.get("log") is not None:
            return False
        _, level, al = lc
        if level.text not in LOG_LEVELS:
            return True                             # the names layer reports the level (E-NAM-001)
        self.eff.add("io", "proved", level)           # the diagnostic plane, as `report` (10.6, 11.6)
        if fx.lowering_allocates("diagnostic_log"):
            self.eff.add("alloc", "proved", level)
        args = self.arg_nodes(al)
        if not self.log_arguments_shape(args, level, f"log.{level.text}", env):
            return True
        ae = self.arg_expr(args[0])
        t = self.infer(ae, env, expected=STRING_VIEW)
        self.expect(t, STRING_VIEW, tokens(ae)[0], f"the message of `log.{level.text}`")
        self.log_fields(args[1:], env)
        return True

    def log_arguments_shape(self, args, tok: Token, callee: str, env: Env) -> bool:
        """One message, then named fields (13; Q8, X-889), the one rule for the `log` statement and a `Logger`'s
        methods (X-902, X-907): otherwise one `E-TYP-040` naming the callee, and every argument is still typed."""
        if args and not any(t.text in (":", "...") for t in direct_tokens(args[0])) and all(
                [t.text for t in direct_tokens(a)][1:2] == [":"] for a in args[1:]):
            return True
        self.typ("E-TYP-040", f"`{callee}` takes one message, then named fields (`name: value`)", tok, "one StringView argument", f"{len(args)} arguments", callee)
        for a in args:
            self.infer(self.arg_expr(a), env)
        return False

    def log_fields(self, args, env: Env):
        """A log record's named fields, after its message (13; Q8, X-889, X-907): each typed left to right, each name
        once, each type Encodable (a view judged as what it views), so a secret is never a field at any depth. A
        `fail` has type `Never`, which stands where any type is expected (5.4): no value reaches the record (D-1921)."""
        seen = set()
        for a in args:
            ftok = direct_tokens(a)[0]
            ft = self.infer(self.arg_expr(a), env)
            if ftok.text in seen:
                self.typ("E-TYP-040", f"log field `{ftok.text}` is given twice", ftok, "distinct field names", ftok.text, ftok.text)
            seen.add(ftok.text)
            ft = concrete(strip(ft))
            never = ft == NEVER and self.dc.is_core_type(ft)
            if known(ft) and not never and not (self.dc.encodable(self.log_field_owned(ft)) and self.dc.proves_interface(self.log_field_owned(ft), "Encodable")):
                shown = ft.show()
                self.rec("E-TYP-090", f"log field `{ftok.text}: {shown}` is not Encodable; a secret, an authority, a loan, a resource, a closure, a future or a task is never a log field (13)",
                         "LANG-13-04", ftok, {"expected_type": "Encodable", "actual_type": shown, "primary_span": ftok.text})

    @staticmethod
    def log_field_owned(t: Type) -> Type:
        """A log field's type as the record encodes it (13, Q8): a view encodes as the value it views, so a
        `StringView`, `BytesView` or `ListView[T]` field is judged as `String`, `Bytes` or `List[T]`."""
        if isinstance(t, Named) and not t.package and t.name in ("StringView", "BytesView", "ListView"):
            return Named({"StringView": "String", "BytesView": "Bytes", "ListView": "List"}[t.name], t.args)
        return t

    def ignorable_call(self, e) -> bool:
        """The statement is a direct call of a function declared `@ignorable` (5.5, the prelude's aspect): the callee's
        declaring module resolved the name to the core aspect (`Sig.ignorable`; D-314), whatever it names here."""
        tok = call_name_token(e)
        if tok is None:
            return False
        sig = self.call_sigs.get((tok.line, tok.col))
        return sig is not None and sig.ignorable is not None

    def check_ignorable(self, sig: Sig, label: str):
        """`@ignorable` on a function whose result is linear is rejected (5.5, 11.8): a linear value is never dropped."""
        if sig.ignorable is None:
            return
        mods = self.expanded_mods(sig)
        if "try" in mods or "async" in mods or self.is_linear(sig.ret):
            what = "a `try` function's result is an Outcome" if "try" in mods else "an `async` function's result is a Future" if "async" in mods else f"{strip(sig.ret).show()} is linear"
            self.asp_err(f"@ignorable on {label}: {what}, and a linear result can never be dropped (5.5)", sig.ignorable, "a non-linear result", strip(sig.ret).show(), "ignorable")

    def bare_statement(self, st, env: Env):
        ts = direct_tokens(st)
        word = ts[0].text
        e = next((c for c in children(st) if name(c) == "expr"), None)
        if self.defer_depth and word in ("return", "give", "break", "continue"):
            self.def_err("E-DEF-001", f"`{word}` inside a deferred block: a defer cannot alter the enclosing function's outcome or leave the block (12.1)", ts[0], word)
            last = [x for x in tokens(st) if x.kind != "NL"][-1]
            if last.line == ts[0].line:               # fortisc's correction (D-1895)
                self.records[-1]["correction"] = {"kind": "remove the statement from the deferred block", "edits": [{
                    "file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": last.line,
                    "end_column": last.col + len(last.text), "replacement": ""}]}
            if e is not None:
                self.infer(e, env)
            return
        if word == "return":
            if e is not None:
                self.pending = None
                local = self.returned_local(e, env)
                if local is not None:
                    self.in_marker = True              # its read is the move below, as in `return move x`
                recording = self.lends_result(self.ret_type)   # the parts of a `from` result are judged by their types (D-381)
                try:
                    t = self.infer(e, env, expected=self.ret_type)
                finally:
                    if local is not None:
                        self.in_marker = False
                # Judge the checked result, with its return expectation. A second, uncontextualised
                # inference loses Outcome.failure's type argument and repeats ownership/effect work (D-1500).
                if self.scope_depths and core_name(strip(t)) == "Task":
                    self.rec("E-ASY-001", f"a Task leaves scope `{self.scope_depths[-1][0]}` through this return: a task is awaited inside its scope or detached (12.5)", "LANG-12-04", ts[0], {"offending_statement": "return", "rule_reference": "12.5"})
                if local is not None:
                    if self.is_bearing(t):
                        # X-345: `return x` of a local `let` binding is `return move x` (7.4, 7.5)
                        self.use_place(local, tokens(e)[0], "move", env)
                        self.pending = (local, "move", tokens(e)[0])
                    else:
                        self.use_place(local, tokens(e)[0], "read", env)
                self.consume(self.path_of_expr(e))
                self.hand_on(e)                          # the caller takes the value (R28)
                self.note_future_return(t)
                if self.ret_type is not None:
                    self.expect_value(self.fine_type(e, t), self.ret_type, e, "returned value", returned=True)
                    self.loan_into_owned(t, self.ret_type, tokens(e)[0], "the returned value")
                    self.owned_into_lent(t, self.ret_type, e, env)
                if recording:
                    self.node_types = None
                self.check_returned_loans(e, t, env, "return")
            elif self.ret_type is not None and known(self.ret_type) and self.ret_type != VOID:
                display_0, display_1 = diagnostic_types(self.ret_type, Named("Void"))
                self.typ("E-TYP-040", f"bare `return` in a function returning {display_0}", ts[0], display_0, display_1, "return", "LANG-05-05")
            if "lambda" not in self.ctx:
                # the success edge leaves after the returned expression, with what its branches capture (13; D-1447)
                self.obs_exit("success", ts[0], f"the return at line {ts[0].line}")
            self.deferred_cancellation(0, ts[0], env, t if e is not None else None)
            self.leave_flight(ts[0], "return", env)      # the operands in flight in every statement it leaves (D-935)
            self.linear_loop_exit(0, ts[0], "return")
            self.report_open(0, "at this return")
            return
        if word == "give":
            self.pending = None
            t = self.branch_infer(e, env)
            self.hand_on(e)                               # the expression takes the value (R28)
            handed = self.handed_on(e, t)                 # the loans the value carries out of the branch (7.3; D-355)
            owned = self.owns_value(e, t, env) or self.has_owned_part(e)
            self.branch_value(e, t, "give")
            target_ctx = next((c for c in reversed(self.ctx) if c != "loop"), None)
            if target_ctx not in ("arm", "ifexpr"):
                self.typ("E-TYP-120", "`give` outside a match arm or if-expression branch" + (" (a catch block ends with `recover`)" if self.ctx and self.ctx[-1] == "catch" else ""), ts[0], "a match arm or if-expression branch", self.ctx[-1] if self.ctx else "function body", "give", "LANG-05-05")
                return
            self.arm_types[-1].append((t, tokens(e)[0]))
            self.arm_loans[-1] += handed
            self.arm_owned[-1] = self.arm_owned[-1] or owned
            if self.exit_frames:
                d, states = self.exit_frames[-1]
                self.linear_loop_exit(d, ts[0], "give")
                self.deferred_cancellation(d + 1, ts[0], env, t)
                self.report_open(d + 1, "at this give")
                states.append(self.cleanup_state(d))      # D-76: the expression's value leaves from here
                self.give_captures[-1].append(self.frame_at_exit(d + 1))   # and the frame it leaves with (13; D-1823)
            return
        if word == "recover":
            self.pending = None
            t = self.branch_infer(e, env)
            self.hand_on(e)                               # the catch expression takes the value (R28)
            handed = self.handed_on(e, t)
            owned = self.owns_value(e, t, env) or self.has_owned_part(e)
            self.branch_value(e, t, "recover")
            target_ctx = next((c for c in reversed(self.ctx) if c != "loop"), None)
            if target_ctx != "catch":
                self.typ("E-TYP-120", "`recover` outside a catch block", ts[0], "a catch block", self.ctx[-1] if self.ctx else "function body", "recover", "LANG-05-05")
                return
            if self.catch_bound and self.catch_bound[-1] not in self.reported:
                self.discharges.append({"line": ts[0].line, "kind": "recover without report"})   # 10.4: the recovers effect
                self.eff.add("recovers", "proved", ts[0])
            self.arm_types[-1].append((t, tokens(e)[0]))
            self.arm_loans[-1] += handed
            self.arm_owned[-1] = self.arm_owned[-1] or owned
            if self.exit_frames:
                d, states = self.exit_frames[-1]
                self.linear_loop_exit(d, ts[0], "recover")
                if self.catch_bound:
                    self.consume(self.catch_bound[-1])
                self.deferred_cancellation(d + 1, ts[0], env, t)
                self.report_open(d + 1, "at this recover")
                states.append(self.cleanup_state(d))      # D-76: the catch expression's value leaves from here
                self.give_captures[-1].append(self.frame_at_exit(d + 1))
            return
        if word in ("break", "continue"):
            if "loop" not in self.ctx:
                self.typ("E-TYP-120", f"`{word}` outside a loop", ts[0], "a loop body", self.ctx[-1] if self.ctx else "function body", word, "LANG-05-05")
            elif len(ts) > 1 and ts[1].text not in self.loop_labels:
                self.rec("E-NAM-001", f"no enclosing loop is labelled `{ts[1].text}`", "LANG-04-08", ts[1], {"name": ts[1].text, "candidates": [l for l in self.loop_labels if l]})
            elif self.break_frames:
                target = ts[1].text if len(ts) > 1 else None
                frame = next((f for f in reversed(self.break_frames) if target is None or f[0] == target), None)
                if frame is not None:
                    self.leave_flight(ts[0], word, env, depth=frame[1])   # the operands in flight inside the loop (D-935)
                    self.linear_loop_exit(frame[1] + (word == "continue"), ts[0], word)
                    self.deferred_cancellation(frame[1] + 1, ts[0], env)
                    self.report_open(frame[1] + 1, f"at this {word}")
                if frame is not None and word == "break":
                    frame[2].append(self.cleanup_state(frame[1]))   # D-72: the loop is left from here
                    frame[3].append(self.own.copy())                # with these loans live (D-362)
                elif frame is not None:
                    frame[4].append(self.own.copy())                # the header is reached from here (D-362)
            return
        if word == "report":
            self.eff.add("io", "proved", ts[0])              # report has the io effect (10.6)
            if fx.lowering_allocates("diagnostic_report"):
                self.eff.add("alloc", "proved", ts[0])
            t = strip(self.infer(e, env))
            self.hand_on(e)                          # `report` consumes the failure (10.6; R28)
            rp = self.path_of_expr(e)
            if rp is not None:
                self.use_place(rp, tokens(e)[0], "move", env)
                self.own.move(rp)                    # a reported failure is unreachable afterwards (10.6)
            self.consume(rp)
            for b in self.catch_bound:
                if rp == b or self.own.is_moved(b):
                    self.reported.add(b)             # the bound failure (or a value built from it) was reported
            if known(t) and core_name(t) not in ("Failure", "Report"):
                display_0, display_1 = diagnostic_types(t, Named("Failure"))
                self.typ("E-TYP-040", f"`report` takes a {display_1}, got {display_0}", tokens(e)[0], display_1, display_0, "report")
            if "as" in [t.text for t in ts]:
                env.set(ts[[t.text for t in ts].index("as") + 1].text, Named("Report"), kind="let")
            return
        if word == "discard":
            t = self.infer(e, env)
            self.hand_on(e)                          # `discard` destroys the value itself, charged below (5.5; R28)
            if self.path_of_expr(e) is None and self.cold_future(e, strip(t)):
                self.charge_drop(t, ts[0])
                return                              # a never-polled future: the one linear value that may be discarded (12.3)
            if self.is_linear(t):
                # a failure has its own consumers (10.4, 10.6, D-908)
                f = self.path_of_expr(e) or "f"
                # `recover` belongs to a `catch` block: a match arm's failure binding is offered the other consumers (D-927)
                recover = ", or `recover` in its `catch`" if f in self.catch_bound else ""
                ways = f": consume the failure instead, `report {f}`, `fail {f}`{',' if recover else ' or'} `fail annotate(move {f}, \"...\")`{recover}" if core_name(strip(t)) == "Failure" else ""
                if core_name(strip(t)) == "Future" and self.path_of_expr(e) is None:
                    ways = ": a never-polled future may be discarded only when it comes straight from an async call that took no linear value (12.3): await it, or consume that value before the call"
                self.obl_err("E-OBL-001", f"`discard` of a linear value ({strip(t).show()}): a linear value is consumed, never discarded (5.5){ways}", ts[0], f"{ts[0].line}:{ts[0].col}", self.path_of_expr(e) or "discarded value", "LANG-05-08")
            if self.path_of_expr(e) is None or find(e, "markerExpr") is not None:
                self.charge_drop(t, ts[0])          # a discarded value of the statement's own is destroyed here (7.9, 11.3; D-393)
            return
        if e is not None:
            self.infer(e, env)

    def check_returned_loans(self, e, t: Type, env: Env, how: str):
        """The loans the returned value `e` (of type `t`) keeps, against the result's declared origin: a `return`, or
        an expression body, which is the return of its expression (7.6; D-395). A loan of a local or a temporary is
        E-OWN-051, a loan of a second parameter E-OWN-050, a loan-carrying result with no origin E-OWN-053."""
        if self.borrows_value(t):
            self.check_temporary_borrows()
        if strip(t) == VOID:
            self.pending, self.carried = None, []      # Void cannot carry a loan of a call's argument (D-552)
            return
        rp = self.path_of_expr(e)
        rt = self.ret_type
        while isinstance(rt, OptionalT) and isinstance(rt.inner, (LoanT, OptionalT)):
            rt = rt.inner                         # `(alias T from self)?` names its origin inside the optional (7.6)
        origin = rt.origin if isinstance(rt, LoanT) else (rt.origin or None if isinstance(rt, FnT) else None)
        if origin is None and self.ret_type is not None:
            nested = self.nested_origins(self.ret_type)
            origin = next(iter(nested)) if len(nested) == 1 else None   # `((alias T from xs)?, Int)`
        # a loan held inside an optional, a tuple or a record is returned only when the result lends one; an
        # owned result was reported by loan_into_owned (D-341, D-348)
        lends = self.ret_type is not None and self.lent(self.ret_type) is not None
        loan_roots: List[str] = [root_of(o) for o in self.captured_loans(t) if o != "static"]
        if rp is None and not isinstance(t, LoanT):
            self.coalesced_marker(e, t, "`return`" if how == "return" else "`=>`")   # `return p ?? v` (D-357)
        if self.pending is not None:
            ppath, mk, mtok = self.pending
            self.pending = None
            if mk == "move":
                for l in self.own.loans:
                    # a moved closure or lifetime value keeps its loans; a parameter's loan of its own argument is the caller's
                    if l.holder == root_of(ppath) and (lends or not l.nested) and root_of(l.owner) != l.holder:
                        loan_roots.append(root_of(l.owner))
                self.own.move(ppath)
            elif mk in ("alias", "editable"):
                loan_roots.append(root_of(self.own.owner_path(ppath)))
        elif rp is not None and self.is_bearing(t) and find(e, "markerExpr") is None and not isinstance(t, LoanT):
            what = f"`return {rp}`" if how == "return" else f"`=> {rp}`"
            self.own_err("E-OWN-001", f"{what}: an existing ownership-bearing place needs `move {rp}`, `copy {rp}` or a `from` signature with `alias {rp}`", tokens(e)[0], rp, "marker required", "LANG-07-01")
        elif rp is None and not lends and (ep := self.unmarked_element(e, t)) is not None:
            self.element_marker(e, ep, t, "`return`" if how == "return" else "`=>`", loan="from")   # a list's element (7.2, 7.5; D-2369)
        elif rp is not None and self.loan_carrying(t) and (held := self.own.held(root_of(rp))):
            # every loan the binding holds, whichever path gave it: a view assigned in two branches holds both
            # branches' loans after the join, and a view drawn from another view holds what that one lends (7.3, 7.6;
            # D-3100). The binding's path is its owner's, its own loans are the caller's as above
            path_loan = self.own.holders.get(root_of(rp))
            for l in held:
                if l is path_loan:
                    loan_roots.append(root_of(l.owner))
                elif (lends or not l.nested) and root_of(l.owner) != root_of(rp) and root_of(l.owner) not in loan_roots \
                        and not (lends and root_of(l.owner) in self.part_owners):     # reported by owned_into_lent, as below
                    loan_roots.append(root_of(l.owner))
        if rp is None and lends and self.loan_carrying(t):
            # a returned expression keeps what the bindings it reads lend, as a `give` of it does (`handed_on`):
            # `return outer.trim()` lends what `outer` holds, on every path that gave it a loan (7.3, 7.6; D-3100)
            names = {tk.text for tk in tokens(e) if tk.kind == "LOWER"}
            for l in self.loans_of_names(names, self.guard_reads(e), tokens(e)[0].line, parts=False):
                if root_of(l.owner) not in loan_roots and root_of(l.owner) not in self.part_owners:
                    loan_roots.append(root_of(l.owner))
        if rp is not None and self.guards:
            # a binding that holds a loan of a guard: the guard is a local, and dropping it at the return unlocks the
            # mutex, so the loan cannot leave with the result (12.7; D-1132)
            live = {g for g, _, _ in self.guards}
            for l in self.own.loans:
                g = root_of(l.owner)
                if l.holder == root_of(rp) and g in live and g != root_of(rp) and g not in loan_roots:
                    loan_roots.append(g)
        # a call's loan of a trivial value, returned where the result type is trivial, is that value: it ends with the
        # call that lent it, as it does when a binding receives it first (7.3, 7.6; D-1647)
        value = self.ret_type is not None and self.dc.is_trivial(self.ret_type) and self.dc.is_trivial(strip(t))
        for l in [] if value else self.carried:
            # a loan of a binding that owns a part of its value was reported by owned_into_lent, as the function's own
            if (lends or not l.nested) and not (lends and root_of(l.owner) in self.part_owners):
                loan_roots.append(root_of(l.owner))
        self.carried = []
        where = "this return" if how == "return" else "the expression body"
        if origin is None and loan_roots:
            for r in loan_roots:
                b = env.lookup(r)
                if b is not None and b.kind in ("param", "editable", "owned") or r == "self":
                    self.own_err("E-OWN-053", f"the returned value keeps a loan of `{r}` but the result type names no origin: write `… from {r}`", tokens(e)[0], r, "loan-carrying result without an origin", "LANG-07-06")
                else:
                    self.own_err("E-OWN-051", f"the returned value keeps a loan of `{r}`, a local or temporary that ends with the function", tokens(e)[0], r, "loan of a local returned", "LANG-07-06")
        if origin is not None and (origin in ("static", "self") or env.lookup(origin) is not None):
            for r in loan_roots:
                if r == origin:
                    continue
                b = env.lookup(r)
                if b is not None and b.kind in ("param", "editable", "owned") or r == "self":
                    self.own_err("E-OWN-050", f"the result is declared `from {origin}` but {where} keeps a loan of `{r}`: a result may name one origin", tokens(e)[0], r, f"second origin {r}", "LANG-07-06")
                else:
                    self.own_err("E-OWN-051", f"the result keeps a loan of `{r}`, a local or temporary that ends with the function", tokens(e)[0], r, "loan of a local returned", "LANG-07-06")

    def let(self, inner, env: Env):
        ts = direct_tokens(inner)
        words = [t.text for t in ts]
        pat = next((c for c in children(inner) if name(c) in ("pattern", "destructurePattern")), None)
        if pat is not None:
            pl = next((c for c in children(inner) if name(c) == "place"), None)
            if pl is not None:
                pp = self.path_of_place(pl)
                pt = self.with_part_facts(pp, strip(self.place_type(pl, env)))   # its parts' values (D-2570)
                self.use_place(pp, tokens(pl)[0], "move", env)
                if self.use_ok:
                    self.own.move(pp)
            else:
                expr = next((c for c in children(inner) if name(c) == "expr"), None)
                value = self.infer(expr, env)
                pp = self.path_of_expr(expr)
                pt = self.with_part_facts(pp, strip(value))   # a place's parts' values (D-2570)
                self.loan_into_owned(value, pt, tokens(expr)[0], "destructure")
                if pp is not None and self.is_bearing(value) and find(expr, "markerExpr") is None:
                    self.own_err("E-OWN-001", "destructuring an existing place needs move or copy", tokens(expr)[0], pp, "marker required", "LANG-07-01")
                elif pp is None and (ep := self.unmarked_element(expr, value)) is not None:
                    self.element_marker(expr, ep, value, "destructuring")   # a list's element (7.2, 7.5; D-2369)
                if pp is None:
                    self.hand_on(expr)                   # the pattern takes the value apart (R28)
                    self.charge_fresh(value, tokens(expr)[0])
                self.coalesced_marker(expr, value, "destructure")
                self.settle_element()
            saved_owner, self.pattern_owner = self.pattern_owner, ("let", None)
            self.pattern(pat, pt, env, moving=True)
            self.pattern_owner = saved_owner
            self.note_guards(self.names_in(pat), env, tokens(pat)[0])   # a guard a pattern takes out (12.3; D-1157)
            bad = self.let_refutable(pat, pt) if known(pt) else None
            if bad is not None:
                # a `let` destructures a class, tuple or record: its pattern matches every value (5.1; D-243)
                shown = "".join(t.text for t in tokens(bad)) if children(bad) and name(children(bad)[0]) == "rangePattern" else tokens(bad)[0].text
                self.rec("E-MAT-004", f"a `let` pattern must match every value of {pt.show()}, but `{shown}` can fail to match: use `match` to handle the other cases",
                         "LANG-05-01", tokens(bad)[0], {"missing_variants": [], "arm_set": pt.show()})
            for b in self.names_in(pat):
                bt = env.get(b)
                if bt is not None and self.is_linear(bt):
                    self.obligate(b, tokens(pat)[0])
            return
        ann = next((c for c in children(inner) if name(c) == "type"), None)
        e = next((c for c in children(inner) if name(c) == "expr"), None)
        mutable = "mut" in words
        nm = next(tk for tk in ts if tk.kind == "LOWER")
        self.pending = None
        if ann is not None:
            want = self.dc.type_of(ann)
            if self.node_types is not None:
                self.node_types[id(ann)] = want
            self.dc.check_keys(want, tokens(ann)[0])
            self.check_stored_type(want, tokens(ann)[0])
            for code, rule, shown, why in self.dc.dynamic_problems(want):
                self.typ(code, f"the annotation of `{nm.text}`: {why}", tokens(ann)[0], "a dynamic-eligible interface whose bounds hold", shown, nm.text, rule)
            site = self.config_site(e)
            if site is not None:
                self.config_targets[site] = want          # `Config.load`'s type argument (Platform 10.1, X-905)
            have = self.infer(e, env, expected=want)
            if have == INTERP and strip(want) == STRING_VIEW:
                self.typ("E-TYP-040", "an interpolated literal is a fresh String; a binding annotated StringView cannot hold it (3.5)", tokens(e)[0], "String", "an interpolated literal", nm.text, "LANG-03-05")
            else:
                before = len(self.records)
                self.expect_value(self.fine_type(e, have), want, e, "initialiser")
                self.narrowing_correction(ann, e, want, before)
                self.loan_into_owned(have, want, tokens(e)[0], f"`{nm.text}`")
            t = self.declared_elements(want, self.with_closure(want, have))
            self.set_fact(nm.text, self.with_part_facts(self.path_of_expr(e), have), e)   # a place's parts' values (D-2570)
            self.nt_fact(nm.text, have, e, None)
        else:
            before = len(self.records)
            have = concrete(self.infer(e, env))
            t = int_parts(have, mutable)    # a part's integer literal is an `Int`; its value is a fact (D-2570, D-3052)
            if isinstance(t, Refined) and t.kind in ("exact", "range") and self.is_int(t):
                t = t.base                  # the binding's type is the base; the interval is a fact
            if t == OptionalT(NEVER):
                self.typ("E-TYP-040", f"`let {nm.text} = null` needs a type annotation", nm, "T?", "null", nm.text, "LANG-06-08")
            self.owned_text_annotation(nm, e, have, before)
            self.set_fact(nm.text, self.with_part_facts(self.path_of_expr(e), have), e)   # a place's parts' values (D-2570)
            self.nt_fact(nm.text, have, e, None)
        self.hand_on(e)                                  # the binding takes the value (R28)
        t = carry_failures(t, have, erase=mutable, inferred=ann is None)
        if self.borrows_value(have):
            self.check_temporary_borrows(e)
        self.own.reinit(nm.text)
        self.own.obligations.pop(nm.text, None)
        env.set(nm.text, t, mutable=mutable, kind="mut" if mutable else "let")
        env.lookup(nm.text).depth = self.depth
        # the binding owns a part of what it holds beside its loans: a `??` fallback, a tuple's own element, a branch's
        # own value (7.9; D-366, D-369)
        self.part_owners.discard(nm.text)
        if self.has_owned_part(e) and (isinstance(have, LoanT) or self.holds_loan(have)):
            self.part_owners.add(nm.text)
        # a tuple or record the function built is its own value, however its parts lend (7.6; D-2979)
        self.built_values.discard(nm.text)
        if self.builds_aggregate(e):
            self.built_values.add(nm.text)
        if self.lent(have) is None or nm.text in self.part_owners:
            self.defer_drop(nm.text, t if ann is not None else have, nm, self.depth)   # dropping what the binding owns runs its cleanup (11.3; D-393, D-400; X-822)
        if self.holds_guard(t):
            self.guards.append((nm.text, self.depth, nm))   # a guard, or a value holding one (12.3; D-1157)
        if find(e, "markerExpr") is None and not isinstance(have, LoanT) and not (isinstance(strip(have), Named) and strip(have).name in ("StringView", "BytesView", "ListView", "ListCursor")):
            self.fresh.add(nm.text)                   # a constructor, literal or owned call result is fresh storage (11.3)
        else:
            self.fresh.discard(nm.text)
        self.bind_initialiser(nm.text, e, have if ann is None else self.infer_type_cache(e, have), env)
        form = None if mutable else self.launch_form(e, env)
        if form is not None:
            # an immutable `let` a launch initialised: `detach` may take it, and judges its future here (12.5; X-956)
            env.lookup(nm.text).launched = (form[0], self.launch_problem(form[1].text, form[2], env))
        if self.is_linear(t):
            self.obligate(nm.text, nm)
        elif self.is_linear(have) and self.path_of_expr(e) is None:
            self.obligate(nm.text, nm)

    def infer_type_cache(self, e, t):
        return t

    def bind_initialiser(self, binding: str, e, t: Type, env: Env):
        """`let x = …`: a bare ownership-bearing place needs a marker (7.5); a marked place binds its loan or move."""
        path = self.path_of_expr(e)
        if self.last_closure is not None and find(e, "lambda") is not None:
            literal = self.lambda_literal(e)
            info = self.closure_info.get(id(literal)) if literal is not None else None
            # Only the lambda the binding holds supplies its computed summary (11.3). A lambda nested in the
            # initialiser, such as a factory's callback argument or a branch's, is not the bound value: calls of the
            # binding import what its type permits (D-1509). Its captures stay, for the invalidations of 6.3.
            self.closures[binding] = info if info is not None else dict(self.last_closure, eff=None)
            if self.last_closure.get("linear"):
                self.own.obligations[binding] = (tokens(e)[0], self.depth)   # a linear closure is called exactly once (8.3)
        if find(e, "lambda") is None:
            self.closures.pop(binding, None)          # a binding that is not a lambda shadows an earlier closure (D-903)
        self.last_closure = None
        self.keep_nested(binding, self.depth, t, e)   # a loan inside an optional, a tuple or a record (7.3; D-348)
        for l in self.carried:                       # a `from` result or view: the kept loan is held by the binding (7.6)
            l.holder, l.depth = binding, self.depth
            inner = strip(t)
            lifetime_value = isinstance(inner, Named) and (d2 := self.decl_of(inner)) is not None and d2.kind == "class" and d2.lifetime is not None
            if not lifetime_value and (isinstance(t, LoanT) or (isinstance(inner, Named) and not inner.package and inner.name in ("StringView", "BytesView", "ListView", "ListCursor"))):
                self.own.holders.setdefault(binding, l)   # a loan binding is a path to the owner; a loan-carrying value is owned (7.7)
        self.carried = []
        if path is None:
            self.coalesced_marker(e, t, f"`let {binding} =`")   # `let x = p ?? v` with `p` an owned place (D-357)
        if self.pending is not None:
            ppath, mk, mtok = self.pending
            self.pending = None
            if mk in ("alias", "editable") and self.use_ok:
                self.own.add_loan(ppath, mk, binding, self.depth, mtok.line)
            elif mk == "move" and self.use_ok:
                self.own.move(ppath)
            return
        function_name = path is not None and env.lookup(root_of(path)) is None and (decl := self.table.get(path)) is not None and decl.kind == "func"
        if path is not None and not function_name and self.is_bearing(t) and find(e, "markerExpr") is None:
            self.own_err("E-OWN-001", f"`{path}` is an existing ownership-bearing place: write `copy {path}`, `alias {path}` or `move {path}`", tokens(e)[0], path, "marker required", "LANG-07-01")
            # `copy ` where the type allows, else `move ` of a local not used again (D-1895, D-2012)
            loan_root = self.binding_kind(path, env) in ("param", "editable") and "." not in path
            marker = self.ownership_marker(path, t, tokens(e)[0], loan_root, prefer_copy=True)
            if marker is not None:
                self.insert_marker(tokens(e)[0], marker, e, path)
        elif path is None and (ep := self.unmarked_element(e, t)) is not None:
            self.element_marker(e, ep, t, f"`let {binding} =`", loan="alias")   # a list's element (7.2, 7.5; D-2369)

    def branch_infer(self, e, env: Env) -> Type:
        """A `give` or `recover` value: typed as before; when the branch's target type is known (an expected type, or
        the success type a catch recovers to), a generic call in it takes that type, so it is no inference failure."""
        target = self.branch_expected[-1] if self.branch_expected else None
        was = self.branch_target
        self.branch_target = target is not None and known(strip(target))
        try:
            return self.infer(e, env, expected=target)
        finally:
            self.branch_target = was

    def check_element_marker(self, e, have: Type, want: Optional[Type], env: Env):
        """An aggregate does not take an existing owner implicitly (7.5, X-754)."""
        path = self.path_of_expr(e)
        function_name = path is not None and env.lookup(root_of(path)) is None and (decl := self.table.get(path)) is not None and decl.kind == "func"
        if path is None and (ep := self.unmarked_element(e, have)) is not None:
            self.element_marker(e, ep, have, "an aggregate's element")   # a list's element (7.2, 7.5; D-2369)
            return
        if function_name or path is None or not self.is_bearing(have) or find(e, "markerExpr") is not None:
            self.owned_into_lent(have, want, e, env)
            return
        choice = f"`move {path}`" + (f" or `copy {path}`" if self.dc.is_copyable(strip(have)) else "")
        self.own_err("E-OWN-001", f"aggregate element `{path}` is an existing ownership-bearing place: write {choice} to transfer an owned value, or `alias {path}` to keep a loan", tokens(e)[0], path, "marker required", "LANG-07-01")

    def settle_element(self):
        """An aggregate element has finished. A `move` is consumed now, so the next element cannot drop the marker
        (a match arm used to clear it); `copy` is done. A loan stays pending for the binding that receives the value."""
        if self.pending is None:
            return
        ppath, mk, _mtok = self.pending
        if mk == "move":
            self.pending = None
            if self.use_ok:
                self.own.move(ppath)
        elif mk == "copy":
            self.pending = None

    def own_outside_arm(self, holders, obligations) -> Owners:
        """Ownership after a guard, without this arm's pattern loans, for the paths that do not take the arm."""
        o = self.own.copy()
        o.loans = [l for l in o.loans if l.holder not in holders]
        for b in holders:
            o.holders.pop(b, None)
        for b in obligations:
            o.obligations.pop(b, None)
        return o

    def snapshot_own(self, o: Owners) -> Owners:
        """`Owners.copy` clears a half-obligation. A match snapshot keeps it until `report_half`."""
        s = o.copy()
        s.half = list(o.half)
        return s

    def retain_half(self, previous: Owners, new: Owners) -> Owners:
        """A half-obligation already found on `previous` stays on `new`. `Owners.join` keeps only its own pair."""
        seen = {p for p, _ in new.half}
        for p, tok in previous.half:
            if p not in seen and p not in new.obligations:
                new.half.append((p, tok))
                seen.add(p)
        return new

    def join_own(self, left: Owners, right: Owners) -> Owners:
        """Join two arm states. A half-obligation from either side stays one: `Owners.join` keeps only the latest pair."""
        joined = left.join(right)
        self.retain_half(left, joined)
        self.retain_half(right, joined)
        return joined

    def branch_value(self, e, t, word):
        """`give` and `recover` hand their value to the enclosing binding: an existing ownership-bearing place
        needs a marker, and `move` moves it on this path (7.1; X-120)."""
        if word != "=>" and self.borrows_value(t):
            self.check_temporary_borrows(e)
        rp = self.path_of_expr(e)
        if rp is None and not isinstance(t, LoanT):
            self.coalesced_marker(e, t, f"`{word}`")        # `give p ?? v` hands `p`'s value on (D-357)
        if self.pending is not None:
            ppath, mk, mtok = self.pending
            if mk == "move":
                self.pending = None
                self.own.move(ppath)
        elif rp is not None and self.is_bearing(t) and find(e, "markerExpr") is None and not isinstance(t, LoanT):
            self.own_err("E-OWN-001", f"`{word} {rp}`: an existing ownership-bearing place needs `move {rp}` or `copy {rp}`", tokens(e)[0], rp, "marker required", "LANG-07-01")
        elif rp is None and (ep := self.unmarked_element(e, t)) is not None:
            self.element_marker(e, ep, t, f"`{word}`")   # a list's element (7.2, 7.5; D-2369)

    def assign(self, inner, env: Env):
        pl = find(inner, "place")
        e = next((c for c in children(inner) if name(c) == "expr"), None)     # the value, not an index inside the place
        op = next(t for t in direct_tokens(inner) if t.text in ("=", "+=", "-=", "*=", "/=", "%="))
        if any(isinstance(k, Token) and k.kind == "LOWER" for k in children(pl)[1:]):
            # a place at a variable index is a place for a marker (7.2; D-2545); a write through an index takes a literal
            # index, and `set` writes at any other, failing `collection.index` outside the list (6.7)
            shown = spelled(tokens(pl))
            self.typ("E-TYP-040", f"`{shown} {op.text} …`: an index write takes a literal index; write the element with `set` (`{tokens(pl)[0].text}.set(…, …)`), which fails `collection.index` outside the list",
                     op, "a literal index", "a variable index", shown, "LANG-05-01")
            self.infer(e, env)
            self.hand_on(e)
            return
        ts = direct_tokens(pl)
        root = ts[0]
        b = env.lookup(root.text) if root.text != "self" else None
        self.map_place_refused = None
        target_t = self.place_type(pl, env, writing=True)
        refused = self.map_place_refused if op.text == "=" else None
        if root.text == "self":
            if self.self_mode != "editable self" and len(ts) > 1:
                self.rec("E-NAM-002", f"assignment to `{''.join(t.text for t in ts)}` through a read `self`: the method needs `editable self`", "LANG-05-01", root, {"name": root.text, "candidates": ["editable self"]})
            elif len(ts) == 1:
                self.rec("E-NAM-002", "`self` cannot be rebound", "LANG-05-01", root, {"name": "self", "candidates": []})
        elif b is None:
            pass                            # the resolver reports E-NAM-001
        elif len(ts) == 1:
            if not b.mutable:
                self.rec("E-NAM-002", f"`{root.text}` is immutable" + (" (a parameter cannot be reassigned)" if b.kind in ("param", "editable", "owned") else ""), "LANG-05-01", root, {"name": root.text, "candidates": ["let mut"]})
            elif b.kind == "capture-copy":
                self.rec("E-NAM-002", f"`{root.text}` is a `copy` capture: read-only in the closure body (8.2); capture it with `move` into a binding the body may edit", "LANG-05-01", root, {"name": root.text, "candidates": ["move"]})
        else:
            if not (b.mutable or b.kind == "editable" or (isinstance(b.type, LoanT) and b.type.mode == "editable")):
                self.rec("E-NAM-002", f"`{root.text}` is not mutable: `{''.join(t.text for t in ts)}` cannot be assigned", "LANG-05-01", root, {"name": root.text, "candidates": ["let mut", "editable"]})
            elif b.kind in ("let", "mut") and self.writes_through_read_loan(pl, b):
                # a `let mut` binding that holds a read loan may be rebound, never written through: what it lends
                # belongs to the owner, and a read loan is read-only (7.3; D-356)
                self.rec("E-NAM-002", f"`{root.text}` holds a read loan: `{self.path_of_place(pl)}` cannot be assigned through it (7.3); take an `editable` loan, or change the owner", "LANG-05-01", root, {"name": root.text, "candidates": ["editable"]})
        path = self.path_of_place(pl)
        self.pending = None
        rt = self.infer(e, env, expected=target_t)
        if refused is not None:
            self.map_set_correction(pl, e, *refused, value=rt)
        self.hand_on(e)                                   # the place takes the value (R28)
        if op.text == "=" and not self.own.is_moved(path):
            # the value the place held is dropped (5.1), through whatever place it is: a field or an element reached
            # through an `editable` parameter as much as a local (11.3; D-957)
            self.charge_drop(self.declared_type(pl, env), op)
        if self.borrows_value(rt):
            self.check_temporary_borrows(e)
        if len(ts) == 1 and self.has_owned_part(e) and (isinstance(rt, LoanT) or self.holds_loan(rt)):
            self.part_owners.add(root.text)       # it now owns a part beside its loans, on this path at least (7.9; D-369)
        if len(ts) == 1 and self.builds_aggregate(e):
            self.built_values.add(root.text)      # it now holds a tuple or record the function built, on this path at least (D-2979)
        compound_iv = None
        if op.text != "=":
            self.nt_result_iv = None
            rt = self.compound_arith(op, pl, e, target_t, rt, env)
            compound_iv = self.nt_result_iv
        if b is not None and b.kind.startswith("capture-") and b.kind != "capture-alias" and not (b.kind == "capture-copy" and len(ts) == 1) and self.lambda_kind and self.lambda_kind[-1] == "fn":
            self.rec("E-FUN-010", f"this `fn` lambda mutates its capture `{root.text}` ({b.kind[8:]}): declare it `fn mut`", "LANG-08-02", root, {"violation": "mutation in a fn", "capture_span": root.text, "use_span": root.text})
            if self.lambda_fn_toks:                   # fortisc's correction (D-1895)
                fnt = self.lambda_fn_toks[-1][0]
                self.records[-1]["correction"] = {"kind": "strengthen the closure kind", "edits": [{
                    "file": self.dc.file, "line": fnt.line, "column": fnt.col, "end_line": fnt.line,
                    "end_column": fnt.col + len(fnt.text), "replacement": "fn mut"}]}
        self.use_place(path, root, "write", env)
        self.note_write(path, root, env)
        if self.scope_depths and "." not in path and isinstance(strip(rt), Named) and strip(rt).name == "Task":
            b = env.lookup(path)
            if b is not None and getattr(b, "depth", None) is not None and b.depth < self.scope_depths[-1][1]:
                self.rec("E-ASY-001", f"a Task is stored in `{path}`, declared outside scope `{self.scope_depths[-1][0]}`: a task is awaited inside its scope or detached (12.5)", "LANG-12-04", root, {"offending_statement": "assignment", "rule_reference": "12.5"})
        if path in self.own.obligations and not self.own.is_moved(path):
            tok0 = self.own.obligations[path][0]
            self.obl_err("E-OBL-001", f"the linear value in `{path}` is overwritten without being consumed", root, f"{tok0.line}:{tok0.col}", path)
            self.consume(path)
        elif "." in path and self.is_linear(strip(self.declared_type(pl, env))) and not self.own.is_moved(path):
            self.obl_err("E-OBL-001", f"the linear value in field `{path}` is overwritten without being consumed", root, f"{root.line}:{root.col}", path)
        if "." not in path and self.use_ok:
            old = [l for l in self.own.loans if l.holder == root.text]
            self.own.loans = [l for l in self.own.loans if l.holder != root.text]   # the old value's stored loans end with it (7.9)
            self.assign_nested(root, b, rt, e, old, env)
            if self.cursor_type(rt):
                # a `let mut` cursor binding owns its cursor (7.7): the assignment replaces the value, and the new
                # cursor's stored loan is held by the binding until the end of the binding's own block (7.3, 7.9; D-401)
                depth = b.depth if b is not None and b.kind in ("let", "mut") else self.depth
                for l in self.carried:
                    l.holder, l.depth = root.text, depth
                    self.own.holders[root.text] = l
                self.carried = []
            elif self.loan_carrying(rt) and b is not None and b.kind in ("let", "mut"):
                self.assign_view(root, b, env)
        if self.path_of_expr(e) is None:
            self.coalesced_marker(e, rt, f"`{path} =`")     # `x = p ?? v` with `p` an owned place (D-357)
        if self.pending is not None:
            ppath, mk, mtok = self.pending
            self.pending = None
            if mk == "move":
                self.own.move(ppath)
            elif mk in ("alias", "editable"):
                self.own_err("E-OWN-011", f"a loan (`{mk} {ppath}`) cannot be stored by assignment; bind it with `let`", mtok, ppath, "loan assigned", "LANG-07-05")
        elif self.path_of_expr(e) is not None and self.is_bearing(rt) and find(e, "markerExpr") is None:
            self.own_err("E-OWN-001", f"`{self.path_of_expr(e)}` is an existing ownership-bearing place: write `copy`, `alias` or `move`", tokens(e)[0], self.path_of_expr(e), "marker required", "LANG-07-01")
        elif self.path_of_expr(e) is None and (ep := self.unmarked_element(e, rt)) is not None:
            self.element_marker(e, ep, rt, f"`{path} =`")   # a list's element (7.2, 7.5; D-2369)
        self.own.reinit(path)
        if self.is_linear(rt) and "." not in path:
            self.obligate(path, root)         # a linear field is owed through its owner
        self.check_static_source(rt, self.declared_type(pl, env), tokens(e)[0], "assigned value")
        decl_t = strip(self.declared_type(pl, env))
        if isinstance(decl_t, Refined) and decl_t.kind == "length" and len(ts) > 1:
            self.ref("E-REF-003", f"`{path}` has a length refinement {decl_t.show()} and may not be mutated; mutate an unrefined collection and validate the result", root, "violated", decl_t.show(), "")
        if known(decl_t):
            self.expect_value(self.fine_type(e, rt), decl_t, e, "assigned value")
            self.loan_into_owned(rt, self.declared_type(pl, env), tokens(e)[0], f"`{path}`")
        # the first lambda stored in a closure binding pins it, including after `= null` (8.4)
        if op.text == "=" and "." not in path and b is not None:
            b.type = self.with_closure(b.type, rt)
        if op.text == "=" and "." in path:
            self.note_field_assign(pl, rt, tokens(e)[0], env)
        self.set_fact(path, self.with_part_facts(self.path_of_expr(e), rt), e if op.text == "=" else None)   # a place's parts' values (D-2570)
        self.nt_fact(path, rt, e if op.text == "=" else None, compound_iv)

    def assign_view(self, root: Token, b: Binding, env: Env):
        """`v = e` where `v` is a view binding and `e` lends (`v = local.trim()`; 7.7): `v` holds the new value's loan
        until the end of the block that declares `v`, as a cursor binding does (D-401), so the loan's owner can be
        neither moved nor changed while `v` holds it, and `return v` keeps it. An owner declared in a deeper block than
        `v` is dropped while `v` still lends it: E-OWN-011, as for a loan kept inside an optional (D-348), with the
        correction to declare `v` beside its owner or copy the text (D-3070)."""
        for l in self.carried:
            l.holder, l.depth = root.text, b.depth
            self.own.holders[root.text] = l
            self.assigned_views.add(root.text)
            ob = env.lookup(root_of(l.owner))
            if ob is not None and ob.kind in ("let", "mut") and ob.depth > b.depth:
                self.own_err("E-OWN-011", f"`{root.text}` keeps a loan of `{l.owner}`, which is dropped at the end of its block while `{root.text}` lives on: declare `{root.text}` in that block, or copy the text into a `String` (`String.from(…)`)", root, l.owner,
                             f"{l.mode} loan held by {root.text}", "LANG-07-05", f"until the end of {root.text}'s block")
                break
        self.carried = []

    def assign_nested(self, root: Token, b: Optional[Binding], rt: Type, e, old: List[Loan], env: Env):
        """`t = e` where the new value holds a loan inside an optional, a tuple or a record (`t = xs.get(1)`): `t`
        holds its loans until the end of the block that declares `t`, and the old ones too when `e` reads `t` (the new
        value can be the old one: `t = t ?? xs.get(1)`). An owner declared in a deeper block than `t` is dropped while
        `t` still lends it: E-OWN-011 (7.3, 7.9; D-348)."""
        depth = b.depth if b is not None and b.kind in ("let", "mut") else self.depth
        held = self.keep_nested(root.text, depth, rt, e)
        if old and self.holds_loan(rt) and any(tk.text == root.text for tk in tokens(e)):
            self.own.loans += old
        for l in held:
            ob = env.lookup(root_of(l.owner))
            if ob is not None and ob.kind in ("let", "mut") and ob.depth > depth:
                self.own_err("E-OWN-011", f"`{root.text}` keeps a loan of `{l.owner}`, which is dropped at the end of its block while `{root.text}` lives on", root, l.owner,
                             f"{l.mode} loan held by {root.text}", "LANG-07-05", f"until the end of {root.text}'s block")
                break

    def declared_type(self, pl, env: Env) -> Type:
        """A place's declared type, without the current facts."""
        saved, saved_declaring = self.facts, self.declaring
        self.facts, self.declaring = Facts(), True
        try:
            return self.place_type(pl, env)
        finally:
            self.facts, self.declaring = saved, saved_declaring

    def loop_body(self, inner, block, env: Env, fresh: Sequence[str] = (), exits_at_header: bool = True, cond=None) -> List[Facts]:
        """Walk a loop body; return the states at the `break`s that leave this loop (D-72). `exits_at_header`: the loop
        also ends at its header, when a `while` or `for` condition is false, before the body has run or after any
        iteration (a `continue` included); a `loop` ends only at a `break`."""
        lab = find(inner, "label")
        self.loop_labels.append(tokens(lab)[0].text if lab is not None else None)
        own_lab = next((c for c in children(inner) if name(c) == "label"), None)          # the loop's own label
        self.break_frames.append((tokens(own_lab)[0].text if own_lab is not None else None, self.depth, [], [], []))
        self.ctx.append("loop")
        entry = self.own.copy()
        header = self.facts.copy()
        item = next((t for d, t in reversed(self.linear_loops) if d == self.depth), None)
        if item is not None:
            self.own.obligations[item.text] = (item, self.depth + 1)
        self.walk_block(block, env)
        # a second pass sees the body with the ownership state a later iteration starts from (moves on any path);
        # its facts are the header's again (widening and the condition's narrowing already applied)
        self.own = entry.join(self.own)
        for o in self.break_frames[-1][4]:            # a `continue` returns to the top too, with what it left moved (7.4; D-3073)
            self.own.moved |= {m for m in o.moved if env.lookup(root_of(m)) is not None}     # of the places the loop outlives
        for b in fresh:
            self.own.reinit(b)                        # the `for` binding is a fresh binding on every iteration (5.3)
        self.facts = header.copy()
        if item is not None:
            self.own.obligations[item.text] = (item, self.depth + 1)
        self.walk_block(block, env)
        self.facts = header
        self.ctx.pop()
        self.loop_labels.pop()
        _, _, breaks, break_owns, continue_owns = self.break_frames.pop()
        if cond is not None:
            # a `while` condition is evaluated on every iteration (5.3), and the body returns to it: at its normal
            # end or at a `continue`. A `move` in the condition is a use after the move on the next evaluation
            # unless every path back re-assigns the place (7.4; D-448).
            back = continue_owns + [self.own]
            for path, mtok in self.move_markers(cond):
                if any(o.is_moved(path) for o in back):
                    self.own_err("E-OWN-020", f"`move {path}` runs on every iteration of a `while` (5.3), and `{path}` is moved where the body returns to the condition: bind the value before the loop, or re-assign `{path}` in the body", mtok, path, "move in a re-entered condition", "LANG-07-04")
        # 7.4: a place moved on a path that leaves the loop is moved after it: the header with the condition false (the
        # body not run, or run to a `continue`) and every `break`, whatever the body's end leaves (D-3072)
        for o in ([entry] + continue_owns if exits_at_header else []) + break_owns:
            self.own.moved |= {m for m in o.moved if env.lookup(root_of(m)) is not None}     # a binding of the body's own is gone
        # 7.3: a loan is live at the loop's exit when it is live on any path that leaves it: the header with the condition
        # false (the body not run, or run to its end or to a `continue`) and every `break`; a body that ends a loan
        # (`t = null`) ends it on its own path only (D-362). The loans of bindings declared inside the loop are over.
        for o in ([entry] + continue_owns if exits_at_header else []) + break_owns:
            for l in o.loans:
                if l.holder is not None and l.depth <= self.depth and not any(l.owner == m.owner and l.mode == m.mode and l.holder == m.holder for m in self.own.loans):
                    self.own.loans.append(l)
        return breaks

    def for_stmt(self, inner, env: Env):
        ts = direct_tokens(inner)
        var = ts[[t.text for t in ts].index("for") + 1]
        moving = "move" in [t.text for t in ts]
        src = next((c for c in children(inner) if name(c) in ("expr", "rangeExpr", "place")), None)
        elem: Type = Unknown("loop variable")
        if name(src) == "rangeExpr":
            self.infer(src, env)
            rk = children(src)
            lo_t, hi_t = self.infer(rk[0], env), self.infer(rk[2], env)
            li, hi_ = self.interval_of(lo_t), self.interval_of(hi_t)
            elem = INT
            if li is not None and hi_ is not None:
                top = hi_[1] - (1 if rk[1].text == "..<" else 0)
                if li[0] <= top:
                    elem = Refined(INT, li[0], top)      # the index has the interval of the range (5.3, 6.3)
        else:
            src_type = self.infer(src, env) if name(src) != "place" else self.place_type(src, env)
            st = strip(src_type)
            if name(src) != "place" and self.path_of_expr(src) is None:
                self.hand_on(src)                       # the loop walks the value and owns it (R28)
                self.charge_fresh(src_type, tokens(src)[0])
            forwarded = self.collection_representation(st)
            if forwarded is not None:
                nd, st = forwarded
                if moving and self.foreign(nd):
                    self.rec("E-NAM-004", f"consuming iteration of {nd.name} is visible only in its declaring module {nd.module}", "LANG-04-09", tokens(src)[0], {"name": "consume", "candidates": []})
            if isinstance(st, Refined): st = st.base
            if isinstance(st, Named) and not st.package and st.name in ("List", "ListView", "Array", "Set", "FixedList") and st.args:
                elem = st.args[0]
                if moving and st.name == "ListView":
                    self.typ("E-TYP-040", "a ListView only loans its elements and is not Consumable; iterate it by read loan", var, "Consumable[T, I]", st.show(), "for")
            elif isinstance(st, Named) and not st.package and st.name in ("Map", "OrderedMap", "FixedMap") and len(st.args) >= 2:
                elem = TupleT((st.args[0], st.args[1]))
            elif known(st):
                d = self.decl_of(st)
                protocol = "Consumable" if moving else "Iterable"
                iterable = d is not None and any(i.interface_key() == protocol for i in d.implements)
                if iterable:
                    it = next(i for i in d.implements if i.interface_key() == protocol)
                    elem = self.subst(it.args[0], self.recv_subst(st, d)) if it.args else Unknown()
                    if moving:
                        consume = d.methods.get("consume")
                        if consume is not None:
                            self.import_call(self.callee_summary(d, consume, self.method_label(d, "consume")), var, None, [], env, False, [])
                            cursor = self.subst(consume.ret, self.recv_subst(st, d))
                            if self.is_linear(cursor):
                                self.obl_err("E-OBL-003", f"the consuming cursor {cursor.show()} is linear, but Consumer.next returning null does not consume the cursor; transfer the contents to a standard collection before looping (5.3)", var, f"{var.line}:{var.col}", "cursor", "LANG-10-02")
                            cd = self.decl_of(cursor)
                            advance = cd.methods.get("next") if cd is not None else None
                            if advance is not None:
                                self.import_call(self.callee_summary(cd, advance, self.method_label(cd, "next")), var, None, [], env, False, [])
                else:
                    self.typ("E-TYP-040", f"`for` over {st.show()}, which is not {protocol}", tokens(src)[0], f"{protocol}[T, I]", st.show(), "for")
        e = Env(env)
        self.widen(find(inner, "block"))
        src_path = self.path_of_place(src) if name(src) == "place" else self.path_of_expr(src)
        if not moving and src_path is None and name(src) != "rangeExpr" and self.is_linear(st):
            self.obl_err("E-OBL-001", "reading iteration loans a temporary linear collection which is dropped after the loop; bind it and use consuming iteration", tokens(src)[0], f"{tokens(src)[0].line}:{tokens(src)[0].col}", "temporary iterable")
        if src_path is not None and name(src) != "rangeExpr":
            if moving:
                self.use_place(src_path, tokens(src)[0], "move", env)
                self.own.move(src_path)
            elif self.is_bearing(st if 'st' in dir() else Unknown()):
                self.own.add_loan(src_path, "alias", f"for@{tokens(src)[0].line}", self.depth + 1, tokens(src)[0].line)   # read loan for the whole loop (7.5)
        if var.text != "_":
            e.set(var.text, elem, mutable=False, kind="for")
            self.own.reinit(var.text)                     # a new binding: a moved earlier binding of the name is gone (5.3)
            self.set_fact(var.text, elem)
            if src_path is not None and not moving and name(src) != "rangeExpr" and self.is_bearing(elem):
                self.own.holders[var.text] = self.own.add_loan(src_path, "alias", var.text, self.depth + 1, tokens(src)[0].line)   # item is a read loan of each element (5.3)
            if iv.RANGED_LENGTH_FACT and name(src) == "rangeExpr" and children(src)[1].text == "..<":
                cp = self.count_receiver(children(src)[2])
                # D-71: the body must neither assign nor exclusively loan `p`, a prefix of it or a field of it
                if cp is not None and not any(iv.overlaps(q, cp) for q in self.assigned_places(find(inner, "block"))):
                    self.facts.below[var.text] = frozenset({cp})     # a fresh binding each iteration
            if name(src) == "rangeExpr" and children(src)[1].text == "..<":
                # `0..<a.count()` of an `Array[T, N]` stays below N whatever the body does to the array (D-1891)
                n = self.array_count(children(src)[2])
                if n is not None:
                    self.facts.ints[below_key(var.text)] = (n, n)
        linear = moving and self.is_linear(elem)
        if linear:
            self.linear_loops.append((self.depth, var))
        self.loop_body(inner, find(inner, "block"), e, fresh=[var.text] if var.text != "_" else [])
        if linear:
            self.linear_loops.pop()

    # ---- function exits (5.4) ------------------------------------------------------------
    def terminates(self, block, gives: bool = True) -> bool:
        """Whether the block's end is unreachable. `give` ends only its own match arm or if-expression branch (5.5), so
        it ends the block when `gives` (the block is in that arm or branch, not in a match nested in it, D-76)."""
        sts = [c for c in children(block) if name(c) == "statement"]
        if not sts:
            return False
        last = sts[-1]
        inner = children(last)[0]
        n = name(inner)
        if n is None:
            w = direct_tokens(last)[0].text
            return w in ("return", "fail", "recover", "break", "continue") or (w == "give" and gives)
        if n == "ifStmt":
            blocks = [c for c in children(inner) if name(c) == "block"]
            has_else = sum(1 for c in children(inner) if isinstance(c, Token) and c.text == "else") > sum(1 for c in children(inner) if isinstance(c, Token) and c.text == "if") - 1
            return has_else and all(self.terminates(b, gives) for b in blocks)
        if n == "loopStmt":
            return not any(t.text == "break" for t in tokens(inner))
        if n == "exprStmt":
            e = children(inner)[0]
            ts = tokens(e)
            if ts and ts[0].text == "fail":
                return True
            m = find(e, "matchExpr")
            if m is not None and ts and ts[0].text == "match":
                arms = [_a for _a in children(m) if name(_a) == "matchArm"]
                return bool(arms) and all(self.arm_terminates(a, gives=False) for a in arms)
            return self.never_call(e)
        if n == "block":
            return self.terminates(inner, gives)
        if n == "scopeStmt":
            return self.terminates(find(inner, "block"), gives)
        return False

    def arm_terminates(self, arm, gives: bool = True) -> bool:
        body = [c for c in children(arm) if name(c) in ("expr", "block")][-1]
        if name(body) == "block":
            # in a nested match, a `give` anywhere in the arm continues after the match (D-76)
            return not (not gives and self.gives_to(body)) and self.terminates(body, gives)
        ts = tokens(body)
        return bool(ts) and (ts[0].text == "fail" or self.never_call(body))

    def gives_to(self, node) -> bool:
        """Whether the node holds a `give` that ends the arm or branch the node is in, not one nested in it (5.5)."""
        for c in children(node):
            if isinstance(c, Token):
                if c.text == "give":
                    return True
            elif name(c) not in ("matchExpr", "ifExpr", "lambda") and self.gives_to(c):
                return True
        return False

    def never_call(self, e) -> bool:
        """A call whose declared result is Never."""
        pe = find(e, "postfixExpr")
        if pe is None:
            return False
        kids = children(pe)
        pk = children(kids[0])
        if len(pk) == 1 and isinstance(pk[0], Token) and pk[0].kind == "LOWER":
            fd = self.table.get(pk[0].text)
            return fd is not None and fd.kind == "func" and fd.sig is not None and fd.sig.ret == NEVER
        tr = find(kids[0], "typeRef")
        mn = find(kids[0], "memberName")
        if tr is not None and mn is not None:
            d = self.decl_of(self.dc.type_of_ref(tr, receiver=True))
            sig = d.methods.get(tokens(mn)[0].text) if d is not None else None
            return sig is not None and sig.ret == NEVER
        return False

    def body(self, body, env: Env, ret: Type, head_tok: Token, label: str):
        b = children(body)[0] if body is not None and children(body) and name(children(body)[0]) == "block" else None   # the body itself, not a lambda block inside an expression body
        if b is not None:
            self.walk_block(b, env)
            if not self.terminates(b):
                # a path reaches the end of the body: what the parameters still hold is dropped there, as at a `return` (6.12)
                self.report_open(0, "at the end of the body")
                if known(ret) and ret != VOID:
                    self.typ("E-TYP-110", f"{label} returns {ret.show()} but a path reaches the end of its body without `return`, `fail` or a Never call", head_tok, ret.show(), "fall-through", label, "LANG-05-05")
                else:
                    self.obs_exit("success", head_tok, "the end of the body")
        else:
            e = find(body, "expr")
            if not self.inert_tokens(tokens(e)):
                self.drop_risk(None)
            self.carried_temps = []
            recording = self.lends_result(ret)                   # the parts of a `from` result are judged by their types (D-381)
            outer_tag = self.begin_statement()                   # an expression body is the statement `return e` (R28)
            t = self.infer(e, env, expected=ret)
            self.hand_on(e)
            self.end_statement(outer_tag)
            self.note_future_return(t)
            # the body's value is returned: a future in it that borrows a temporary outlives it (12.3; D-31)
            temps, self.carried_temps = self.carried_temps, []
            self.temporaries_kept(temps)
            if known(ret):
                self.expect_value(self.fine_type(e, t), ret, e, f"{label} result", returned=True)
                self.loan_into_owned(t, ret, tokens(e)[0], f"the {label} result")
                self.owned_into_lent(t, ret, e, env)
            if recording:
                self.node_types = None
            # an expression body is the return of its expression: an existing place needs a marker (7.1; X-118), and the
            # loans the value keeps are judged against the declared origin as a `return`'s are (7.6; D-395)
            self.check_returned_loans(e, t, env, "body")
            self.report_open(0, "at the expression body")       # the expression body is the return: what the parameters still hold is dropped there (6.12)
            self.obs_exit("success", tokens(e)[0], "the expression body")
            return t
        return None

    def params_env(self, sig: Sig, env: Env) -> Env:
        e = Env(env)
        for pn, pt, mode in sig.params:
            kind = {"editable": "editable", "owned": "owned"}.get(mode.lstrip("."), "param")
            if mode == "" and isinstance(strip(pt), FnT) and strip(pt).kind == "fn mut":
                kind = "editable"
            e.set(pn, futures.parameter_type(pt, pn), mutable=False, kind=kind)
        return e

    # ---- module ------------------------------------------------------------------------
    def effect_declarations(self, mtree):
        key = id(mtree)
        if key not in self.module_declarations:
            self.module_declarations[key] = tree_mod.declarations(mtree)
        return self.module_declarations[key]

    def effect_units(self, mtree):
        return ([('decl', d.name) for d in self.table.decls.values() if d.module == self.module]
                + [('implement', i) for i, b in enumerate(self.table.implement_blocks) if b[2] == self.module]
                + [('extend', i) for i, e in enumerate(self.table.extensions) if e.module == self.module and e.via is None]
                + [('test', i) for i, d in enumerate(self.effect_declarations(mtree)) if d['kind'] in ('test', 'property')])

    def run(self, mtree):
        """Resolve reads once, then close only changed callers in SCC dependency order."""
        from checker import web_sessions
        del iv.LOG[:]
        saved = len(self.records)
        self.final_pass = False
        self.summaries.clear()
        work = Worklist()
        root = (id(self.dc.lib), self.module)
        self.effect_modules[root] = (self.dc, self.summaries)
        self.effect_required.add(root)
        contexts, jobs = {}, []
        # the summaries of the modules an earlier check of this session converged, which this check takes as they are
        # instead of converging them again (converged_effects, keep_converged; D-2238)
        kept = None
        if self.dc.session is not None:
            kept = getattr(self.dc.session, "effect_summaries", None)
            if kept is None:
                kept = self.dc.session.effect_summaries = {}
        taken = set()
        self.effect_shared = (root, kept, taken) if kept is not None else None
        while True:
            for key in sorted(self.effect_required - contexts.keys()):
                if key in taken:
                    contexts[key] = None                 # converged already: no units to run
                    continue
                home, summaries = self.effect_modules[key]
                typer = self if key == root else Typer(home)
                tree = mtree if key == root else home.lib.modules[home.module_name].tree
                web_sessions.prepare(typer, tree)
                typer.effect_modules = self.effect_modules
                typer.effect_required = self.effect_required
                typer.effect_worklist = work
                typer.summaries = summaries
                typer.final_pass = False
                typer.effect_shared = self.effect_shared
                contexts[key] = (typer, tree)
                for unit in typer.effect_units(tree):
                    assert work.add() == len(jobs)
                    jobs.append((key, unit))
            job = work.next()
            if job is None:
                break
            key, unit = jobs[job]
            typer, tree = contexts[key]
            saved_records = len(typer.records)
            work.begin(job)
            typer.run_once(tree, unit=unit)
            work.finish()
            del typer.records[saved_records:]
        self.summary_evaluations = {(key[1], unit): count for (key, unit), count in zip(jobs, work.evaluations)}
        for context in contexts.values():
            if context is not None:
                context[0].effect_worklist = None
                context[0].effect_shared = None
        self.effect_shared = None                    # the final pass converges nothing: it takes nothing kept
        if kept is not None:
            self.keep_converged(work, jobs, contexts, root, kept)
        del self.records[saved:]
        self.final_pass = True
        self.pool_calls, self.pool_facts, self.pool_launches, self.pool_receivers = {}, {}, [], {}
        result = self.run_once(mtree)
        pool_placement.report(self, call_name_token)
        self.one_error_declaration()
        return result

    def keep_converged(self, work, jobs, contexts, root, kept):
        """Keep in the session the converged summaries of every other module this run converged whose summaries do not
        depend, through the summaries its units last read, on the module being checked (D-2238). A later check of the
        session whose own module is not among them takes them as they are (`converged_effects`): they are the least
        fixed point of the same units over the same declarations, whatever order a worklist visits them in. With
        FORTIS_EFFECT_SHARE_VERIFY=1 nothing is taken, and a module converged again is compared with what was kept."""
        reads: Dict[tuple, set] = {}
        for job, (key, _unit) in enumerate(jobs):
            reads.setdefault(key, set()).update(read[0] for read in work.reads[job])

        def closure(start):
            seen, todo = set(), [start]
            while todo:
                key = todo.pop()
                if key in seen:
                    continue
                seen.add(key)
                if contexts.get(key, ()) is None:     # taken as kept: its own dependencies were kept with it
                    seen |= kept[key][2]
                    continue
                todo.extend(reads.get(key, ()))
            return frozenset(seen)

        def shown(table):
            return {label: (s.semantic_key(), sorted((e, getattr(t, "line", None), getattr(t, "col", None), str(getattr(t, "text", t)))
                                                     for e, t in s.sites.items()))
                    for label, s in table.items()}

        verify = os.environ.get(EFFECT_SHARE_VERIFY_ENV) == "1"
        for key, context in contexts.items():
            if context is None or key == root:
                continue
            home, summaries = self.effect_modules[key]
            if getattr(home, "effect_home", None) is None:    # a mixin's context, made as `run_mixin_body` makes it
                continue
            depends = closure(key)
            if root in depends:
                continue
            if key not in kept:
                kept[key] = (home, summaries, depends)
            elif verify and kept[key][0].effect_home == home.effect_home and kept[key][0].entry_module == home.entry_module:
                if shown(kept[key][1]) != shown(summaries):
                    raise AssertionError(f"kept effect summaries of {key[1]} differ from a fresh convergence (D-2238)")

    def run_once(self, mtree, check_mixins=True, unit=None):
        self.elaborations = []
        self.module_tree = mtree           # read by `module_names` only when a correction needs it (D-2012, D-2015)
        for imp in tree_mod.imports(mtree):
            path = ".".join(imp["path"])
            if imp["members"] is None:
                self.aliases[imp["alias"] or imp["path"][-1]] = path
            else:
                for m in imp["members"]:
                    d = self.table.get(m)
                    if d is not None and d.module == path and not d.exported and d.kind != "unknown":
                        self.rec("E-NAM-004", f"{path} does not export `{m}`", "LANG-04-09", imp["token"], {"name": m, "candidates": sorted(k for k, v in self.table.decls.items() if v.module == path and v.exported)})
        for d in [d for d in self.table.decls.values() if d.module == self.module and (unit is None or unit == ("decl", d.name))]:
            self.check_storage_decl(d)
            if d.kind == "func" and d.sig is not None:
                if d.exported:
                    self.check_exported_sig(d.sig, d.name, self.dc.tok_of(d))
                self.check_result_origin(d.sig, d.name, self.dc.tok_of(d))
                self.check_param_defaults(d.sig, d.name)
                self.check_ignorable(d.sig, d.name)
                self.param_default_tparams(d.sig, list(d.sig.type_params))
                if d.sig.body is not None:
                    self.current_aspects = list(d.aspects)
                    self.run_body(d.sig, None, "self", self.dc.tok_of(d), f"function {d.name}")
                    self.current_aspects = []
            elif d.kind == "aspect" and self.final_pass:
                self.check_aspect_decl(d)
                ap = tree_mod.child(d.node, "aspectParams") if d.node is not None else None
                if ap is not None:
                    self.check_defaults([c for c in children(ap) if name(c) == "param"], {pn: pt for pn, pt, _ in d.aspect["params"]}, f"aspect {d.name}")
            elif d.kind in ("class", "enum"):
                self_t = d.as_named(tuple(TypeParam(p) for p in d.type_params))
                if not d.type_params:
                    self.check_interface_terms(d, self_t, self.dc.tok_of(d))
                if d.lifetime is not None:
                    self.own_err("E-OWN-053", f"{d.name} declares the lifetime parameter `{d.lifetime}`: stored loans are not in Language 1.0 (7.7, X-137); own the value, copy it, hold a Shared, or pass it to each call", self.dc.tok_of(d), d.name, "stored loan", "LANG-07-06")
                for fname, (ft, exp, _) in d.fields.items():
                    if d.exported and exp:
                        self.check_type_exported(ft, f"{d.name}.{fname}", self.dc.tok_of(d))
                for m in children(d.node):
                    fd = find(m, "fieldDecl") if name(m) in ("classMember", "enumMember") else None
                    ce = next((c for c in children(fd) if name(c) == "constExpr"), None) if fd is not None else None
                    if ce is not None:
                        # outside every body: a default cannot create the capabilities (D-149)
                        self.decl_context(f"default of {d.name}.{direct_tokens(fd)[0].text}")
                        want = self.dc.type_of(find(fd, "type"))
                        # a generic class's field default is typed with its type parameters in scope (X-180)
                        saved_scope, self.tparams_in_scope = self.tparams_in_scope, set(d.type_params)
                        try:
                            self.expect(self.infer(ce, Env(), expected=want), want, tokens(ce)[0], f"default of `{direct_tokens(fd)[0].text}`")
                        finally:
                            self.tparams_in_scope = saved_scope
                        self.const_tparams(ce, list(d.type_params))
                    # an enum's member is the class member `enumMember` wraps, so its constant is checked as a class's
                    # (D-1874)
                    member = tree_mod.child(m, "classMember") if name(m) == "enumMember" else m
                    cd = tree_mod.child(member, "constDecl") if name(member) == "classMember" else None
                    cce = tree_mod.child(cd, "constExpr") if cd is not None else None
                    if cce is not None:
                        # a class constant is a constant like a module's (D-149)
                        ctok = next((t for t in direct_tokens(cd) if t.kind == "LOWER"), None)
                        cname = ctok.text if ctok is not None else "?"
                        self.decl_context(f"const {d.name}.{cname}")
                        # a constant built from itself has no value (4.2, 9.3; X-1317, D-2072)
                        self.report_const_cycle(("assoc", d.module, d.name, cname), ctok or tokens(cce)[0])
                        cty = tree_mod.child(cd, "type")
                        want = self.dc.type_of(cty) if cty is not None else None
                        ct = self.infer(cce, Env(), expected=want)
                        if want is not None:
                            self.expect(ct, want, tokens(cce)[0], f"const `{cname}`")
                        elif known(strip(ct)) and cname in d.constants:
                            # an unannotated constant's type is its initialiser's, as a module constant's (D-54.4, X-1317)
                            self.note_inferred_const(d.module, f"{d.name}.{cname}", ct)
                        if d.exported and cname in d.exported_consts:
                            # an exported constant's type is exported, as a module constant's (4.4; X-1318)
                            used = want if want is not None else ct
                            if known(strip(used)):
                                self.check_type_exported(used, f"{d.name}.{cname}", ctok or tokens(cce)[0])
                        # the constant an interface declares has the interface's type (9.3, 9.5; D-65)
                        ctype = want if want is not None else ct
                        for i in d.implements:
                            idecl = self.dc.resolve_type(i)
                            if idecl is not None and idecl.kind == "interface" and cname in idecl.constants and known(idecl.constants[cname]):
                                itype = self.dc.subst(idecl.constants[cname], dict(zip(idecl.type_params, i.args)))
                                # DQ3 (X-889, X-894; D-1009): the constant implements the interface's by the conversion
                                # rule, so `const fallback: Plain` meets `const fallback: dynamic Getter` when Plain
                                # implements Getter; the class keeps its precise type
                                positions = dynamic_positions(ctype, itype)
                                if positions and all(self.converts(h, w) for h, w in positions):
                                    ctype = converted(ctype, itype)
                                if assignable(self.dc, ctype, itype)[0] is False:
                                    cshown, ishown = diagnostic_types(ctype, itype)
                                    if is_strlit(ctype): cshown = "a string literal"
                                    self.typ("E-TYP-080", f"{d.name}.{cname} does not satisfy {i.name}.{cname}: {cshown} is not {ishown} (9.5)", tokens(cce)[0], ishown, cshown, cname, "LANG-09-03")
                    if cce is not None:
                        # an associated call on a type parameter in a class or enum constant (E-TYP-170, X-180)
                        self.const_tparams(cce, list(d.type_params))
                    cl = find(m, "cleanupDecl") if name(m) == "classMember" else None
                    if cl is not None:
                        self.facts, self.own, self.depth, self.eff = Facts(), Owners(), 0, Summary()   # a fresh activation (9.4)
                        self.reported, self.schema, self.caps_calls, self.discharges = set(), None, 0, []
                        self.current_label = f"cleanup {d.name}"
                        self.self_type, self.self_mode = self_t, "editable self"
                        self.ret_type, self.in_try, self.ctx, self.loop_labels = VOID, False, ["function"], []
                        # a generic class's cleanup: its type parameters and `where` bounds are in force, as in its methods (X-180)
                        saved_scope, saved_bounds = (self.tparams_in_scope, self.where_in_scope), self.dc.tparam_bounds
                        self.tparams_in_scope = set(d.type_params)
                        self.where_in_scope = list(d.where or [])
                        bounds: Dict[str, Set[str]] = {}
                        for tp, iface in list(d.where or []):
                            bounds.setdefault(tp, set()).add(iface.interface_key())
                        self.dc.tparam_bounds = bounds
                        try:
                            self.walk_block(find(cl, "block"), Env())
                        finally:
                            (self.tparams_in_scope, self.where_in_scope), self.dc.tparam_bounds = saved_scope, saved_bounds
                        if self.eff.needs_auth and not self.receiver_authorities(self_t):
                            # cleanup is a method: the authority it uses is one its class holds in a field (11.6, X-270; D-173)
                            self.eff_err("E-EFF-010", f"cleanup {d.name} performs I/O, but {d.name} holds no Authority in a field: a cleanup uses the authority its class holds (11.6)",
                                         self.eff.sites.get("io", tokens(cl)[0]), "an Authority field", "io", f"cleanup {d.name}", "LANG-11-07")
                        self.publish_summary(f"cleanup {d.name}", self.eff)      # contributes to every function that may drop the type (11.3)
                        self.self_type, self.ret_type, self.ctx = None, None, []
                for mname, sig in d.methods.items():
                    if d.exported and sig.exported:
                        self.check_exported_sig(sig, f"{d.name}.{mname}", sig.node and tokens(sig.node)[0] or self.dc.tok_of(d))
                    self.check_result_origin(sig, f"{d.name}.{mname}", sig.node and tokens(sig.node)[0] or self.dc.tok_of(d))
                    self.check_param_defaults(sig, f"{d.name}.{mname}")
                    self.check_ignorable(sig, f"{d.name}.{mname}")
                    self.param_default_tparams(sig, list(d.type_params) + list(sig.type_params))
                    if sig.body is not None:
                        self.current_aspects = list(sig.aspects)
                        try:
                            self.run_body(sig, self_t, sig.receiver or "self", tokens(sig.node)[0] if sig.node is not None else self.dc.tok_of(d), f"method {d.name}.{mname}")
                        finally:
                            self.current_aspects = []
                # a `convert` member's body is a method body (6.13, X-551): `convert to T` has the receiver `self` and
                # returns `T`; `convert from S(s)` binds the source `s` and returns the declaring type
                for cvm in d.converts:
                    sig = cvm.sig
                    stok = tokens(sig.node)[0]
                    if d.exported and sig.exported:
                        self.check_exported_sig(sig, f"{d.name}.{sig.name}", stok)
                    self.check_result_origin(sig, f"{d.name}.{sig.name}", stok)
                    if sig.body is not None:
                        self.run_body(sig, self_t if cvm.direction == "to" else None, sig.receiver or "self", stok, f"method {d.name}.{sig.name}")
                # Every application is typed in the mixin's lexical module, with the applying class as self (9.6).
                for mx in d.mixins if check_mixins else []:
                    md = self.dc.resolve_type(mx)
                    if md is None or md.kind != "mixin":
                        continue
                    have = set(d.methods) | self.dc.interface_members(d)
                    if any(r.startswith("requires:") and r.split(":", 1)[1] not in have for r in md.methods):
                        continue
                    for mname, msig in md.methods.items():
                        if mname.startswith("requires:") or mname in d.methods or msig.body is None:
                            continue
                        self.run_mixin_body(md, d, msig, self_t)
            elif d.kind == "mixin":
                pass                        # a mixin's bodies are checked at each application site (9.6), above
            elif d.kind == "const":
                ce = tree_mod.child(d.node, "constExpr")
                if ce is not None:
                    # typed whether or not it is annotated, outside every body: a constant cannot create the capabilities (D-149).
                    # an unannotated constant's type is its initialiser's, stored for later uses (D-54.4)
                    self.decl_context(f"const {d.name}")
                    # a constant built from itself has no value (4.2; X-1317, D-2072)
                    self.report_const_cycle(("const", d.module, d.name), self.dc.tok_of(d))
                    annotated = tree_mod.child(d.node, "type") is not None
                    t = self.infer(ce, Env(), expected=d.alias if annotated else None)
                    if annotated:
                        self.expect(t, d.alias, tokens(ce)[0], f"const `{d.name}`")
                    elif known(strip(t)):
                        d.alias = t
                        self.note_inferred_const(d.module, d.name, t)
                if d.exported and d.alias is not None and known(strip(d.alias)):
                    self.check_type_exported(d.alias, d.name, self.dc.tok_of(d))
            elif d.kind == "type" and d.exported and d.alias is not None:
                self.check_type_exported(d.alias, d.name, self.dc.tok_of(d), allow_structural=True)
            elif d.kind == "interface":
                for mname, sig in d.methods.items():
                    if d.exported:
                        self.check_exported_sig(sig, f"{d.name}.{mname}", self.dc.tok_of(d))
                    self.check_param_defaults(sig, f"{d.name}.{mname}")
                    self.param_default_tparams(sig, list(d.type_params) + list(sig.type_params))
        for i, blk in enumerate(self.table.implement_blocks):
            if unit is not None and unit != ("implement", i):
                continue
            iface, target, module, node = blk
            if module != self.module:
                continue
            for m in [c for c in children(node) if name(c) == "implementMember"]:
                head = find(m, "methodHead")
                if head is not None:
                    sig = self.dc.signature(head, True, find(m, "funcBody"))
                    self.check_param_defaults(sig, f"{target.name}.{sig.name}")
                    tdecl = self.decl_of(target)
                    self.param_default_tparams(sig, list(getattr(tdecl, "type_params", []) or []) + list(sig.type_params))
                    if sig.body is not None:
                        self.run_body(sig, target, sig.receiver or "self", tokens(head)[0], f"method {target.name}.{sig.name}")
        for i, ext in enumerate(self.table.extensions):
            if ext.module != self.module or ext.via is not None or unit is not None and unit != ("extend", i):
                continue
            # an extension method's body is a method of its target written in this module (9.9); its summary is published
            # under its label, which every caller reads
            sig = ext.sig
            tok = tokens(sig.node)[0]
            if sig.exported:
                self.check_type_exported(ext.target, ext.label, tok)
                self.check_exported_sig(sig, ext.label, tok)
            self.check_result_origin(sig, ext.label, tok)
            self.check_param_defaults(sig, ext.label)
            self.check_ignorable(sig, ext.label)
            self.param_default_tparams(sig, list(sig.type_params))
            if sig.body is not None:
                self.current_aspects = []
                self.run_body(sig, ext.target, sig.receiver or "self", tok, ext.label)
        for i, d in enumerate(self.effect_declarations(mtree)):
            if (unit is None or unit == ("test", i)) and d["kind"] in ("test", "property"):
                self.run_test_body(d["node"], d["kind"], d["token"])       # 14: test bodies are typed like try bodies
        return self.records

    def run_test_body(self, node, kind: str, tok: Token):
        """A test body is a block whose implicit function is `try` (14); rows are bound by `as` and typed by use."""
        self.facts, self.own, self.depth, self.eff = Facts(), Owners(), 0, Summary()
        self.reported, self.schema, self.caps_calls, self.discharges = set(), None, 0, []
        self.current_label = f"test {tok.text if tok is not None else ''}"
        env = Env()
        ts = direct_tokens(node)
        words = [t.text for t in ts]
        rows = [c for c in children(node) if name(c) == "caseRow"]
        self.row_name, self.row_uses = None, {}
        self.row_source_types = {}
        for row in rows:
            lit = tree_mod.child(row, "recordLit")
            fields = [c for c in children(lit) if name(c) == "ident"]
            values = [c for c in children(lit) if name(c) == "expr"]
            for field, value in zip(fields, values):
                ts_ = tokens(value)
                if len(ts_) != 1 or ts_[0].kind not in ("STR", "RAW", "INT", "FLOAT", "DEC", "BYTES") and ts_[0].text not in ("true", "false"):
                    continue
                hint = concrete(literal_type(ts_[0]))
                if isinstance(hint, Refined): hint = hint.base
                nm = tokens(field)[0].text
                if nm in self.row_source_types and self.row_source_types[nm] != hint:
                    hint = Unknown("mixed row sources")
                self.row_source_types[nm] = hint
        if kind == "test" and "as" in words:
            self.row_name = words[words.index("as") + 1]
            env.set(self.row_name, Unknown("test row"), mutable=False, kind="let")
        self.authority_scope = set()
        if kind == "test":
            from checker.testing import test_capability
            seen = set()
            names = {self.row_name} if self.row_name is not None else set()
            pl = tree_mod.child(node, "paramList")
            for param in children(pl) if pl is not None else []:
                if name(param) != "param": continue
                pts = direct_tokens(param)
                pt = find(param, "paramType")
                t = self.dc.type_of(find(pt, "type")) if pt is not None else Unknown("test parameter")
                cap = test_capability(self.dc, t)
                plain = pt is not None and not direct_tokens(pt) and pts and pts[0].kind == "LOWER" and not any(x.text in ("=", "...") for x in pts)
                if cap is None or cap in seen or not plain or pts[0].text in names:
                    reason = f"test parameter {t.show()} must have a distinct name and supported capability type, without a mode or default (14)"
                    self.dc.rec("E-TST-002", reason, "LANG-14-06", pts[0] if pts else tok, {"type": t.show(), "reason": reason})
                if cap is not None:
                    seen.add(cap)
                    self.eff.authorities.add(cap)
                    self.authority_scope.add(t.interface_key())
                if pts and pts[0].kind == "LOWER":
                    pn = pts[0].text
                    names.add(pn)
                    env.set(pn, t, mutable=False, kind="param")
                    if cap is not None:
                        self.own.holders[pn] = self.own.add_loan(pn, "alias", pn, 0, pts[0].line)
        if kind == "property":
            minimum_input = 1
            pl = find(node, "paramList")
            for p in ([c for c in children(pl) if name(c) == "param"] if pl is not None else []):
                pts = direct_tokens(p)
                pt = find(p, "paramType")
                if pt is not None and pts and pts[0].kind == "LOWER":
                    parameter_type = self.dc.type_of(find(pt, "type"))
                    from checker.testing import checked_domain, minimum_size, MAX_SIZE
                    try:
                        minimum_input += minimum_size(checked_domain(self.dc, parameter_type))
                        if minimum_input > MAX_SIZE:
                            raise ValueError(f"minimum input size exceeds generation bound {MAX_SIZE}")
                    except ValueError as error:
                        self.dc.rec("E-TST-001", str(error), "LANG-14-05", pts[0], {"type": parameter_type.show(), "reason": str(error)})
                    env.set(pts[0].text, parameter_type, mutable=False, kind="param")
        self.self_type, self.self_mode = None, "self"
        self.ret_type, self.in_try, self.ctx, self.loop_labels = VOID, True, ["function"], []
        blk = [c for c in children(node) if name(c) == "block"][-1]
        self.test_body = True                       # `or fail` is implied in the body (14, X-345)
        self.test_block = blk                       # where `Authenticators.of`'s proof follows a test's locals (D-2871)
        self.in_test_code = True
        for init in outcome_lets(blk):
            self.mark_consumed(init)                # a binding the body consumes as an outcome keeps it (14)
        try:
            self.walk_block(blk, env)
            if rows:
                self.check_rows(rows)           # every row literal against how the body uses the row's fields (14, D-50.3)
        finally:
            self.test_body = False
            self.test_block = None
            self.in_test_code = False
            self.row_name, self.row_uses = None, {}
        self.publish_summary(self.current_label, self.eff)         # a test's effects, as a body's (the IR and its validator read it)
        self.self_type, self.ret_type, self.ctx = None, None, []

    def note_row_use(self, prim, pfs, expected) -> None:
        """`row.f` in a `cases` body: the field is read, and where the use expects a type the row literals are checked
        against it (14, D-50.3)."""
        if self.row_name is None or not pfs:
            return
        pk = children(prim)
        if not (len(pk) == 1 and isinstance(pk[0], Token) and pk[0].text == self.row_name):
            return
        k = children(pfs[0])
        if not (k and isinstance(k[0], Token) and k[0].text == "." and len(k) > 1 and name(k[1]) == "memberName"):
            return
        wants = self.row_uses.setdefault(tokens(k[1])[0].text, [])
        if len(pfs) == 1 and expected is not None and known(strip(expected)) and all(w.show() != expected.show() for w in wants):
            wants.append(expected)

    def check_rows(self, rows) -> None:
        """Every row literal of a `cases` table is checked against how the body uses the row's fields (14): a field passed
        where a type is expected is checked as that literal would be at the use (E-REF-001 for a refined parameter), and
        a row that lacks a field the body reads is E-TYP-050 (D-50.3)."""
        env = Env()
        uses = dict(self.row_uses)
        for row in rows:
            label = direct_tokens(row)[0]
            lit = find(row, "recordLit")
            if lit is None:
                continue
            kids = children(lit)
            ks = [tokens(k)[0] for k in kids if name(k) == "ident"] or [k for k in kids if isinstance(k, Token) and k.kind in ("LOWER", "UPPER", "KW")]
            es = [c for c in kids if name(c) == "expr"]
            present = {k.text for k in ks}
            for k, e in zip(ks, es):
                wants = uses.get(k.text, [])
                if not wants:
                    self.infer(e, env)
                    continue
                t = self.infer(e, env, expected=wants[0])
                for want in wants:
                    self.expect(t, want, tokens(e)[0], f"row field `{k.text}` of {label.text}")
            missing = sorted(f for f in uses if f not in present)
            if missing:
                s = "s" if len(missing) > 1 else ""
                listed = ", ".join(f"`{f}`" for f in missing)
                self.typ("E-TYP-050", f"row {label.text} lacks field{s} {listed} that the body reads", label, ", ".join(missing), "absent", label.text, "LANG-14-01")

    def run_mixin_body(self, mixin: Decl, owner: Decl, sig: Sig, self_t: Named):
        """Keep lexical names and source locations in the mixin's module, and self in the application's (9.6)."""
        saved_publish = self.effect_publish_enabled
        if mixin.module != self.module:
            # Reads keep their lexical identities. Only the applied method's final
            # summary is published under the applying module, after restoring it.
            self.effect_publish_enabled = False
        saved = self.dc, self.table, self.module, self.aliases, self.records, self.summaries
        dc = self.dc
        # The applying module need not be imported anywhere. Make its identity-resolved declarations
        # available without adding their spellings to the mixin's lexical table.
        app_key = (id(dc.lib), self.module)
        saved_app = dc.session.loaded.get(app_key)
        dc.session.loaded[app_key] = self.table
        if mixin.module != self.module:
            lm = dc.lib.modules.get(mixin.module)
            if lm is None:
                raise ValueError(f"mixin module {mixin.module} has no source context")
            dc = DeclChecker(getattr(lm, "library", None) or dc.lib, root_relative(lm.path),
                             mixin.module, mixin.package, dc.session, dc.entry_module)
            dc.load(lm.tree)
            self.aliases = {imp["alias"] or imp["path"][-1]: ".".join(imp["path"])
                            for imp in tree_mod.imports(lm.tree) if imp["members"] is None}
            # Local summary labels belong to the applying module, never to a same-named lexical helper.
            self.summaries = {(label.split(" ", 1)[0] + " " + self.module + "::" + label.split(" ", 1)[1])
                              if label.startswith(("function ", "method ", "cleanup ")) and "::" not in label else label: summary
                              for label, summary in self.summaries.items()}
            summary_key = (id(dc.lib), mixin.module)
            # Lexical helpers share the ordinary worklist. Reads below subscribe this
            # application to their summaries, including a dependency discovered later.
            if summary_key not in self.effect_modules:
                self.effect_modules[summary_key] = (dc, {})
            self.effect_required.add(summary_key)
            self.summaries.update(self.effect_modules[summary_key][1])
        saved_copy_refused, self.copy_refused = self.copy_refused, set()
        saved_conversions, self.conversions = self.conversions, {}
        saved_positions = None
        if mixin.module != saved[2]:
            # These positions describe the current file. A foreign body may use the same line and column.
            saved_positions = self.call_sigs, self.implied_fails, self.implied_regions, self.checked_ops
            self.call_sigs, self.implied_fails, self.implied_regions, self.checked_ops = {}, [], set(), set()
        saved_dc_records = dc.records
        dc.records = []
        self.dc, self.table, self.module, self.records = dc, dc.table, dc.module_name, dc.records
        self.mixin_view = mixin.name
        # a mixin of another module: its positions are another file's, which the pool placement's facts do not mix in
        saved_pool_foreign, self.pool_foreign_view = getattr(self, "pool_foreign_view", False), mixin.module != saved[2]
        label = f"method {owner.name}.{sig.name}"
        try:
            self.run_body(sig, self_t, sig.receiver or "self", tokens(sig.node)[0], label)
            summary = self.summaries[label]
            records = list(dc.records)
            if self.final_pass:
                key = (os.path.abspath(dc.file), os.path.abspath(saved[0].file), owner.name)
                self.mixin_conversions.setdefault(key, {}).update(self.conversions)
        finally:
            dc.records = saved_dc_records
            self.dc, self.table, self.module, self.aliases, self.records, self.summaries = saved
            self.mixin_view = None
            self.pool_foreign_view = saved_pool_foreign
            self.copy_refused = saved_copy_refused
            self.conversions = saved_conversions
            if saved_positions is not None:
                self.call_sigs, self.implied_fails, self.implied_regions, self.checked_ops = saved_positions
            if saved_app is None:
                dc.session.loaded.pop(app_key, None)
            else:
                dc.session.loaded[app_key] = saved_app
        self.effect_publish_enabled = saved_publish
        self.publish_summary(label, summary)
        for record in records:
            record["message"] += f" (mixin {mixin.name} applied to {owner.module}.{owner.name})"
            self.records.append(record)

    def run_body(self, sig: Sig, self_t: Optional[Named], mode: str, head_tok: Token, label: str):
        """Type one body; the owner's and the method's `where` bounds are in force while it is typed (6.10)."""
        if sig.node is not None and sig.contracts:
            at = tokens(sig.node)[0]
            self.function_modifiers[(at.line, at.col)] = sig.modifiers
        saved_bounds = self.dc.tparam_bounds
        bounds: Dict[str, Set[str]] = {}
        owner = self.decl_of(self_t) if self_t is not None else None
        self.head_owner = owner
        for tp, iface in list(getattr(owner, "where", []) or []) + list(sig.where):
            bounds.setdefault(tp, set()).add(iface.interface_key())
        self.dc.tparam_bounds = bounds
        saved_scope = (self.tparams_in_scope, self.where_in_scope, self.mixin_hidden)
        self.tparams_in_scope = set(getattr(owner, "type_params", ()) or ()) | set(sig.type_params)
        self.where_in_scope = list(getattr(owner, "where", []) or []) + list(sig.where)
        # a mixin's body names only its own method's type parameters, never the applier's (9.6; D-960)
        self.mixin_hidden = (set(getattr(owner, "type_params", ()) or ()) - set(sig.type_params)) if self.mixin_view else set()
        saved_tp, self.dc.type_params = self.dc.type_params, self.tparams_in_scope - self.mixin_hidden   # an annotation in the body names them (D-52.7)
        saved_lin, self.dc.linear_params = self.dc.linear_params, set(sig.linear) | set(getattr(owner, "linear", ()))         # its own `T: linear` bounds hold while the body is typed (6.12)
        try:
            for t in [sig.ret] + [p[1] for p in sig.params]:
                self.dc.check_linear_instantiation(t, head_tok)
            return self._run_body(sig, self_t, mode, head_tok, label)
        finally:
            self.head_sig = None            # a modifier's correction names this body's head only (D-1895)
            self.dc.tparam_bounds = saved_bounds
            self.dc.type_params = saved_tp
            self.dc.linear_params = saved_lin
            self.tparams_in_scope, self.where_in_scope, self.mixin_hidden = saved_scope

    def _run_body(self, sig: Sig, self_t: Optional[Named], mode: str, head_tok: Token, label: str):
        # a function with coerced parameters is checked as its body sees them: each has its written type, the coercion's
        # result, owned or lent as that result is; callers see the accepted types (8.5, X-1413)
        coerced = [c for c in sig.coerced.values() if c.target is not None]
        if coerced:
            sig = replace(sig, params=sig.body_params())
        self.drops = {"pending": {}, "hit": set(), "runs": set(), "stack": []}
        self.in_flight, self.handing, self.temps_reported = [], [], set()   # each body's temporaries are its own (R28)
        self.linear_futures, self.call_sites = set(), {}
        self.facts = Facts()
        self.own = Owners()
        self.depth = 0
        self.eff = Summary()
        self.fresh = set()
        # a closure binding is known by name only within the body that binds it: a parameter of another function
        # with the same name is a different callable, whose effects are its declared type's (11.3, D-903)
        self.closures = {}
        self.discharges = []
        self.reported = set()
        self.current_label = label
        self.current_pure = "pure" in self.expanded_mods(sig)
        self.editable_params = {pn for pn, pt, pmode in sig.params if pmode.lstrip(".") == "editable"}
        for pn, pt, pmode in sig.params:
            if pmode in ("", "editable") and self.is_bearing(pt):
                self.own.holders[pn] = self.own.add_loan(pn, "editable" if pmode == "editable" or (isinstance(strip(pt), FnT) and strip(pt).kind == "fn mut") else "alias", pn, 0, head_tok.line)   # a parameter is a path to its caller's owner (7.3)
            elif pmode.lstrip(".") == "owned" and self.is_linear(pt):
                self.own.obligations[pn] = (head_tok, 0)       # an owned linear parameter is owed by the callee (10.2)
        self.self_type, self.self_mode = self_t, mode
        self.ret_type, self.in_try, self.ctx, self.loop_labels = sig.ret, "try" in self.expanded_mods(sig), ["function"], []
        self.head_sig = sig
        self.eff.authorities = self.authority_params(sig)
        self.authority_scope = self.authority_keys(sig) | (self.receiver_authority_keys(self_t) if self_t is not None and sig.receiver is not None else set())
        self.authority_scope |= self.data_signature_keys(sig, self_t)
        if self.is_entry_main(label):
            self.authority_scope |= fx.AUTHORITIES | {"Database", "Db", "Tx"}
        self.schema, self.caps_calls, self.schema_unknown = None, 0, False
        self.body_exits, self.defer_captures, self.second_captures = {"success": [], "failure": []}, {}, set()
        aspect_chain = self.prepare_aspects(sig, label)
        self.facts, self.own, self.depth = Facts(), Owners(), 0
        self.temporary_values, self.temporary_borrows = set(), []
        self.part_owners, self.owned_parts, self.coalesced_places = set(), set(), {}
        self.built_values = set()
        self.assigned_views = set()
        for pn, pt, pmode in sig.params:
            if pmode in ("", "editable") and self.is_bearing(pt):
                self.own.holders[pn] = self.own.add_loan(pn, "editable" if pmode == "editable" or (isinstance(strip(pt), FnT) and strip(pt).kind == "fn mut") else "alias", pn, 0, head_tok.line)
            elif pmode.lstrip(".") == "owned" and self.is_linear(pt):
                self.own.obligations[pn] = (head_tok, 0)
            if pmode.lstrip(".") == "owned":
                self.defer_drop(pn, futures.parameter_type(pt, pn), head_tok, 0)   # the function owns the argument and may drop it (7.9, 11.3; D-393; X-822)
        if self.current_aspects:
            self.drop_risk(None)              # an aspect's code runs around the body while the parameters are owned
        if mode == "owned self" and self_t is not None:
            self.charge_drop(self_t, head_tok)
            owner = self.decl_of(self_t)
            if owner is not None and owner.kind == "class":
                sub = self.dc.type_substitution(owner, self_t)
                for fname, (ft, _, _) in owner.fields.items():
                    if self.is_linear(self.subst(ft, sub)):
                        self.obligate("self." + fname, head_tok)
            elif self.is_linear(self_t):
                self.obligate("self", head_tok)
        entry = self.params_env(sig, Env())
        if coerced:
            self.coerce_at_entry(coerced, entry)
        self.body(sig.body, entry, sig.ret, head_tok, label)
        self.settle_drops()
        self.apply_aspects(sig, head_tok, label, aspect_chain)
        self.eff.constrain(self.claim_constraints(sig))
        self.publish_summary(label, self.eff)
        if self.final_pass:
            self.check_claims(sig, head_tok, label)
        self.self_type, self.ret_type, self.ctx = None, None, []

    def coerce_at_entry(self, coerced, env: Env):
        """A function's coerced parameters, bound when it is entered (8.5, X-1413): `let name: T = c(argument)`, with
        `or fail` when `c` is `try`. Each is a call of its coercion: the coercion's effects and failures join the
        function's summary, a `try` coercion needs a `try` function (E-ERR-001), and the coercion's result must be
        assignable to the written type (E-TYP-040, E-REF-001)."""
        for c in coerced:
            target, owner = c.target, c.owner
            label = self.function_label(owner) if owner.kind == "func" else self.method_label(owner, target.name)
            summary = self.callee_summary(owner, target, label)
            self.import_call(summary, c.tok, None, [], env, False, [])
            if "try" in target.modifiers:
                self.eff.fails_with(summary.failures, c.tok)
                if not self.in_try:
                    self.rec("E-ERR-001", f"parameter `{c.param}` is coerced by `{c.name}`, which can fail, in a function that is not `try`", "LANG-10-01", c.tok,
                             {"obligation_origin": f"{c.tok.line}:{c.tok.col}", "unconsumed_path": "coerced by"})
                    self.make_try()
            have = target.ret.inner if isinstance(target.ret, LoanT) else target.ret
            if known(have) and known(c.body):
                self.expect_type(have, c.body, c.tok, f"the result of coercion `{c.name}`")

    def stored_loan(self, t: Type, stored=False, seen=()) -> bool:
        """Storage boundaries, not local loan wrappers (7.7, X-605)."""
        if isinstance(t, LoanT):
            return (stored and t.origin != "static") or self.stored_loan(t.inner, False, seen)
        if isinstance(t, OptionalT):
            return self.stored_loan(t.inner, stored, seen)
        if isinstance(t, Refined):
            return self.stored_loan(t.base, stored, seen)
        if isinstance(t, TupleT):
            return any(self.stored_loan(x, stored, seen) for x in t.items)
        if isinstance(t, RecordT):
            return any(self.stored_loan(x, stored, seen) for _, x in t.fields)
        if isinstance(t, FnT):
            return (stored and (bool(t.origin) and t.origin != "static" or any(o != "static" for o, _ in t.capture_origins))) or any(self.stored_loan(x, False, seen) for x in (*t.params, t.ret))
        if not isinstance(t, Named):
            return False
        d = self.decl_of(t)
        core = d is not None and library_decl(d)
        view = core and (t.name in ("StringView", "BytesView", "ListView", "ListCursor") or d.lifetime is not None)
        if stored and view:
            return True
        # These wrappers carry a local loan; an enclosing storage boundary still applies to their contents.
        transient = core and (view or t.name in ("Outcome", "Future", "Task"))
        if any(self.stored_loan(a, stored if transient else True, seen) for a in t.args):
            return True
        # A direct ListView newtype retains its local loan and region (6.9, X-581).
        if d is not None and d.kind == "type" and d.alias is not None and (d.type_identity or d.module, d.name) not in seen:
            return self.stored_loan(self.subst(d.alias, self.recv_subst(t, d)), stored if self.dc.view_newtype(t) else True, seen + ((d.type_identity or d.module, d.name),))
        return False

    def narrowing_correction(self, ann, e, want: Type, before: int):
        """An integer initialiser the interval rules cannot prove within its binding's refinement (E-REF-001, unproved),
        in a `try` function: the correction is the checked conversion, `let k: Int<1..1> = r.n as Int<1..1> or fail`,
        which fails `refinement.out_of_range` where the value is outside (6.13; D-2570). None outside a `try` function,
        where `or fail` would not stand (D-1893), and none for a value proved outside, which would always fail.
        fortis-types' `narrowing_correction`."""
        mine = [r for r in self.records[before:] if r["code"] == "E-REF-001"]
        ts, ats = tokens(e), tokens(ann)
        if len(mine) != 1 or "correction" in mine[0] or mine[0].get("status") != "unproved" or not self.in_try:
            return
        w = strip(want)
        if not (isinstance(w, Refined) and w.kind == "range" and self.is_int(w)) or not ts or ts[0].line != ts[-1].line or ats[0].line != ats[-1].line:
            return
        text = spelled(ts)
        operand = text if postfix_shape(e) else f"({text})"
        mine[0]["correction"] = {"kind": "convert with a check", "edits": [{
            "file": self.dc.file, "line": ts[0].line, "column": ts[0].col, "end_line": ts[-1].line,
            "end_column": ts[-1].col + len(ts[-1].text), "replacement": f"{operand} as {spelled(ats)} or fail"}]}

    def owned_text_annotation(self, nm: Token, e, t: Type, before: int):
        """`let rs = List.of({ name: "x" })` stores a loan in the list, the `StringView` a string literal is where nothing
        else is expected (6.6), which E-OWN-053 refuses (7.7, X-605). Where the initialiser is built of literals alone,
        the correction annotates the binding with `String` in place of each view, which the literals then convert to
        (`let rs: List[{ name: String }] = ...`; D-2530). fortis-types' `owned_text_annotation`."""
        stored = [r for r in self.records[before:] if r["code"] == "E-OWN-053" and "correction" not in r and (r.get("fields") or {}).get("conflict") == "stored loan"]
        if not stored or not literals_only(e):
            return
        owned = owned_text(strip(t))
        if owned is None or owned == strip(t) or self.stored_loan(owned, False):
            return
        at = nm.col + len(nm.text)
        for r in stored:
            r["correction"] = {"kind": "annotate the binding", "edits": [{
                "file": self.dc.file, "line": nm.line, "column": at, "end_line": nm.line, "end_column": at,
                "replacement": f": {owned.show()}"}]}

    def check_stored_type(self, t: Type, tok: Token, stored=False):
        t = self.subst(t, self.storage_substitution)
        if self.stored_loan(t, stored):
            self.storage_failed = True
            self.own_err("E-OWN-053", f"{t.show()} stores a loan: storage requires owned values or a loan from static (7.7, X-605)", tok, t.show(), "stored loan", "LANG-07-06")

    def bad_static_source(self, have: Type, want: Type, tok: Token, signatures_only=False) -> bool:
        if have == NEVER:
            return False
        if isinstance(want, LoanT):
            if want.origin == "static" and not signatures_only:
                if isinstance(have, LoanT) and have.origin == "static":
                    return self.bad_static_source(have.inner, want.inner, tok)
                if self.dc.is_trivial(strip(have)):
                    return False  # a trivial loan is its value (7.6)
                inner = base_type(want.inner)
                literal = isinstance(inner, Named) and not inner.package and ((inner.name == "StringView" and (is_strlit(have) or (have == INTERP and tok.kind == "STR" and not hole_sources(tok)))) or (inner.name == "BytesView" and have == Named("BytesView") and tok.kind == "BYTES"))
                return not literal
            return self.bad_static_source(strip(have), want.inner, tok, signatures_only)
        if isinstance(want, OptionalT):
            return self.bad_static_source(have.inner if isinstance(have, OptionalT) else have, want.inner, tok, signatures_only)
        have = strip(have)
        if isinstance(have, TupleT) and isinstance(want, TupleT):
            return any(self.bad_static_source(a, b, tok, signatures_only) for a, b in zip(have.items, want.items))
        if isinstance(have, RecordT) and isinstance(want, RecordT):
            fields = dict(want.fields)
            return any(k in fields and self.bad_static_source(a, fields[k], tok, signatures_only) for k, a in have.fields)
        if isinstance(have, Named) and isinstance(want, Named) and (have.name, have.package, have.origin) == (want.name, want.package, want.origin):
            return any(self.bad_static_source(a, b, tok, signatures_only) for a, b in zip(have.args, want.args))
        if isinstance(have, FnT) and isinstance(want, FnT):
            return (not signatures_only and want.origin == "static" and have.origin != "static" and bool(have.identity or have.origin)) or self.bad_static_source(have.ret, want.ret, tok) or any(self.bad_static_source(b, a, tok) for a, b in zip(have.params, want.params))
        return False

    def check_static_source(self, have: Type, want: Type, tok: Token, what: str, signatures_only=False):
        if self.bad_static_source(self.subst(have, self.storage_substitution), self.subst(want, self.storage_substitution), tok, signatures_only):
            self.storage_failed = True
            self.own_err("E-OWN-053", f"{what} cannot claim from static: its source is not proved static (7.7, D-584)", tok, what, "unproved static origin", "LANG-07-06")

    def storage_bind(self, pattern: Type, actual: Type, bound):
        """Keep loans erased by ordinary type inference, only for owned arguments and callback results."""
        if isinstance(pattern, TypeParam):
            lent = self.lent(actual)
            if lent is not None and self.dc.is_trivial(lent):
                return  # passing a trivial loan to an owned position copies its value (7.6)
            if self.stored_loan(actual, True):
                bound[pattern.name] = actual
            return
        if isinstance(pattern, LoanT):
            self.storage_bind(pattern.inner, strip(actual), bound)
        elif isinstance(pattern, OptionalT) and isinstance(actual, OptionalT):
            self.storage_bind(pattern.inner, actual.inner, bound)
        elif isinstance(pattern, Named) and isinstance(actual, Named) and (pattern.name, pattern.package, pattern.origin) == (actual.name, actual.package, actual.origin):
            for p, a in zip(pattern.args, actual.args): self.storage_bind(p, a, bound)
        elif isinstance(pattern, TupleT) and isinstance(actual, TupleT):
            for p, a in zip(pattern.items, actual.items): self.storage_bind(p, a, bound)
        elif isinstance(pattern, RecordT) and isinstance(actual, RecordT):
            for (_, p), (_, a) in zip(pattern.fields, actual.fields): self.storage_bind(p, a, bound)
        elif isinstance(pattern, FnT) and isinstance(actual, FnT):
            self.storage_bind(pattern.ret, actual.ret, bound)

    def check_storage_function(self, sig: Sig, bound, owner: Decl, tok: Token):
        parameters = tuple(dict.fromkeys(owner.type_params + sig.type_params))
        if not parameters:
            return
        actual = dict(bound)
        wanted = strip(self.storage_expected) if self.storage_expected is not None else None
        if isinstance(wanted, FnT):
            for (_, pt, _), arg in zip(sig.params, wanted.params):
                self.unify(pt, arg, actual)
            self.unify(sig.ret, wanted.ret, actual)
            for (_, pt, mode), arg in zip(sig.params, wanted.params):
                if mode.lstrip(".") in ("owned", "payload"):
                    self.storage_bind(pt, arg, actual)
                elif isinstance(pt, FnT) and isinstance(arg, FnT):
                    self.storage_bind(pt.ret, arg.ret, actual)
        # An unfixed storage argument cannot be hidden by a function value's erased generic signature. Probe
        # the non-storable case; a function which only borrows T remains a permitted generic value.
        for tp in parameters:
            actual.setdefault(tp, STRING_VIEW)
        self.check_storage_call(sig, actual, owner, f"function value {sig.name}", tok)

    def check_storage_call(self, sig: Sig, m, owner: Optional[Decl], label: str, tok: Token):
        # A generic body may store T without exposing it in its result. Reuse ordinary typing in its lexical
        # module, substituting only for this storage judgement; unrelated diagnostics stay with the declaration.
        actual = {k: self.subst(v, self.storage_substitution) for k, v in m.items()}
        if sig.body is None or not any(self.stored_loan(t, True) for t in actual.values()):
            return
        inferred_result = self.subst(sig.ret, actual)
        if self.holds_loan(inferred_result) and not self.holds_loan(sig.ret) and self.stored_loan(inferred_result, True):
            self.storage_failed = True
            self.own_err("E-OWN-053", f"{label} infers a loan result whose origin its generic signature does not name (7.7, X-605)", tok, label, "result without an origin", "LANG-07-06")
            return
        key = (id(sig.node), tuple((k, self.stored_loan(t, True)) for k, t in sorted(actual.items())))
        if key in self.storage_calls:
            return
        dc = copy.copy(self.dc)
        if owner is not None and owner.module != self.module:
            lm = dc.lib.modules.get(owner.module)
            if lm is None:
                return
            dc = DeclChecker(getattr(lm, "library", None) or dc.lib, root_relative(lm.path),
                             owner.module, owner.package, dc.session, dc.entry_module)
            dc.load(lm.tree)
        dc.records = []
        probe = self.share_module_names(Typer(dc), lm.tree if dc.module_name != self.module else None)
        probe.aliases = dict(self.aliases) if dc.module_name == self.module else {imp["alias"] or imp["path"][-1]: ".".join(imp["path"]) for imp in tree_mod.imports(lm.tree) if imp["members"] is None}
        probe.storage_substitution = actual
        probe.storage_calls = self.storage_calls | {key}
        self_t = owner.as_named(tuple(TypeParam(p) for p in owner.type_params)) if owner is not None and owner.kind != "func" else None
        probe.run_body(sig, self_t, sig.receiver or "self", tok, label)
        if probe.storage_failed:
            self.storage_failed = True
            self.own_err("E-OWN-053", f"{label} stores a loan in this instantiation: storage requires owned values or a loan from static (7.7, X-605)", tok, label, "stored loan", "LANG-07-06")

    def check_storage_decl(self, d: Decl):
        tok = self.dc.tok_of(d)
        for ft, _, _ in d.fields.values():
            self.check_stored_type(ft, tok, True)
        for payload in d.variants.values():
            for _, ft in payload:
                self.check_stored_type(ft, tok, True)
        if d.alias is not None:
            self.check_stored_type(d.alias, tok, d.kind == "type" and not self.dc.view_newtype(d.as_named()))
        for sig in ([d.sig] if d.sig is not None else []) + list(d.methods.values()):
            at = tokens(sig.node)[0] if sig.node is not None else tok
            for _, pt, _ in sig.params:
                self.check_stored_type(pt, at)
            self.check_stored_type(sig.ret, at)

    def loan_carrying(self, t: Type) -> bool:
        """A loan type, a view, or a class with a lifetime parameter (7.7)."""
        if isinstance(t, LoanT) or self.dc.view_newtype(t):
            return True
        s = strip(t)
        if isinstance(s, OptionalT):
            return self.loan_carrying(s.inner)
        if isinstance(s, FnT):
            return bool(s.origin or s.capture_origins)
        if isinstance(s, Refined):
            return self.loan_carrying(s.base)
        if isinstance(s, Named):
            if not s.package and s.name in ("StringView", "BytesView", "ListView"):
                return True
            d = self.decl_of(s)
            return d is not None and d.kind == "class" and d.lifetime is not None
        return False

    def check_result_origin(self, sig: Sig, label: str, tok: Token):
        """A result that carries a loan names its origin with `from` (7.6, 7.7); E-OWN-053 otherwise."""
        if "trusted" in sig.modifiers or sig.body is None:
            return
        r = sig.ret
        while isinstance(r, OptionalT) and isinstance(r.inner, (LoanT, OptionalT)):
            r = r.inner                                   # `(alias T from self)?` names its origin inside the optional
        if isinstance(r, LoanT) or isinstance(r, FnT) and r.origin:
            return
        if self.loan_carrying(r):
            self.own_err("E-OWN-053", f"{label} returns the loan-carrying type {r.show()} without naming its origin: write `{r.show()} from <parameter>`", tok, label, "result without an origin", "LANG-07-06")
            return
        part = self.unnamed_loan_part(r)
        if part is not None:
            # a tuple, record, optional or outcome whose part carries a loan is a loan-carrying result too: without an
            # origin, nothing ties the loan to what it borrows, so it could outlive it (7.7; D-2978)
            self.own_err("E-OWN-053", f"{label} returns {r.show()}, whose part {part.show()} carries a loan without naming its origin: write `{r.show()} from <parameter>`, or return owned values (`String` for `StringView`)", tok, label, "result without an origin", "LANG-07-06")

    def unnamed_loan_part(self, t: Type) -> Optional[Type]:
        """The first part of a tuple, record, optional or outcome type `t` that carries a loan and names no origin (a
        part written `T from p` names its own), or None (7.7; D-2978)."""
        if isinstance(t, LoanT) or isinstance(t, FnT) and t.origin:
            return None
        s = strip(t)
        if isinstance(s, TupleT):
            parts = list(s.items)
        elif isinstance(s, RecordT):
            parts = [x for _, x in s.fields]
        elif isinstance(s, OptionalT):
            parts = [s.inner]
        elif isinstance(s, Named) and not s.package and s.name == "Outcome" and s.args:
            parts = [s.args[0]]
        else:
            return t if self.loan_carrying(t) else None
        for x in parts:
            hit = self.unnamed_loan_part(x)
            if hit is not None:
                return hit
        return None

    def check_exported_sig(self, sig: Sig, label: str, tok: Token):
        core = self.dc.package == "fortis"                # the core may use structural types in its signatures (6.9: `join`)
        for pn, pt, _ in sig.params:
            self.check_type_exported(pt, f"{label}({pn})", tok, allow_structural=core)
        self.check_type_exported(sig.ret, f"{label} result", tok, allow_structural=core)

    def check_type_exported(self, t: Type, label: str, tok: Token, allow_structural=False):
        if isinstance(t, STRUCTURAL) and not allow_structural:
            self.rec("E-TYP-030", f"exported signature {label} uses a structural type {t.show()}", "LANG-04-09", tok, {"expected_type": "a nominal exported type", "actual_type": t.show(), "primary_span": label})
            return
        if isinstance(t, Named):
            if t.name == "VariantMap" and not t.package and not allow_structural:     # the library's, by identity (D-3024)
                self.rec("E-TYP-030", f"exported signature {label} uses a structural type {t.show()}", "LANG-04-09", tok, {"expected_type": "a nominal exported type", "actual_type": t.show(), "primary_span": label})
                return
            d = self.dc.resolve_type(t)
            if d is not None and d.module == self.module and not d.exported and d.kind in ("class", "enum", "type", "interface", "error"):
                self.rec("E-TYP-030", f"exported signature {label} names non-exported type {t.name}", "LANG-04-09", tok, {"expected_type": "an exported type", "actual_type": t.name, "primary_span": label})
            for a in t.args:
                self.check_type_exported(a, label, tok, allow_structural)
        elif isinstance(t, (OptionalT, LoanT)):
            self.check_type_exported(t.inner, label, tok, allow_structural)
        elif isinstance(t, Refined):
            self.check_type_exported(t.base, label, tok, allow_structural)
        elif isinstance(t, FnT):
            for p in t.params:
                self.check_type_exported(p, label, tok, allow_structural)
            self.check_type_exported(t.ret, label, tok, allow_structural)
        elif isinstance(t, DynamicT):
            self.check_type_exported(t.iface, label, tok, allow_structural)


VisibilityPass = Typer
