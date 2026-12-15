"""The integer types' named operations, generated from one table per family (6.4; X-1377, X-1378).

`Int` and every sized integer type the families are declared on (`Int8` .. `UInt`) take the same operations with their
own bounds: the checked family (`add`, `sub`, `mul`, `div`, `rem`, `shiftLeft`, `shiftRight`), the wrapping family,
the saturating family and the integer functions (`abs`, on a signed type only, `min`, `max`, `clamp` and `pow`). The
tables below are the one source of their declarations, so every type agrees. `--write` rewrites, from them:

- the declarations of `fortis.prelude` (library/fortis/prelude.ft, with each contract as its comment, and the
  signature module reference/library/prelude.ft), which both checkers read;
- the effect rows of the operations whose failure carries a payload (reference/library/effects/fortis.json);
- the shared case table tests/cases/runtime/integer_families.json, whose expectations are computed here with
  Python's unbounded integers, and which the interpreter's, the VM's and native code's unit tests run;
- the execute fixtures conformance/programs/exec_x1377_integer_bounds.ft, which runs every operation of the three
  families of every type on its bounds (MIN, MAX, zero, -1 and the shift limits) on the three backends, and
  conformance/programs/exec_x1378_integer_functions.ft, which runs the functions so.

`--check` fails when any of them differs from what the tables give. Byte, which names UInt8 (6.2), declares none.
After `--write`: `checker/intrinsic_audit.py --write`, then `interpreter/library_facts.py --write`, and
`conformance/tools/libref.py --write`.
"""
from __future__ import annotations

import json
from pathlib import Path
import random
import sys

ROOT = Path(__file__).resolve().parents[2]
LIBRARY = ROOT / "library/fortis/prelude.ft"
SIGNATURES = ROOT / "reference/library/prelude.ft"
EFFECTS = ROOT / "reference/library/effects/fortis.json"
CASES = ROOT / "tests/cases/runtime/integer_families.json"
FIXTURE = ROOT / "conformance/programs/exec_x1377_integer_bounds.ft"
FUNCTIONS_FIXTURE = ROOT / "conformance/programs/exec_x1378_integer_functions.ft"

# name, width in bits, signed: `Int` first, then the sized types in the order of LR 6.2
TYPES = [("Int", 64, True), ("Int8", 8, True), ("Int16", 16, True), ("Int32", 32, True), ("Int64", 64, True),
         ("UInt8", 8, False), ("UInt16", 16, False), ("UInt32", 32, False), ("UInt64", 64, False), ("UInt", 64, False)]

# The checked family: name, second parameter, contract. `{range}` is the type's range, `{w}` its width.
CHECKED = [
    ("add", "b", "checked addition; fails `numeric.overflow` outside {range}; O(1)"),
    ("sub", "b", "checked subtraction; fails `numeric.overflow` outside {range}; O(1)"),
    ("mul", "b", "checked multiplication; fails `numeric.overflow` outside {range}; O(1)"),
    ("div", "b", "truncating division; fails `numeric.divide_by_zero` when b = 0{div_overflow}; O(1)"),
    ("rem", "b", "remainder with the sign of a; fails `numeric.divide_by_zero` when b = 0; O(1)"),
    ("shiftLeft", "bits", "a * 2^bits; fails `numeric.shift_range` unless 0 <= bits < {w} and `numeric.overflow` outside {range}; O(1)"),
    ("shiftRight", "bits", "{shift} right shift, the floor of a / 2^bits; fails `numeric.shift_range` unless 0 <= bits < {w}; O(1)"),
]
CHECKED_NAMES = [op for op, _, _ in CHECKED]
# The failure kinds each fallible operation lists with `fails` (8.1, 10.3; X-1401): an unsigned `div` cannot overflow.
FAILS = {"add": "NumericOverflow", "sub": "NumericOverflow", "mul": "NumericOverflow",
         "div": "NumericDivideByZero, NumericOverflow", "rem": "NumericDivideByZero",
         "shiftLeft": "NumericShiftRange, NumericOverflow", "shiftRight": "NumericShiftRange",
         "abs": "NumericOverflow", "pow": "NumericOverflow"}


def fails(op: str, signed: bool) -> str:
    """The `fails` clause of a fallible family member or integer function."""
    return " fails " + ("NumericDivideByZero" if op == "div" and not signed else FAILS[op])
# The wrapping family: total, two's complement, modulo 2^width into the type's range.
WRAPPING = [
    ("wrappingAdd", "addition modulo 2^{w} into {range}; total; O(1)"),
    ("wrappingSub", "subtraction modulo 2^{w} into {range}; total; O(1)"),
    ("wrappingMul", "multiplication modulo 2^{w} into {range}; total; O(1)"),
]
# The saturating family: total, clamped to the type's bounds.
SATURATING = [
    ("saturatingAdd", "addition clamped to {range}; total; O(1)"),
    ("saturatingSub", "subtraction clamped to {range}; total; O(1)"),
    ("saturatingMul", "multiplication clamped to {range}; total; O(1)"),
]
# The integer functions (X-1378): name, `try` or not, parameters, contract, and whether an unsigned type declares it.
# `abs` would be the identity on an unsigned type, which declares none. `clamp` is total: both checkers prove its low
# bound at most its high bound (E-REF-002). `pow`'s exponent is refined to `Int<0..>`, so a negative one is refused.
FUNCTIONS = [
    ("abs", True, "(a: {T}) {T}", "the absolute value; fails `numeric.overflow` for -2^{w1}, whose absolute value is outside {range}; O(1)", False),
    ("min", False, "(a: {T}, b: {T}) {T}", "the lesser of a and b; total; O(1)", True),
    ("max", False, "(a: {T}, b: {T}) {T}", "the greater of a and b; total; O(1)", True),
    ("clamp", False, "(value: {T}, low: {T}, high: {T}) {T}", "value when it lies within low..high, otherwise the bound nearer it; total, the call proving low <= high (6.4); O(1)", True),
    ("pow", True, "(base: {T}, exponent: Int<0..>) {T}", "base to the power exponent, 1 when the exponent is 0; fails `numeric.overflow` outside {range}; O(log exponent)", True),
]
FUNCTION_NAMES = [f for f, _, _, _, _ in FUNCTIONS]
# A failure that carries a payload allocates it on the current target (X-812, D-847): its operation has `alloc`.
PAYLOAD_WHY = "current native storage or failure payload allocates (X-812, D-847)"

GENERATED = "  // generated by conformance/tools/integer_families.py from its tables (6.4; X-1377): do not edit"
INT_TAIL = [("validate", "export trusted pure try func validate(value: Int) Int fails RefinementOutOfRange",
             "the value when it lies in the refinement of the receiver type; fails `refinement.out_of_range` otherwise; O(1)")]


def bounds(width: int, signed: bool) -> tuple:
    return (-(1 << (width - 1)), (1 << (width - 1)) - 1) if signed else (0, (1 << width) - 1)


def span(width: int, signed: bool) -> str:
    return f"[-2^{width - 1}, 2^{width - 1}-1]" if signed else f"[0, 2^{width}-1]"


def members(name: str, width: int, signed: bool) -> list:
    """(member name, declaration, contract) of every family member of one type, in table order."""
    words = {"range": span(width, signed), "w": width, "w1": width - 1, "shift": "arithmetic" if signed else "logical",
             "div_overflow": f" and `numeric.overflow` for -2^{width - 1} / -1" if signed else ""}
    out = []
    for op, second, contract in CHECKED:
        out.append((op, f"export trusted pure try func {op}(a: {name}, {second}: {name}) {name}{fails(op, signed)}", contract.format(**words)))
    for op, contract in WRAPPING + SATURATING:
        out.append((op, f"export trusted pure func {op}(a: {name}, b: {name}) {name}", contract.format(**words)))
    for op, fails_, params, contract, unsigned in FUNCTIONS:
        if signed or unsigned:
            head = "export trusted pure try func" if fails_ else "export trusted pure func"
            out.append((op, f"{head} {op}{params.format(T=name)}{fails(op, signed) if fails_ else ''}", contract.format(**words)))
    return out


# the signature module's private field, which makes each integer type's constructor uncallable outside the library: a
# value is written as a literal or made by a function (LR 4.4, 9.2; D-2961). The implementation library has none.
PRIVATE = ["  // private (4.4): a value is written as a literal or made by the library (9.2; D-2961); a `Void` holds nothing",
           "  handle: Void"]


def classes(comments: bool) -> list:
    """The lines of the generated classes, `Int` with its `validate` after the families; in the signature module
    (`comments` False) each with its private field."""
    lines = []
    for name, width, signed in TYPES:
        lines.append(f"export class {name} {{")
        if comments:
            lines.append(GENERATED)
        else:
            lines += PRIVATE
        rows = members(name, width, signed) + (INT_TAIL if name == "Int" else [])
        for _, declaration, contract in rows:
            if comments:
                lines.append(f"  // intrinsic: {contract}")
            lines.append("  " + declaration)
        lines.append("}")
    return lines


def rewrite_module(text: str, comments: bool) -> str:
    """The module with its classes `Int` .. `UInt` replaced by the generated ones."""
    lines = text.split("\n")
    start = lines.index("export class Int {")
    end = next(i for i, line in enumerate(lines) if line.startswith("export class Byte "))
    return "\n".join(lines[:start] + classes(comments) + lines[end:])


def payload_ops(signed: bool) -> list:
    """The checked operations whose failure carries a payload: `numeric.overflow` names its operation and
    `numeric.shift_range` its bits; `rem` fails only `numeric.divide_by_zero`, which has none. An unsigned `div`
    cannot overflow, but keeps the row its operator form has: both checkers charge `/` in a checked region with the
    payload's allocation whatever its type (6.4), and the named operation agrees with it."""
    return [op for op, _, _ in CHECKED if op != "rem"] + (["abs"] if signed else []) + ["pow"]


# Why the other members have no effect: every trusted operation has its row, an empty one with its reason (D-3140).
NO_EFFECT_WHY = {
    "rem": "machine arithmetic; its one failure, numeric.divide_by_zero, carries no payload (6.4)",
    "validate": "a comparison with the refinement's bounds; refinement.out_of_range carries no payload (6.4)",
}
TOTAL_WHY = "total machine arithmetic on the type's own bits: no heap value, no failure (6.4)"


def rewrite_effects(text: str) -> str:
    """The effect rows of every family member and `Int.validate`, in table order: `alloc` for an operation whose
    failure carries a payload, an empty row with its reason for every other (D-3140)."""
    document = json.loads(text)
    rows = document["operations"]
    names = {t[0] for t in TYPES}
    family = {op for name, width, signed in TYPES for op, _, _ in members(name, width, signed)} | {op for op, _, _ in INT_TAIL}
    ours = [i for i, r in enumerate(rows) if r["module"] == "fortis.prelude" and r["owner"] in names and r["name"] in family]
    at = ours[0]
    kept = [r for i, r in enumerate(rows) if i not in set(ours)]
    generated = []
    for name, width, signed in TYPES:
        payload = payload_ops(signed)
        for op, _, _ in members(name, width, signed) + (INT_TAIL if name == "Int" else []):
            if op in payload:
                generated.append({"module": "fortis.prelude", "owner": name, "name": op, "effects": ["alloc"], "why": PAYLOAD_WHY})
            else:
                generated.append({"module": "fortis.prelude", "owner": name, "name": op, "effects": [], "why": NO_EFFECT_WHY.get(op, TOTAL_WHY)})
    document["operations"] = kept[:at] + generated + kept[at:]
    return json.dumps(document, indent=1, ensure_ascii=False) + "\n"


# ---- the reference semantics, in Python's unbounded integers ----
class Fails(Exception):
    def __init__(self, code: str, **payload):
        super().__init__(code)
        self.code, self.payload = code, payload


def reference(name: str, op: str, args: list) -> int:
    """The result of `name.op(args)`, or raises Fails with the failure it gives (6.4)."""
    width, signed = next((w, s) for n, w, s in TYPES if n == name)
    lo, hi = bounds(width, signed)

    def checked(r: int, what: str) -> int:
        if r < lo or r > hi:
            raise Fails("numeric.overflow", operation=what)
        return r

    def wrap(r: int) -> int:
        return (r - lo) % (1 << width) + lo

    if op == "abs":
        if not signed:
            raise ValueError("an unsigned type declares no abs")
        return checked(abs(args[0]), "abs")
    if op in ("min", "max"):
        return min(args) if op == "min" else max(args)
    if op == "clamp":
        value, low, high = args
        if low > high:
            raise ValueError("clamp's low bound exceeds its high bound: the call is refused (E-REF-002)")
        return min(max(value, low), high)
    if op == "pow":
        base, exponent = args
        if exponent < 0:
            raise ValueError("a negative exponent: the call is refused (E-REF-001)")
        if abs(base) >= 2 and exponent >= width:
            raise Fails("numeric.overflow", operation="pow")      # |base|^exponent >= 2^width
        return checked(base ** exponent, "pow")
    a, b = args
    if op in ("add", "sub", "mul"):
        return checked({"add": a + b, "sub": a - b, "mul": a * b}[op], op)
    if op in ("div", "rem"):
        if b == 0:
            raise Fails("numeric.divide_by_zero")
        q = abs(a) // abs(b)
        if op == "div":
            return checked(q if (a >= 0) == (b >= 0) else -q, "div")
        r = abs(a) % abs(b)
        return r if a >= 0 else -r
    if op in ("shiftLeft", "shiftRight"):
        if not 0 <= b < width:
            raise Fails("numeric.shift_range", bits=b)
        return checked(a << b, "shiftLeft") if op == "shiftLeft" else a >> b
    if op.startswith("wrapping"):
        return wrap({"wrappingAdd": a + b, "wrappingSub": a - b, "wrappingMul": a * b}[op])
    if op.startswith("saturating"):
        return max(lo, min(hi, {"saturatingAdd": a + b, "saturatingSub": a - b, "saturatingMul": a * b}[op]))
    raise ValueError(op)


def outcome(name: str, op: str, args: list) -> str:
    """The expectation's text: the decimal result, or the failure's code and payload (`code key=value`)."""
    try:
        return str(reference(name, op, args))
    except Fails as f:
        return " ".join([f.code] + [f"{k}={v}" for k, v in sorted(f.payload.items())])


def edges(width: int, signed: bool) -> list:
    """A type's bound values: MIN, -1, 0 and MAX; an unsigned type has no -1, and takes 1 in its place."""
    lo, hi = bounds(width, signed)
    return [lo, -1, 0, hi] if signed else [0, 1, hi]


def shifts(width: int, signed: bool) -> list:
    """The shift amounts at the limits: -1 (a signed amount only), 0, 1, width - 1 and width."""
    return ([-1] if signed else []) + [0, 1, width - 1, width]


def all_ops() -> list:
    return [op for op, _, _ in CHECKED] + [op for op, _ in WRAPPING + SATURATING]


def cases() -> list:
    """The shared case table: every checked operation of every type on every pair of its bound values (the shifts on
    the shift limits), which gives each failure with its payload, and a seeded sample of pairs across the type's whole
    range for every operation, each with its expectation from Python's unbounded integers. A row's input is the type,
    the operation and its arguments as decimal text (an `UInt64` exceeds a JSON integer); its expectation is the
    result as decimal text, or the failure's code and payload as `code key=value`."""
    rng = random.Random(1377)
    rows = []
    for name, width, signed in TYPES:
        lo, hi = bounds(width, signed)
        for op in all_ops():
            seconds = shifts(width, signed) if op.startswith("shift") else edges(width, signed)
            pairs = [(a, b) for a in edges(width, signed) for b in seconds] if op in CHECKED_NAMES else []
            for _ in range(3):
                a = rng.randint(lo, hi)
                b = rng.randint(-1 if signed else 0, width) if op.startswith("shift") else rng.choice([rng.randint(lo, hi), rng.randint(max(lo, -300), min(hi, 300))])
                pairs.append((a, b))
            for i, (a, b) in enumerate(pairs):
                rows.append({"name": f"{name.lower()}_{op.lower()}_{i}", "input": {"type": name, "op": op, "args": [str(a), str(b)]},
                             "expect": outcome(name, op, [a, b])})
    return rows


def function_arguments(name: str, width: int, signed: bool, op: str, rng: random.Random) -> list:
    """The argument lists of one integer function on one type: its bound values, the exponents at the width's
    limits, and a seeded sample."""
    lo, hi = bounds(width, signed)
    values = edges(width, signed)

    def value():
        return rng.choice([rng.randint(lo, hi), rng.randint(max(lo, -300), min(hi, 300))])
    if op == "abs":
        return [[a] for a in values + [lo + 1, 1]] + [[value()] for _ in range(3)]
    if op in ("min", "max"):
        return [[a, b] for a in values for b in values] + [[value(), value()] for _ in range(3)]
    if op == "clamp":
        triples = [[v, low, high] for v in values for low in values for high in values if low <= high]
        for _ in range(3):
            low, high = sorted([value(), value()])
            triples.append([value(), low, high])
        return triples
    bases = sorted(set(values + [2, 3] + ([-2] if signed else [])))
    exponents = [0, 1, width - 1, width, 10 ** 18]
    return [[b, e] for b in bases for e in exponents] + [[value(), rng.randint(0, 70)] for _ in range(3)]


def function_cases() -> list:
    """The shared case table's rows of the integer functions (X-1378), after the families' rows: every function of
    every type on its bound values and a seeded sample, from a stream of their own so the families' rows stand."""
    rng = random.Random(1378)
    rows = []
    for name, width, signed in TYPES:
        for op in FUNCTION_NAMES:
            if op == "abs" and not signed:
                continue
            for i, args in enumerate(function_arguments(name, width, signed, op, rng)):
                rows.append({"name": f"{name.lower()}_{op}_{i}", "input": {"type": name, "op": op, "args": [str(a) for a in args]},
                             "expect": outcome(name, op, args)})
    return rows


def cases_text() -> str:
    return "[\n" + ",\n".join(" " + json.dumps(r) for r in cases() + function_cases()) + "\n]\n"


def fixture() -> str:
    """The execute fixture: each operation of each type on its bound values, one line per operation."""
    out_lines, body = [], []
    checked_ops = [op for op, _, _ in CHECKED]
    total_ops = [op for op, _ in WRAPPING + SATURATING]
    for name, width, signed in TYPES:
        body.append(f"try func checked{name}(op: Int, a: {name}, b: {name}) {name} {{")
        for i, op in enumerate(checked_ops[:-1]):
            body += [f"  if op == {i} {{", f"    return {name}.{op}(a, b) or fail", "  }"]
        body += [f"  return {name}.{checked_ops[-1]}(a, b) or fail", "}", ""]
        body.append(f"func total{name}(op: Int, a: {name}, b: {name}) {name} {{")
        for i, op in enumerate(total_ops[:-1]):
            body += [f"  if op == {i} {{", f"    return {name}.{op}(a, b)", "  }"]
        body += [f"  return {name}.{total_ops[-1]}(a, b)", "}", ""]
        body += [f"recovers func shown{name}(op: Int, a: {name}, b: {name}) String {{",
                 f"  let v = checked{name}(op, a, b) catch e {{", '    return "${e.code}"', "  }", '  return "${v}"', "}", ""]
        # one row of results for each operation: the loops are checked once for each type, not once for each operation
        body += [f"recovers func checkedRow{name}(label: StringView, op: Int, values: List[{name}], seconds: List[{name}]) String {{",
                 '  let mut line = "${label}"', "  for a in values {", "    for b in seconds {",
                 f'      line = "${{line}} ${{shown{name}(op, a, b)}}"', "    }", "  }", "  return line", "}", ""]
        body += [f"func totalRow{name}(label: StringView, op: Int, values: List[{name}]) String {{",
                 '  let mut line = "${label}"', "  for a in values {", "    for b in values {",
                 f'      line = "${{line}} ${{total{name}(op, a, b)}}"', "    }", "  }", "  return line", "}", ""]
    for name, width, signed in TYPES:
        values = ", ".join(str(v) for v in edges(width, signed))
        amounts = ", ".join(str(v) for v in shifts(width, signed))
        body.append(f"recovers func run{name}(console: Console) {{")
        body.append(f"  let values: List[{name}] = List.of({values})")
        body.append(f"  let shifts: List[{name}] = List.of({amounts})")
        for i, op in enumerate(checked_ops):
            seconds = "shifts" if op.startswith("shift") else "values"
            body.append(f'  console.print(checkedRow{name}("{name}.{op}", {i}, values, {seconds}))')
            seconds_values = shifts(width, signed) if op.startswith("shift") else edges(width, signed)
            out_lines.append(" ".join([f"{name}.{op}"] + [outcome(name, op, [a, b]).split(" ")[0] for a in edges(width, signed) for b in seconds_values]))
        for i, op in enumerate(total_ops):
            body.append(f'  console.print(totalRow{name}("{name}.{op}", {i}, values))')
            out_lines.append(" ".join([f"{name}.{op}"] + [outcome(name, op, [a, b]) for a in edges(width, signed) for b in edges(width, signed)]))
        body += ["}", ""]
    body.append("recovers func main(console: Console) {")
    body += [f"  run{name}(console)" for name, _, _ in TYPES]
    body.append("}")
    head = [f"// execute: {'|'.join(out_lines)}", "// requires: runtime", "// covers: LANG-06-04",
            "// Generated by conformance/tools/integer_families.py (6.4; X-1377): do not edit. Every operation of the checked,",
            "// wrapping and saturating families of `Int` and of each sized integer type, on the type's bound values (MIN, -1,",
            "// 0 and MAX, an unsigned type taking 1 for its -1) and the shift amounts at the limits (-1, 0, 1, width - 1 and",
            "// width); the expected results are Python's unbounded integers', so the interpreter, the VM and native code",
            "// agree with them and with each other.",
            "import fortis.host { Console }", ""]
    return "\n".join(head + body) + "\n"


def functions_fixture() -> str:
    """The execute fixture of the integer functions: each function of each type on its bound values, one line per
    function, and `pow` on the exponents at its width's limits."""
    out_lines, body = [], []
    for name, width, signed in TYPES:
        values = edges(width, signed)
        if signed:
            body += [f"recovers func abs{name}(a: {name}) String {{", f"  let v = {name}.abs(a) catch e {{", '    return "${e.code}"', "  }", '  return "${v}"', "}", ""]
        body += [f"recovers func pow{name}(base: {name}, exponent: Int<0..>) String {{", f"  let v = {name}.pow(base, exponent) catch e {{",
                 '    return "${e.code}"', "  }", '  return "${v}"', "}", ""]
        body += [f"recovers func run{name}(console: Console) {{", f"  let values: List[{name}] = List.of({', '.join(map(str, values))})"]
        if signed:
            body += [f'  let mut absolute = "{name}.abs"', "  for a in values {", f'    absolute = "${{absolute}} ${{abs{name}(a)}}"', "  }",
                     "  console.print(absolute)"]
            out_lines.append(" ".join([f"{name}.abs"] + [outcome(name, "abs", [a]).split(" ")[0] for a in values]))
        body += [f'  let mut least = "{name}.min"', f'  let mut most = "{name}.max"', "  for a in values {", "    for b in values {",
                 f'      least = "${{least}} ${{{name}.min(a, b)}}"', f'      most = "${{most}} ${{{name}.max(a, b)}}"', "    }", "  }",
                 "  console.print(least)", "  console.print(most)"]
        out_lines.append(" ".join([f"{name}.min"] + [outcome(name, "min", [a, b]) for a in values for b in values]))
        out_lines.append(" ".join([f"{name}.max"] + [outcome(name, "max", [a, b]) for a in values for b in values]))
        # constant bounds, which the checkers order: the bounds of the type and the narrowest, a single value
        lo, hi = bounds(width, signed)
        mid = 0 if signed else 1
        body += [f'  let mut clamped = "{name}.clamp"', "  for a in values {",
                 f'    clamped = "${{clamped}} ${{{name}.clamp(a, {lo}, {hi})}} ${{{name}.clamp(a, {mid}, {hi})}} ${{{name}.clamp(a, {mid}, {mid})}}"',
                 "  }", "  console.print(clamped)"]
        out_lines.append(" ".join([f"{name}.clamp"] + [outcome(name, "clamp", [a, low, high]) for a in values for low, high in ((lo, hi), (mid, hi), (mid, mid))]))
        exponents = [0, 1, width - 1, width, 10 ** 18]
        bases = sorted(set(values + [2] + ([-2] if signed else [])))
        body += [f"  let bases: List[{name}] = List.of({', '.join(map(str, bases))})", f"  let exponents: List[Int<0..>] = List.of({', '.join(map(str, exponents))})",
                 f'  let mut powers = "{name}.pow"', "  for b in bases {", "    for e in exponents {",
                 f'      powers = "${{powers}} ${{pow{name}(b, e)}}"', "    }", "  }", "  console.print(powers)", "}", ""]
        out_lines.append(" ".join([f"{name}.pow"] + [outcome(name, "pow", [b, e]).split(" ")[0] for b in bases for e in exponents]))
    body.append("recovers func main(console: Console) {")
    body += [f"  run{name}(console)" for name, _, _ in TYPES]
    body.append("}")
    head = [f"// execute: {'|'.join(out_lines)}", "// requires: runtime", "// covers: LANG-06-04",
            "// Generated by conformance/tools/integer_families.py (6.4; X-1378): do not edit. The integer functions of `Int`",
            "// and of each sized integer type on the type's bound values (MIN, -1, 0 and MAX, an unsigned type taking 1 for",
            "// its -1): `abs` (a signed type's only), `min`, `max`, `clamp` within constant bounds, which the checkers",
            "// order, and `pow` on the exponents at the width's limits; the expected results are Python's unbounded",
            "// integers', so the interpreter, the VM and native code agree with them and with each other.",
            "import fortis.host { Console }", ""]
    return "\n".join(head + body) + "\n"


def outputs() -> dict:
    return {
        LIBRARY: rewrite_module(LIBRARY.read_text(encoding="utf-8"), True),
        SIGNATURES: rewrite_module(SIGNATURES.read_text(encoding="utf-8"), False),
        EFFECTS: rewrite_effects(EFFECTS.read_text(encoding="utf-8")),
        CASES: cases_text(),
        FIXTURE: fixture(),
        FUNCTIONS_FIXTURE: functions_fixture(),
    }


def main(argv: list) -> int:
    stale = []
    for path, text in outputs().items():
        current = path.read_text(encoding="utf-8") if path.exists() else None
        if current != text:
            if "--write" in argv:
                path.write_text(text, encoding="utf-8", newline="")
            stale.append(path.relative_to(ROOT).as_posix())
    if "--write" in argv:
        print(f"integer families: wrote {len(stale)} file(s)" + (": " + ", ".join(stale) if stale else ""))
        return 0
    if stale:
        print("stale integer families (python3 -I conformance/tools/integer_families.py --write): " + ", ".join(stale))
        return 1
    print(f"integer families: {len(TYPES)} types, {len(all_ops())} family operations and {len(FUNCTION_NAMES)} functions each, current")
    return 0


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
