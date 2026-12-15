"""Effect summaries (DEL-19: Language Reference 11.1–11.4, 10.4/10.5 for `recovers`).

A `Summary` holds the eight effects a body may have, each labelled by its provenance (`proved` from
the body's own statements, `trusted` when imported from a trusted library signature), and the
write footprint: the function's own `editable` parameters (and `editable self`) it writes through.
`library_summary` derives a trusted callee's summary from its modifiers, from its receiver and parameters (a
capability's method, or an operation that takes an Authority, performs I/O: 11.6), and from the effect data its
standard package ships, reference/library/effects/<package>.json (D-112): the one source, read by both checkers,
for the effects a signature cannot show (`alloc`, `block`, `io`, `mutate`, `nondet`)."""
from __future__ import annotations

import json
import os
from dataclasses import dataclass, field
from functools import cache
from typing import Dict, List, Optional, Set, Tuple

from checker.types import FailureSet, OPEN_FAILURES

EFFECTS = ("alloc", "io", "mutate", "nondet", "suspend", "block", "fail", "recovers")
PURE_FORBIDS = ("io", "mutate", "nondet", "suspend", "block")

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
EFFECT_DATA = os.path.join(ROOT, "reference", "library", "effects")
COMPATIBILITY = os.path.join(ROOT, "library", "fortis", "compatibility.yaml")
# the effects a standard package's data may give an operation, in the order a summary adds them; `fail`, `suspend` and
# `recovers` change a function's type, so only its modifiers give them (11.2)
DECLARABLE = ("nondet", "block", "mutate", "alloc", "io")

# a modifier and the effect it permits (11.2): `forbids` of that effect beside the modifier is a contradiction (11.5)
PERMITS = (("async", "suspend"), ("try", "fail"), ("recovers", "recovers"))


def contract_contradictions(parts, skip_own: bool) -> List[Tuple[str, str, str, str, str]]:
    """The contradictions among a declaration's claims (11.5, E-EFF-050), shared by the contract check and the function
    check. `parts` lists (origin, items): an origin is a contract's name, or "" for a function's written modifiers;
    items are a contract's `modifiers`, `forbids`, `requires` and `excludes`. Each contradiction is (kind, first origin,
    second origin, claim, effect): `pure` beside a required capability ("pure", the capability, "io"), a modifier beside
    `forbids` of the effect it permits ("forbids", the modifier, the effect), and one authority both required and
    excluded ("excludes", the capability, "io"). With `skip_own`, a pair whose two sides are one contract's is left out,
    since that contract's own check reports it. Each is listed once, the written modifiers' side first."""
    out, seen = [], set()
    for oa, a in parts:
        for ob, b in parts:
            if skip_own and oa and oa == ob:
                continue
            found = []
            if "pure" in a.get("modifiers", ()):
                found += [("pure", cap, "io") for cap in sorted(b.get("requires", ()))]
            found += [("forbids", m, e) for m, e in PERMITS if m in a.get("modifiers", ()) and e in b.get("forbids", ())]
            found += [("excludes", cap, "io") for cap in sorted(set(a.get("requires", ())) & set(b.get("excludes", ())))]
            for kind, claim, effect in found:
                if (kind, ob, claim) not in seen:
                    seen.add((kind, ob, claim))
                    out.append((kind, oa, ob, claim, effect))
    return out


_STANDARD_PACKAGES: Dict[str, Tuple[tuple, List[str]]] = {}


def standard_packages(path: str = COMPATIBILITY) -> List[str]:
    """The packages of the published compatibility set (PLAT-01-01). The checker asks for every generic type it
    judges, so the file is read once per process and read again only when it changes (its size, modification time
    or identity on disk; D-2235); each caller gets a list of its own."""
    try:
        st = os.stat(path)
        signature = (st.st_size, st.st_mtime_ns, st.st_ino, st.st_dev)
    except OSError:
        signature = None
    known = _STANDARD_PACKAGES.get(path)
    if signature is not None and known is not None and known[0] == signature:
        return list(known[1])
    out = _read_standard_packages(path)
    if signature is not None:
        _STANDARD_PACKAGES[path] = (signature, list(out))
    return out


def _read_standard_packages(path: str) -> List[str]:
    out, inside = [], False
    for line in open(path, encoding="utf-8"):
        if line.startswith("packages:"):
            inside = True
            continue
        if inside and line.startswith("  ") and ":" in line:
            out.append(line.strip().split(":", 1)[0].strip().strip('"'))
        elif inside and line.strip() and not line.startswith(" "):
            inside = False
    return out


def owning_package(module: str, packages: List[str]) -> Optional[str]:
    """The standard package a module belongs to: the longest package name that is the module or prefixes it."""
    hits = [p for p in packages if module == p or module.startswith(p + ".")]
    return max(hits, key=len) if hits else None


def load_effect_data(directory: str = EFFECT_DATA, packages: Optional[List[str]] = None) -> Dict[Tuple[str, Optional[str], str], Tuple[str, ...]]:
    """Every standard package's effect data (D-112): {(module, owner or None, name): effects}. One file per package,
    `<package>.json`, holding rows for that package's modules only; anything malformed raises."""
    packages = standard_packages() if packages is None else packages
    rows: Dict[Tuple[str, Optional[str], str], Tuple[str, ...]] = {}
    for f in sorted(os.listdir(directory)):
        if not f.endswith(".json"):
            continue
        with open(os.path.join(directory, f), encoding="utf-8") as source:
            d = json.load(source)
        where = f"effect data {f}"
        if not isinstance(d, dict) or d.get("schema") != "fortis.effects/v1" or set(d) - {"schema", "package", "about", "operations"}:
            raise ValueError(f"{where}: not a fortis.effects/v1 document")
        pkg = d.get("package")
        if pkg not in packages or f != f"{pkg}.json":
            raise ValueError(f"{where}: names package {pkg!r}, which is not a standard package of the compatibility set or not the file's name")
        if not isinstance(d.get("operations"), list):
            raise ValueError(f"{where}: no operations list")
        for r in d["operations"]:
            if not isinstance(r, dict) or set(r) - {"module", "owner", "name", "effects", "why"} or not {"module", "owner", "name", "effects"} <= set(r):
                raise ValueError(f"{where}: a row needs module, owner, name and effects (and may give why): {r!r}")
            mod, owner, nm, effs = r["module"], r["owner"], r["name"], r["effects"]
            if not isinstance(mod, str) or owning_package(mod, packages) != pkg:
                raise ValueError(f"{where}: module {mod!r} is not one of package {pkg}'s")
            if not (owner is None or isinstance(owner, str) and owner) or not isinstance(nm, str) or not nm or not isinstance(r.get("why", ""), str):
                raise ValueError(f"{where}: malformed owner, name or why in {r!r}")
            if not isinstance(effs, list) or len(set(effs)) != len(effs) or any(e not in DECLARABLE for e in effs):
                raise ValueError(f"{where}: {mod} {owner}.{nm}: effects must be a list of distinct {', '.join(DECLARABLE)}")
            # an operation that has none of the effects says so, and why: every trusted operation has its row, so a
            # missing one is never read as "none" (D-3140)
            if not effs and not r.get("why", "").strip():
                raise ValueError(f"{where}: {mod} {owner}.{nm}: an empty effects list needs its why, the reason the operation has none")
            key = (mod, owner, nm)
            if key in rows:
                raise ValueError(f"{where}: {mod} {owner}.{nm} is listed twice")
            rows[key] = tuple(e for e in DECLARABLE if e in effs)
    return rows


@cache
def effect_data():
    """Load trusted-operation metadata only when a library operation needs it.

    Summary algebra and in-memory checker units need no library files. As in the Rust checker,
    one analysis process shares the same validated metadata after its first library lookup.
    """
    return load_effect_data()


@cache
def failure_kinds():
    """The failure kinds of the core operations no signature lists (LR 6.4, 6.13, 8.1; X-1401), from
    reference/library/failure-kinds.json, which fortis-types reads too (`failure_kinds`)."""
    with open(os.path.join(ROOT, "reference", "library", "failure-kinds.json"), encoding="utf-8") as source:
        data = json.load(source)
    if data.get("schema") != "fortis.failure-kinds/v1" or not all(isinstance(data.get(k), dict) for k in ("conversions", "operators", "results")):
        raise ValueError("invalid failure kind data")
    return data


def conversion_failures(kind):
    """The failure set of a fallible conversion of row `kind` (6.13; X-1401): closed, the row's kinds, for a built-in
    row; open for a kind the data does not name, a conversion a type declares."""
    kinds = failure_kinds()["conversions"].get(kind)
    return FailureSet(frozenset(kinds)) if kinds is not None else OPEN_FAILURES


def checked_operation(op):
    """The checked operation an operator of a checked region is (`+` is `add`, 6.4), or None."""
    return failure_kinds()["operators"].get(op)


def result_failures(operation):
    """The failure set of the `Failure` a prelude operation returns as a value (`Failures.aggregate`, 10.6; X-1401),
    or None where the data names none."""
    kinds = failure_kinds()["results"].get(operation)
    return FailureSet(frozenset(kinds)) if kinds is not None else None


@cache
def lowering_allocations():
    """The current target's non-inline patterns, loaded once with its effect metadata (X-812)."""
    with open(os.path.join(ROOT, "reference/library/lowering-effects.json"), encoding="utf-8") as source:
        data = json.load(source)
    if data.get("schema") != "fortis.lowering-effects/v1" or not all(isinstance(x, str) for x in data["allocating"]):
        raise ValueError("invalid lowering effect data")
    return frozenset(data["allocating"])


def lowering_allocates(pattern):
    return pattern in lowering_allocations()


@cache
def parametric_document():
    with open(os.path.join(ROOT, "reference", "library", "parametric-effects.json"), encoding="utf-8") as source:
        data = json.load(source)
    if data.get("schema") != "fortis.parametric-effects/v1":
        raise ValueError("invalid parametric effect data")
    return data


@cache
def parametric_modules():
    return frozenset(path.removeprefix("library/").removesuffix(".ft").replace("/", ".")
                     for path in parametric_document()["sources"])


@cache
def parametric_data():
    """Dependent operations derived from checked Fortis library bodies, shared with Rust (X-757)."""
    data = parametric_document()
    rows = {}
    with open(os.path.join(ROOT, "reference/library/intrinsic-terms.json"), encoding="utf-8") as source:
        intrinsic = json.load(source)
    if intrinsic.get("schema") != "fortis.intrinsic-terms/v1":
        raise ValueError("invalid intrinsic term data")
    for row in data["operations"] + intrinsic["operations"]:
        module, owner, name, parameter, operation, claims = row
        if not all(isinstance(x, str) and x for x in (module, name, parameter, operation)) or not set(claims) <= set(EFFECTS):
            raise ValueError("invalid dependent operation")
        rows.setdefault((module, owner, name), []).append((parameter, operation, claims))
    return rows


AUTHORITIES = {"FileSystem", "Network", "Clock", "Random", "Environment", "Process", "Supervisor", "Console", "SecretAccess", "RawSql"}


def cancellation_type(value):
    """Decode the nominal/generic value shapes in generated cancellation obligations."""
    from checker.types import Named, TypeParam, OptionalT, TupleT, RecordT
    kind, *parts = value
    if kind == "parameter": return TypeParam(parts[0])
    if kind == "named": return Named(parts[0], tuple(cancellation_type(a) for a in parts[1]), parts[2])
    if kind == "optional": return OptionalT(cancellation_type(parts[0]))
    if kind == "tuple": return TupleT(tuple(cancellation_type(a) for a in parts[0]))
    if kind == "record": return RecordT(tuple((n, cancellation_type(a)) for n, a in parts[0]))
    raise ValueError(f"unsupported cancellation type: {value}")


@cache
def cancellation_data():
    return {(module, owner, name): (definite, set(parameters),
            {(cancellation_type(t), d, frozenset(p)) for t, d, p in guards})
            for module, owner, name, definite, parameters, guards in parametric_document().get('cancellation', [])}


@dataclass
class Summary:
    effects: Dict[str, str] = field(default_factory=dict)     # effect -> "proved" | "trusted"
    footprint: Set[str] = field(default_factory=set)          # own editable parameters written through
    sites: Dict[str, object] = field(default_factory=dict)    # effect, or "fail IDENTITY" -> first token that introduced it
    authorities: Set[str] = field(default_factory=set)        # authority types the function requires (11.5, 11.6)
    terms: Dict[tuple, Dict[str, str]] = field(default_factory=dict)  # (type parameter, operation) -> forbidden effects and claims
    authority_exclusions: Optional[Set[str]] = None          # opaque permission: every authority except these; None means exact
    auth_paths: Set[str] = field(default_factory=set)          # nominal authorities needed outside validated cleanup
    needs_auth: bool = False                                  # io reached through a capability (not `report`): needs an authority parameter (11.6)
    # effects that are not certain (PROG-DIA-02, X-132): "possible" when only a callback's type permits the effect,
    # "unknown" when it comes through a foreign `trusted` function that does not claim its absence
    uncertain: Dict[str, str] = field(default_factory=dict)

    failures: FailureSet = field(default_factory=FailureSet)
    cancel_params: Set[str] = field(default_factory=set)
    cancel_guards: set = field(default_factory=set)  # (live type, definite cancellation, callback parameters)
    cancels: bool = False  # a synchronous activation may reach checkpoint (12.4)
    returned: object = None  # future facts in returned values; omitted for ordinary types

    def add(self, effect: str, label: str = "proved", tok=None):
        if effect == "fail": self._fail(OPEN_FAILURES, tok)
        self.uncertain.pop(effect, None)
        self._add(effect, label, tok)

    def fails_with(self, failures, tok=None, label="proved"):
        self.uncertain.pop("fail", None)
        self._add("fail", label, tok)
        self._fail(failures, tok)

    def _fail(self, failures, tok):
        self.failures = self.failures.join(failures)
        if tok is not None:
            self.fail_sites(failures, tok)

    def fail_sites(self, failures, tok):
        """`tok` is where each of these failures enters the function, unless an earlier token is (D-2325)."""
        for identity in [*failures.identities, *(["..."] if failures.open else [])]:
            self.sites.setdefault("fail " + identity, tok)

    def site_outside(self, bound):
        """The first place in the source where a failure that `bound` leaves out enters the function (E-EFF-060; D-2325);
        the first failure's when none is known."""
        outside = [*(self.failures.identities - bound.identities), *(["..."] if self.failures.open else [])]
        known = [self.sites["fail " + i] for i in outside if "fail " + i in self.sites]
        return min(known, key=lambda t: (t.line, t.col)) if known else self.sites.get("fail")

    def _add(self, effect: str, label: str, tok):
        if effect not in self.effects or (self.effects[effect] == "trusted" and label == "proved"):
            self.effects[effect] = label
        if tok is not None and effect not in self.sites:
            self.sites[effect] = tok

    def add_uncertain(self, effect: str, label: str, kind: str, tok=None):
        """An effect that is not certain; a certain occurrence of the same effect, before or after, wins."""
        if effect == "fail": self._fail(OPEN_FAILURES, tok)
        certain = effect in self.effects and effect not in self.uncertain
        self._add(effect, label, tok)
        if not certain:
            if kind == "possible" or effect not in self.uncertain:
                self.uncertain[effect] = kind

    def status(self, effect: str) -> str:
        """The status of a claim excluding `effect` (Programme 7.1): violated, unproved or unknown."""
        k = self.uncertain.get(effect)
        return "violated" if k is None else ("unproved" if k == "possible" else "unknown")

    def imports(self, other: "Summary", tok=None, skip: Set[str] = frozenset()):
        self.cancel_params |= other.cancel_params
        self.cancel_guards |= other.cancel_guards
        self.cancels |= other.cancels
        saved_failures, open_site = self.failures, self.sites.get("fail ...")
        for e, lab in other.effects.items():
            if e not in skip:
                if e in other.uncertain:
                    self.add_uncertain(e, lab, other.uncertain[e], tok)
                else:
                    self.add(e, lab, tok)
        # the loop's `fail` is any failure's; what `other` fails with is known, and so is where each enters
        self.failures = saved_failures
        if open_site is None:
            self.sites.pop("fail ...", None)
        if "fail" not in skip:
            self._fail(other.failures, tok)
        self.authorities |= other.authorities
        if other.authority_exclusions is not None:
            self.authority_exclusions = (set(other.authority_exclusions) if self.authority_exclusions is None
                                         else self.authority_exclusions & other.authority_exclusions)
        self.auth_paths |= other.auth_paths
        self.needs_auth = self.needs_auth or other.needs_auth

    def may_use_authority(self, key):
        return key in self.authorities or (self.authority_exclusions is not None and key not in self.authority_exclusions)

    def term(self, parameter, operation, claims=None):
        constraints = self.terms.setdefault((parameter, operation), {})
        for effect, claim in (claims or {}).items():
            constraints[effect] = min(constraints.get(effect, claim), claim)

    def remove(self, effect):
        self.effects.pop(effect, None)
        self.sites.pop(effect, None)
        self.uncertain.pop(effect, None)
        if effect == "fail":
            self.failures = FailureSet()
            self.sites = {k: t for k, t in self.sites.items() if not k.startswith("fail ")}

    def constrain(self, claims):
        for parameter, operation in list(self.terms):
            self.term(parameter, operation, claims)

    def semantic_key(self):
        """The finite lattice state; witness locations do not affect convergence (X-755)."""
        from checker.futures import facts
        return (frozenset(self.cancel_params), frozenset(self.cancel_guards), self.cancels, self.failures, facts(self.returned), tuple(sorted(self.effects.items())), frozenset(self.footprint),
                frozenset(self.authorities), None if self.authority_exclusions is None else frozenset(self.authority_exclusions), frozenset(self.auth_paths), self.needs_auth, tuple(sorted(self.uncertain.items())), tuple((k, tuple(sorted(v.items()))) for k, v in sorted(self.terms.items())))

    def show(self) -> str:
        text = "{" + ", ".join(f"{e}{'' if lab == 'proved' else ' (trusted)'}" for e, lab in sorted(self.effects.items())) + "}" + (f" footprint {sorted(self.footprint)}" if self.footprint else "")
        if self.terms:
            terms = [f"{parameter}.{operation}" + (" forbids {" + ", ".join(f"{e}: {c}" for e, c in sorted(claims.items())) + "}" if claims else "")
                     for (parameter, operation), claims in sorted(self.terms.items())]
            text += " terms [" + ", ".join(terms) + "]"
        if self.authority_exclusions is not None:
            text += f" authority_permissions any except {sorted(self.authority_exclusions)}"
        from checker.futures import returned_text
        return text + returned_text(self.returned)


def summaries_text(summaries) -> str:
    """Every function's summary in one stable text form (DEL-33: compared byte for byte with the production frontend)."""
    out = []
    for label in sorted(summaries):
        s = summaries[label]
        out.append(f"{label}: {s.show()} authorities {sorted(s.authorities)} needs_auth {s.needs_auth} fails {s.failures.show()}")
    return "\n".join(out) + ("\n" if out else "")


def library_summary(module: Optional[str], owner: Optional[str], name: str, modifiers, implements_authority: bool, receiver: Optional[str],
                    authority_params=()) -> Summary:
    """The summary of a trusted (bodiless) library signature: `name` of `owner` (None for a free function) declared in
    `module`, with the Authority types its parameters take."""
    s = Summary(cancels=module == "fortis.prelude" and owner is None and name == "checkpoint")
    for parameter, operation, claims in parametric_data().get((module, owner, name), ()):
        s.term(parameter, operation, claims)
    mods = set(modifiers)
    if "try" in mods: s.add("fail", "trusted")
    if "async" in mods: s.add("suspend", "trusted")
    if "recovers" in mods: s.add("recovers", "trusted")
    for e in effect_data().get((module, owner, name), ()) if module is not None else ():
        s.add(e, "trusted")
        if e == "io":
            s.needs_auth = True
    # a method of a capability or authority, or an operation that takes one, performs I/O through it (11.6; D-112)
    if "pure" not in mods and ((implements_authority and receiver is not None) or authority_params):
        s.add("io", "trusted")
        s.needs_auth = True
        s.authorities |= set(authority_params)
        if implements_authority and receiver is not None and owner is not None:
            s.authorities.add(owner)
    if module == "fortis.host" and owner == "File":
        s.needs_auth = False  # the opened handle retains its source authority (X-812)
        s.authorities.add("FileSystem")
    if module == "fortis.http.client" and owner == "Client" and "io" in s.effects:
        s.needs_auth = False  # a client retains the authority of the Network it came from, as a File does (R13, X-932)
        s.authorities.add("Network")
    if module == "fortis.security.testing" and owner == "TestIssuer" and "io" in s.effects:
        s.needs_auth = False  # a test's issuer retains the Network it was started on, as a client does (X-1417; D-2872)
        s.authorities.add("Network")
    if module == "fortis.mail" and owner == "Mailer" and "io" in s.effects:
        s.needs_auth = False  # a mailer retains the authority of the Network and the Clock it came from, as a client does (X-1419)
        s.authorities |= {"Network", "Clock"}
    if receiver == "editable self" and "pure" not in mods:
        s.footprint.add("self")
    return s
