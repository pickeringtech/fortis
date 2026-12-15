"""Bounded construction derivations, not arbitrary text mutations (X-775).

The expression grammar is recursive. Each feature production discharges its own
typing/ownership premises; its variants replace exactly one of those premises.
Generation uses no checker feedback. Keep this oracle independent of both checkers.

Each valid program's `expected()` is the observation its construction entails, derived
here from the expression's value and the derivation's parameters, never by running
Fortis: the spec the three backends are judged against, not only against each other.
"""
from dataclasses import asdict, dataclass, replace
import random


@dataclass(frozen=True)
class Expr:
    rule: str
    value: int
    low: int
    high: int
    children: tuple = ()
    type: str = 'Int'

    def source(self):
        if not self.children:
            return str(self.value)
        a, b = self.children
        return f'({a.source()} {self.rule} {b.source()})'

    def simpler(self):
        yield Expr('literal', 0, 0, 0)
        yield Expr('literal', self.value, self.value, self.value)
        yield from self.children


def integer(rng, depth):
    if depth <= 0 or rng.randrange(4) == 0:
        v = rng.randrange(0, 11)
        return Expr('literal', v, v, v)
    a, b = integer(rng, depth - 1), integer(rng, depth - 1)
    op = rng.choice(('+', '-', '*'))
    value = {'+': lambda: a.value + b.value, '-': lambda: a.value - b.value,
             '*': lambda: a.value * b.value}[op]()
    if not -(2**63) <= value < 2**63:
        return a
    # All leaves are literals; the exact interval follows by interval arithmetic.
    return Expr(op, value, value, value, (a, b))


@dataclass(frozen=True)
class Violation:
    name: str
    rule: str
    code: str
    premise: str


# One premise per variant. A checker may emit additional consequences of that
# single broken premise, but the nominated code must occur in its judgement.
VIOLATIONS = {
    'generics': (Violation('concrete-return', 'LANG-06-01', 'E-TYP-040',
                           'An unbounded T is not assignable to the concrete type Int (LR 6.1, 6.10).'),),
    'refinements': (Violation('lost-proof', 'LANG-06-02', 'E-REF-001',
                              'The return requires the parameter to be proved within 0..10.'),),
    'optionals': (Violation('lost-narrowing', 'LANG-06-08', 'E-TYP-040',
                            'The present value is usable as Int only after a null test.'),),
    'outcomes': (Violation('dropped-outcome', 'LANG-10-02', 'E-OBL-001',
                           'The outcome binding must be consumed before the block ends.'),),
    'ownership': (Violation('missing-marker', 'LANG-07-01', 'E-OWN-001',
                            'An owned Cell argument from a place requires move or copy.'),
                  Violation('conflicting-loan', 'LANG-07-05', 'E-OWN-010',
                            'An editable loan cannot start while a read loan is live.')),
    'functions': (Violation('wrong-parameter', 'LANG-08-04', 'E-TYP-040',
                            'The callback parameter type must match the function type.'),),
    'effects': (Violation('false-noalloc', 'LANG-11-03', 'E-EFF-001',
                          'A noalloc function cannot construct a heap-backed List.'),),
    'collections': (Violation('wrong-element', 'LANG-06-01', 'E-TYP-040',
                              'Every List[Int] element must be assignable to Int.'),),
    'inferred-element': (Violation('trusted-literal', 'LANG-06-02', 'E-REF-001',
                                   'An integer literal in an aggregate with no expected type is an Int, so a read of an '
                                   'element written since is proved within the literal\'s value only by a check '
                                   '(LR 3.5, 6.3; D-2570).'),),
    'total-duration': (Violation('negative-count', 'LANG-06-02', 'E-REF-001',
                                 'A Duration constructor\'s count is an Int<0..>: a negative count is not within it '
                                 '(LR 6.3, 15).'),),
}
FAMILIES = tuple(VIOLATIONS)


@dataclass(frozen=True)
class Expected:
    """What a valid program's run must show on every backend: its exit status, its standard output, and each failure
    record's code with the payload the construction fixes (None where it fixes none). The rest of a failure record
    (its kind, message and origin) is the runtime's own, which the backends are compared on with each other."""
    status: int
    stdout: str
    failures: tuple = ()


INT_MAX = 2**63 - 1


def wrapping(n):
    """`Int.wrappingAdd`'s and `Int.wrappingMul`'s result: the signed 64-bit two's complement of the exact value."""
    return (n + 2**63) % 2**64 - 2**63


# The total-duration production (D-1684): `Duration.days` and its kin take a count `Int<0..>`, and a count past the
# signed 64-bit nanosecond range gives the largest Duration, 2^63 - 1 nanoseconds (LR 15, the owner's decision of
# 10 December 2026, review Q8). Each unit: its constructor, its nanoseconds, and the largest count that fits.
UNITS = tuple((name, nanos, INT_MAX // nanos) for name, nanos in (
    ('days', 86_400 * 10**9), ('hours', 3_600 * 10**9), ('minutes', 60 * 10**9), ('seconds', 10**9),
    ('milliseconds', 10**6)))

# The inferred-element production (D-2570): an aggregate whose element type comes from a literal alone, written
# with a value outside that literal's value, then read where a refinement to the literal's value would be trusted.
# Its valid twin writes the aggregate's type on its binding and reads the integer as an Int.
# An element is built around one integer: its literal form, the path that reads the integer, its written type, and
# whether the path is a place a field assignment can write (a tuple's item is not).
ELEMENTS = (
    (lambda x: f'{{ n: {x} }}', '.n', '{ n: Int }', True),
    (lambda x: f'({x}, 0)', '.0', '(Int, Int)', False),
    (lambda x: f'{{ p: {{ n: {x} }} }}', '.p.n', '{ p: { n: Int } }', True),
    (lambda x: f'{{ p: ({x}, 1) }}', '.p.0', '{ p: (Int, Int) }', False),
    (lambda x: f'({{ n: {x} }}, 2)', '.0.n', '({ n: Int }, Int)', False),
)
ASSIGNABLE = tuple(i for i, e in enumerate(ELEMENTS) if e[3])
# Each aggregate: how it is built from the literal, how it is written, and where its integer is read. The `editable`
# ones write a field through an editable loan, so they take only elements whose path is a place.
AGGREGATES = ('List.of push', 'list literal push', 'list set', 'Map.of set', 'Map.of add', 'nested list push',
              'list field push', 'editable parameter', 'editable loan', 'editable field')
READS = ('binding', 'argument')
SHAPES = len(AGGREGATES) * len(ELEMENTS) * len(READS)


def parts(i, shape):
    """Aggregate `i` of an inferred-element program of `shape`: its kind (AGGREGATES) and its element (ELEMENTS)."""
    kind = AGGREGATES[(shape + i) % len(AGGREGATES)]
    element = (shape // len(AGGREGATES) + i) % len(ELEMENTS)
    if kind.startswith('editable'):
        element = ASSIGNABLE[element % len(ASSIGNABLE)]
    return kind, element


def aggregate(i, shape, v, w, read, typed=False):
    """Aggregate `i` of an inferred-element program: (declarations, the block that builds, writes and reads it).
    `read(x, i)` gives the statements that read the integer at expression `x`; `typed` writes the aggregate's type on
    its binding, so nothing is inferred from the literal."""
    kind, element = parts(i, shape)
    make, path, typ, _ = ELEMENTS[element]
    decl = ''

    def binding(name, written):
        return f'let mut {name}: {written}' if typed else f'let mut {name}'
    each = f'for x in xs {{\n{read("x" + path, i)}\n}}'
    entries = f'for entry in m {{\nlet value = entry.1\n{read("value" + path, i)}\n}}'
    if kind == 'List.of push':
        body = f'{binding("xs", f"List[{typ}]")} = List.of({make(v)})\nxs.push({make(w)})\n{each}'
    elif kind == 'list literal push':
        body = f'{binding("xs", f"List[{typ}]")} = [{make(v)}]\nxs.push({make(w)})\n{each}'
    elif kind == 'list set':
        body = f'{binding("xs", f"List[{typ}]")} = [{make(v)}, {make(v)}]\nxs.set(1, {make(w)}) or fail\n{each}'
    elif kind == 'Map.of set':
        body = f'{binding("m", f"Map[Int, {typ}]")} = Map.of((0, {make(v)}))\nm.set(1, {make(w)})\n{entries}'
    elif kind == 'Map.of add':
        body = f'{binding("m", f"Map[Int, {typ}]")} = Map.of((0, {make(v)}))\nm.add(1, {make(w)}) or fail\n{entries}'
    elif kind == 'nested list push':
        body = (f'{binding("xss", f"List[List[{typ}]]")} = [[{make(v)}]]\nxss.push([{make(w)}])\n'
                f'for xs in xss {{\n{each}\n}}')
    elif kind == 'list field push':
        body = (f'{binding("r", f"{{ xs: List[{typ}] }}")} = {{ xs: List.of({make(v)}) }}\nr.xs.push({make(w)})\n'
                f'for x in r.xs {{\n{read("x" + path, i)}\n}}')
    elif kind == 'editable loan':
        body = f'{binding("r", typ)} = {make(v)}\n{{\nlet e = editable r\ne{path} = {w}\n}}\n{read("r" + path, i)}'
    else:
        decl = f'func write{i}(r: editable {typ}) {{\nr{path} = {w}\n}}\n'
        place = 'r' if kind == 'editable parameter' else 'outer.inner'
        made, written = (make(v), typ) if kind == 'editable parameter' else (f'{{ inner: {make(v)} }}', f'{{ inner: {typ} }}')
        body = f'{binding(place.split(".")[0], written)} = {made}\nwrite{i}(editable {place})\n{read(place + path, i)}'
    return decl, '{\n' + body + '\n}'


def reads(i, shape, v, w):
    """The integers aggregate `i` of an inferred-element program reads, in order: a list's or a map's elements in
    their order (a map's in the order its keys were first set, LR 6.7), or a record's field once, after its write."""
    kind, _ = parts(i, shape)
    return (w,) if kind.startswith('editable') else (v, w)


def alone(shape, i):
    """The shape whose first aggregate is aggregate `i` of `shape`, with the same read."""
    a, e = len(AGGREGATES), len(ELEMENTS)
    return (shape + i) % a + a * ((shape // a + i) % e) + a * e * (shape // (a * e) % len(READS))


@dataclass(frozen=True)
class Program:
    seed: int
    index: int
    family: str
    expr: Expr
    # Parameters independently vary structure and exercise both control-flow arms.
    present: bool = True
    failure: bool = False
    depth: int = 1
    violation: Violation | None = None
    # which aggregates, elements and read an inferred-element program starts from (SHAPES of them), and which unit
    # a total-duration program starts from
    shape: int = 0

    def variants(self):
        return tuple(replace(self, violation=v) for v in VIOLATIONS[self.family])

    def derivation(self):
        return {'family': self.family, 'expression': asdict(self.expr),
                'premises': [asdict(v) for v in VIOLATIONS[self.family]],
                'broken': asdict(self.violation) if self.violation else None,
                'present': self.present, 'failure': self.failure, 'depth': self.depth, 'shape': self.shape}

    def simpler(self):
        for e in self.expr.simpler():
            yield replace(self, expr=e)
        if self.depth:
            yield replace(self, depth=0)
        if self.family == 'inferred-element':
            # each aggregate of the program alone, as the first of a program of one
            for i in range(1, self.depth):
                yield replace(self, depth=1, shape=alone(self.shape, i))

    def literals(self):
        """An inferred-element program's literal and the value written over it: 199 more, or less at the top."""
        v = max(self.expr.value, -INT_MAX)
        return v, (v + 199 if v <= INT_MAX - 199 else v - 199)

    def argument_read(self):
        return READS[self.shape // (len(AGGREGATES) * len(ELEMENTS)) % len(READS)] == 'argument'

    def durations(self):
        """A total-duration program's constructors: (unit, count), the count clamped to `Int<0..>`'s 64-bit range."""
        return tuple((UNITS[(self.shape + i) % len(UNITS)][0],
                      min(max(UNITS[(self.shape + i) % len(UNITS)][2] + self.expr.value, 0), INT_MAX))
                     for i in range(max(self.depth, 1)))

    def expected(self):
        """The observation the valid program's construction entails, from the expression's value and the derivation's
        parameters alone; None for a variant, whose spec is a rejection, so no backend may run it to a success."""
        if self.violation is not None:
            return None
        v = self.expr.value
        if self.family == 'generics':
            return Expected(0, f'value {v}\n')                     # identity hands the text back
        if self.family == 'refinements':
            return Expected(0, f'{v if 0 <= v <= 10 else 0}\n')    # the proof arm, else `return 0`
        if self.family == 'optionals':
            return Expected(0, f'{v if self.present else 0}\n')    # null takes `return 0`
        if self.family == 'outcomes':
            if self.failure:
                # `pending or fail` leaves `main` with Broken before the print: one report, exit status 1 (4.6)
                return Expected(1, '', (('generated.broken', None),))
            return Expected(0, f'{v}\n')
        if self.family == 'ownership':
            # The loan prints inside its block. `take` owns its Cell parameter, which is destroyed when `take` returns,
            # after its result `x.value` is read (LR 7.9, 9.4): its cleanup prints the drop once, before `main`
            # prints the result. The moved `cell` is not destroyed again, and `shared` has no cleanup of its own.
            return Expected(0, f'loan {v}\ndrop {v}\n{v}\n')
        if self.family == 'functions':
            return Expected(0, f'{wrapping(v + v)}\n')            # the lambda adds the captured offset, the same value
        if self.family == 'effects':
            return Expected(0, '1\n')                              # the list of one item's count
        if self.family == 'collections':
            return Expected(0, f'{wrapping(2 * v)}\n' * 2)        # the item, pushed again, each doubled
        if self.family == 'inferred-element':
            # Each aggregate prints the integers it holds after the write; with `failure` the first written value
            # fails its check, `refinement.out_of_range` with the bounds and the value (LR 6.13), and ends `main`.
            v, w = self.literals()
            out = []
            for i in range(max(self.depth, 1)):
                for n in reads(i, self.shape, v, w):
                    if self.failure and n != v:
                        return Expected(1, ''.join(out), (('refinement.out_of_range',
                                                          {'low': str(v), 'high': str(v), 'value': str(n)}),))
                    out.append(f'{n}\n')
            return Expected(0, ''.join(out))
        if self.family == 'total-duration':
            # the count's nanoseconds, or the largest Duration past the unit's largest count (LR 15; D-1684)
            nanos = dict((name, n) for name, n, _ in UNITS)
            return Expected(0, ''.join(f'{min(count * nanos[unit], INT_MAX)}\n' for unit, count in self.durations()))
        raise ValueError(self.family)

    def source(self):
        e = self.expr.source()
        bad = self.violation.name if self.violation else ''
        head = 'import fortis.host { Console }\n'
        decl, body, mods = '', '', ''
        if self.family == 'generics':
            result = 'Int' if bad else 'T'
            decl = f'func identity[T](x: owned T) {result} {{ return move x }}\n'
            body = f'let text: String = "value {self.expr.value}"\nlet result = identity(move text)\nconsole.print("${{result}}")'
        elif self.family == 'refinements':
            cond = 'true' if bad else 'n >= 0 && n <= 10'
            decl = f'pure func bounded(n: Int) Int<0..10> {{\nif {cond} {{ return n }}\nreturn 0\n}}\n'
            body = f'console.print("${{bounded({e})}}")'
        elif self.family == 'optionals':
            cond = 'true' if bad else 'n != null'
            decl = f'pure func unbox(n: Int?) Int {{\nif {cond} {{ return n }}\nreturn 0\n}}\n'
            arg = e if self.present else 'null'
            body = f'let n: Int? = {arg}\nconsole.print("${{unbox(n)}}")'
        elif self.family == 'outcomes':
            decl = ('error Broken {\ncode: "generated.broken"\n}\n'
                    'try func attempt(n: Int, broken: Bool) Int {\n'
                    'if broken { fail Broken() }\nreturn n\n}\n')
            consume = '0' if bad else ('pending or fail' if self.failure else 'pending or recover 0')
            body = (f'let pending = attempt({e}, {str(self.failure).lower()})\n'
                    f'let result = {consume}\nconsole.print("${{result}}")')
            mods = 'try ' if self.failure else 'recovers '
        elif self.family == 'ownership':
            # Cleanup prints through explicit retained authority, so duplicate or
            # early destruction is visible in the ordinary byte comparison.
            decl = ('class Cell {\nexport value: Int\nconsole: Shared[Console]\n'
                    'cleanup(editable self) { self.console.print("drop ${self.value}") }\n}\n'
                    'func take(x: owned Cell) Int { return x.value }\n')
            head = 'import fortis.host { Console }\n'
            marker = '' if bad == 'missing-marker' else 'move '
            edit = 'let conflict = editable cell\n' if bad == 'conflicting-loan' else ''
            body = (f'let shared = Shared.create(move console)\n'
                    f'let mut cell = Cell(value: {e}, console: shared.retain())\n'
                    '{\nlet loan = alias cell\n' + edit +
                    'shared.print("loan ${loan.value}")\n}\n'
                    f'let result = take({marker}cell)\nshared.print("${{result}}")')
        elif self.family == 'functions':
            param = 'Bool' if bad else 'Int'
            # A named generic caller, a captured lambda and a returned scalar
            # exercise function values at more than the direct-call position.
            decl = f'pure func apply(f: pure fn({param}) Int, n: {param}) Int {{ return f(n) }}\n'
            arg = 'true' if bad else e
            body = (f'let offset = {e}\nlet work = pure fn[offset](n: Int) Int => Int.wrappingAdd(n, offset)\n'
                    f'console.print("${{apply(work, {arg})}}")')
        elif self.family == 'effects':
            claim = 'pure noalloc' if bad else 'pure'
            decl = f'{claim} func make(n: Int) List[Int] {{ return List.of(n) }}\n'
            # A chain varies depth independently of expressions. The claim is
            # broken at make alone; wrappers make propagation observable too.
            prev = 'make'
            for i in range(self.depth):
                name = f'wrap{i}'
                decl += f'pure func {name}(n: Int) List[Int] {{ return {prev}(n) }}\n'
                prev = name
            body = f'let xs = {prev}({e})\nconsole.print("${{xs.count()}}")'
        elif self.family == 'inferred-element':
            # The literal's own value, so its type is exact where nothing else is expected, and a written value
            # outside it. Depth aggregates in a row, each in a block of its own. The valid program writes each
            # aggregate's type on its binding and reads the integer as an Int, or with `failure` narrows it with a
            # check, which fails at the first written value; the violation infers the type from the literal and
            # trusts the read.
            v, w = self.literals()
            refined = f'Int<{v}..{v}>'
            argument = self.argument_read()

            def read(x, i):
                checked = self.failure and not bad
                value = f'{x} as {refined} or fail' if checked else x
                if argument:
                    if checked:
                        return f'let k = {value}\nconsole.print("${{trusted{i}(k)}}")'
                    return f'console.print("${{trusted{i}({value})}}")'
                return f'let k{": " + refined if bad else ""} = {value}\nconsole.print("${{k}}")'
            blocks = []
            for i in range(max(self.depth, 1)):
                d, block = aggregate(i, self.shape, v, w, read, typed=not bad)
                if argument:
                    param = refined if bad or self.failure else 'Int'
                    d += f'pure func trusted{i}(k: {param}) Int {{\nreturn k\n}}\n'
                decl += d
                blocks.append(block)
            body = '\n'.join(blocks)
            mods = 'try ' if ' or fail' in body else ''
        elif self.family == 'total-duration':
            # Depth constructors in a row, of units in turn from the shape's, each count the unit's largest plus the
            # expression's value, so at, below or past the boundary; each prints the nanoseconds it holds. The
            # violation makes the first count negative.
            lines = []
            for i, (unit, count) in enumerate(self.durations()):
                if bad and i == 0:
                    count = -max(count, 1)
                lines.append(f'let d{i} = Duration.{unit}({count})\nconsole.print("${{d{i}.nanoseconds()}}")')
            body = '\n'.join(lines)
        elif self.family == 'collections':
            value = 'true' if bad else e
            body = (f'let mut xs: List[Int] = List.of({e})\nxs.push({value})\n'
                    'let ys = xs.map(fn(n: Int) Int => Int.wrappingMul(n, 2))\n'
                    'for item in ys { console.print("${item}") }')
        else:
            raise ValueError(self.family)
        return head + decl + f'{mods}func main(console: Console) {{\n{body}\n}}\n'


def generate(seed, index):
    if not 0 <= seed < 2**64 or index < 0:
        raise ValueError('seed must fit u64 and case index must be non-negative')
    # Each case has its own stream: replay does not need to generate its prefix.
    rng = random.Random(f'fortis-soundness-v1:{seed}:{index}')
    return Program(seed, index, FAMILIES[index % len(FAMILIES)], integer(rng, rng.randrange(1, 4)),
                   bool(rng.randrange(2)), bool(rng.randrange(2)), rng.randrange(1, 5), shape=rng.randrange(SHAPES))
