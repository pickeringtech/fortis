"""Bounded construction derivations, not arbitrary text mutations (X-775).

The expression grammar is recursive. Each feature production discharges its own
typing/ownership premises; its variants replace exactly one of those premises.
Generation uses no checker feedback. Keep this oracle independent of both checkers.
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
}
FAMILIES = tuple(VIOLATIONS)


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

    def variants(self):
        return tuple(replace(self, violation=v) for v in VIOLATIONS[self.family])

    def derivation(self):
        return {'family': self.family, 'expression': asdict(self.expr),
                'premises': [asdict(v) for v in VIOLATIONS[self.family]],
                'broken': asdict(self.violation) if self.violation else None,
                'present': self.present, 'failure': self.failure, 'depth': self.depth}

    def simpler(self):
        for e in self.expr.simpler():
            yield replace(self, expr=e)
        if self.depth:
            yield replace(self, depth=0)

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
                   bool(rng.randrange(2)), bool(rng.randrange(2)), rng.randrange(1, 5))
