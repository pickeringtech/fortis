# Ambiguity corpus (DEL-02)

Programs that exercise the places where the Fortis grammar, read naively, could be parsed in more
than one way. Each site has at least three programs. The generated parser must parse every program
with exactly one parse: no undocumented fallback; the decisions it takes are those of the lexer
(policy P1) or the documented parser policies P2 (greedy option/repetition) and P3 (ordered choice),
listed in `conformance/generated/lookahead.md` and Language Reference 3.2 (X-94).

| Site | Naive ambiguity | Decision |
|---|---|---|
| S1 refinement vs comparison | `Int<0..9>` in type position vs `a < b` | lexer: `<` directly after a type name in type position is REF_OPEN (P1 family) |
| S2 braces | `{` opens a block, a record literal or a record type | P3 at the statement level: a statement starting with `{` is a block; in expression position `{ name:` is a record literal |
| S3 keyword as member | `x.from`, `x.to()`, `fortis.http.server` | lexer: a keyword after `.` is a memberName token (P1 family) |
| S4 newline runs | blank lines and comment-only lines between members | lexer: one NL per run (P1) |
| S5 marker before a call | `move p.method()` vs `move f()` vs `move p` | P3 ordered: place then method call, then closure call, then bare place |
| S6 fn type vs lambda | `fn(Int) Int` as a type vs `fn(x: Int) Int => …` as a value | position decides: types appear only after `:` / `)` / `[`, lambdas only in expression position; P2 greedy body |
| S7 type-rooted primaries | `Name(args)` constructor, `Name.member(args)`, `Enum.Variant`, `Int<0..9>.validate(x)` | P2 greedy option: the optional member and call are taken when present |
| S8 range vs expression in `for` | `for i in a..<b` vs `for x in xs` vs `for x in move xs` | P3 ordered: `move place`, then range, then expression |
| S9 a head without a result | `func f() {`: the `{` opens a record result type or the body (X-345: `Void` may be left out) | P3 ordered: a return type first, so `) { low: Int } {` keeps its record result; a `{` that is not a record type is the body |
| S10 `as` after an operand | `n as Int8` a conversion, `report e as r`, `is V as m` and `import m as a` a binding, `n as Int<0..100>` a refinement, `n as Int < m` a comparison (X-475) | P2 greedy repetition: `as` continues the operand only before a type name (`as Name`, `as alias.Name`), so a lowercase name after it ends the expression; lexer P1: `<` directly after the target type name opens a refinement, so a comparison of a converted value is parenthesised |
| S11 range pattern vs the forms it overlaps | `(1)..9` a range with a parenthesised bound vs the tuple pattern `(1)`; `low..high` a range over const bounds vs the binding `low`; `Foo(1)..2` a range over a constant call vs the variant pattern `Foo(1)` (X-517) | P3 ordered: a match pattern tries the range pattern first, and a pattern without `..` or `..<` falls to the other forms |
| S12 `[` | `[1, 2]` a list literal vs `xs[0]` an index, `List[Int]` type arguments, `fn[a]` a capture list, an `application` entry's `[a, b]` and a `[` at the start of a line (X-1379) | P2 greedy repetition: after an operand `[` continues it as an index or type arguments, so only where an expression begins does it open a literal; lexer P1: `[` is no leading continuation token, so a line that begins with it is a new statement; P3 ordered: a head entry tries its own list before a constant list literal |
| S13 `let` after `if` or `while` | `if let present(x) = e {` an optional's test vs `if e {` a condition, a `let` statement in the block, a record literal in the test's expression and a label before `while let` (X-1414) | `let` begins no expression, so the first token decides; the test's expression ends before the block's `{` as an `if` condition's does (P2, P3 as for `if`) |
| S14 `:` in a bracketed literal | `[k: v]` a map literal and `[:]` the empty map vs `[a, b]` and `[]` list literals, a key or value that is itself a list or record literal, a named argument's `:` and a record's, `(a, b)` a tuple of constants vs `(a)` a parenthesised constant, and entries over lines (X-1415) | the first element's `:` decides, and no expression ends in a `:` (a named argument's, a record's and a refinement's lie inside their own brackets); P2 greedy option for a constant tuple's `, …` after its first constant |
