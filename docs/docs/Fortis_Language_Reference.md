# Fortis Language Reference

**Document:** FSPEC-0.2-LR • **Date:** 10 December 2026, for Fortis 1.1.0 (first issued 22 October 2026) • **Status:** normative reference for Fortis Language 1.0, edition 1 of the language (the core), which Fortis 1.1.0 implements. Companion documents: `Fortis_Specification.md` (overview and index), `Fortis_Platform_Specification.md` (kits), the Delivery Programme (requirements register, gates, evidence; kept with the maintainers' planning records). The normative grammar is `reference/grammar/fortis.ebnf`.

## Contents

- [0. How to read this document](#0-how-to-read-this-document)
- [1. What Fortis is](#1-what-fortis-is)
- [2. A complete worked module](#2-a-complete-worked-module)
- [3. Lexical structure](#3-lexical-structure)
- [4. Modules and packages](#4-modules-and-packages)
- [5. Statements and expressions](#5-statements-and-expressions)
- [6. Types](#6-types)
- [7. Ownership](#7-ownership)
- [8. Functions and closures](#8-functions-and-closures)
- [9. Classes, interfaces, mixins and enums](#9-classes-interfaces-mixins-and-enums)
- [10. Outcomes and failures](#10-outcomes-and-failures)
- [11. Effects and contracts](#11-effects-and-contracts)
- [12. Cleanup, async and concurrency](#12-cleanup-async-and-concurrency)
- [13. Observation schemas and statements](#13-observation-schemas-and-statements)
- [14. Test declarations](#14-test-declarations)
- [15. Core runtime inventory](#15-core-runtime-inventory)
- [16. Reserved declaration heads for kits](#16-reserved-declaration-heads-for-kits)
- [Appendix A. Keyword inventory](#appendix-a-keyword-inventory)
- [Appendix B. Closed decisions](#appendix-b-closed-decisions)
- [Appendix C. Lowering reference and the Rust-expressible subset](#appendix-c-lowering-reference-and-the-rust-expressible-subset)
- [Appendix D. Rule index and old requirement IDs](#appendix-d-rule-index-and-old-requirement-ids)
- [Appendix E. Glossary](#appendix-e-glossary)

## 0. How to read this document

This document defines the Fortis core language: the syntax, the static rules and the execution semantics that every conforming implementation (the definitional interpreter, the development VM and the native backend that emits Rust) must agree on. It does not describe HTTP, databases, web UI, telemetry pipelines or dependency injection; those are kits and live in the Platform Specification.

**Rules.** Normative rules are numbered `LANG-<section>-<nn>` and collected in a table at the end of each section with their acceptance evidence. Prose between the tables is also normative unless marked *illustrative* or *rationale*.

**Examples.** Every example is marked on its first line. `// accept` means a conforming implementation must accept the program. `// reject: E-XXX-NNN` means it must reject it with that diagnostic code at the marked line. `// execute: <result>` states the required observable result. `// illustrative` marks a fragment, a signature list or a template with `…` or bracketed placeholders; it shows a shape and is not a fixture. An `accept`, `reject` or `execute` example that is not a complete module is a statement sequence and is checked as the body of a function. The conformance tooling in `conformance/` extracts every marked block into the corpus (`conformance/corpus`; `extract.py --check` keeps it equal to this document), and the gate holds each block to its marker: the `syntax` step parses every block against the EBNF; the `docs` step runs every block of the core subset through the production toolchain, so an `accept` block is checked and then run, tested or built to validated typed IR, a `reject` block is refused with its code at its marked line, and an `execute` block gives its result on the VM; the `execute` step runs every `// execute:` block on the definitional interpreter and compares its result with the marker; and the `parity` step requires the reference checker to agree, and the interpreter, the VM and native code to give the same results. A block that imports a kit runs in its kit's step.

**Decisions and marks for review.** A rule that cites a register row (`X-…`) records the decision behind it, and a rule the owner has decided cites its row alone. A rule still marked "for review" is normative and implemented like any other: both checkers and the three executions hold it, and the conformance suite checks it. Only its wording or a detail may still be refined, and only as the stability rules allow (4.8); the owner's decision then replaces the mark with its row (X-1450).

**Judgements.** Static rules are written as judgements of the form `Γ ⊢ e : τ ▷ loans, effects, obligations`, read "under environment Γ, expression `e` has type `τ`, creates these loans, has these effects and leaves these obligations". The full judgement is defined in section 7.1 and extended in sections 10 and 11.

**Precedence of sources.** Where this document and the EBNF disagree on syntax, the EBNF wins and the disagreement is a defect to fix. Where this document and an example disagree, the rule text wins.

## 1. What Fortis is

Fortis is a general-purpose, statically checked, compiled programming language designed so that software written mostly by AI agents can be read, reviewed and trusted by humans. It optimises for a reader who sees a file or a diff and needs to answer, without tooling: who owns this value, can this call change it, can this call fail and who handles that, what effects does this function have, and when is this observation recorded. Every one of those questions has a visible answer in the source.

What a reader can see in the file is every *local* decision: ownership operations, mutation permission, failure disposition, effect claims and observation points. Transitive facts (what an imported function ultimately does, which provider a dependency resolves to, what a deployment plan allocates) come from imported signatures and the build configuration, which the toolchain prints next to the source; the language guarantees that those imported signatures cannot be weaker than the bodies behind them.

The language is library-first. A Fortis program is a set of packages; a package is a set of modules; a module is one file. Applications, command-line tools, servers and libraries are all built from the same core with explicit imports. Platform capabilities (HTTP, data access, web UI including SPA and PWA, telemetry, jobs) are ordinary libraries that an application imports; nothing in the core depends on them.

The core design choices are:

- **Explicit ownership.** Assigning or passing an existing owned value states `copy`, `alias` or `move`. Mutable access is a visible `editable` loan. There are no hidden clones or reference counts.
- **Three distinct answers.** An optional value (`T?`), a Boolean and a fallible outcome (`Outcome[T]`) are different types with different operators (`??`, `||`, `or`). Nothing is truthy.
- **Linear failures.** A fallible result must be consumed exactly once: propagated with `or fail`, recovered with `or recover`, handled with `catch` or `match`, or reported with `report`. Dropping an outcome is a compile error.
- **A closed effect set.** `pure`, `noalloc`, `async` and `try` are checked facts about a function, computed transitively from a closed set of eight effects. Contracts are conjunctions of them and nothing else.
- **Lexical loans and synchronous cleanup.** Loans end at the end of the block that holds them; `defer` runs at block exit; async code has one cancellation point (`await`) and structured `scope`s.
- **Three executions, one meaning.** The same checked program runs on the definitional interpreter, on a development VM with hot reload, and as a native executable that a production backend emits as safe Rust (`forbid(unsafe_code)`); the VM and the native backend execute the same checked intermediate representation, and all three must agree on every program.

Fortis is not a scripting language, has no runtime reflection, no inheritance, no macros, no exceptions and no implicit conversions: a value changes type only where the code names how, `as` (6.13) at the value or `coerced by` (8.5) at the parameter that takes it (X-1413). A reader can determine every binding's type, ownership and effects from the file and the signatures it imports.

### 1.1 Notation economy

Fortis puts more words on the page than most languages, so every piece of notation has to earn its place. The rule is: **a symbol or keyword exists only if it changes what a reader may conclude about ownership, mutation, failure, effects or timing.** Decoration, repetition and punctuation that carries no decision are removed. This is the complete inventory of non-alphabetic notation and the question each answers; a construct that answers no question in this table is not in the language.

| Notation | Answers | Not used for anything else |
|---|---|---|
| `{ }` | where a block, record literal or record type begins and ends | — |
| `( )` | call, parameter list, tuple, grouping | — |
| `Name[ ]` | generic arguments after an uppercase name | — |
| `place[ ]` | index after a lowercase place | no slices |
| `[ ]` | a list literal where an expression begins, `[a, b]` is `List.of(a, b)`; a map literal, `[k: v]` is `Map.of((k, v))` and `[:]` the empty map (6.2) | no set literals, no list patterns |
| `fn[ ]` | the capture list of a lambda, only when it is non-empty | — |
| `+ - * / %` `<< >>` `& \| ^` | integer and float arithmetic, proof-required on integers; the operator form of the checked `Int.add` family | no overloading |
| `== !=` `< <= > >=` | `Equatable` and `Comparable`, plus IEEE comparison on floats | — |
| `&& \|\|` `!` | Boolean logic only | no truthiness |
| `+=` and friends | sugar for `x = x op e` | — |
| `< >` | a refinement on a type, in type position only | comparison in expression position only |
| `:` | "has type", named argument, record field, label, a map literal's entry | no ternary, no slicing |
| `=` | assignment; initialiser in `let` | no equality |
| `=>` | expression body of a function, lambda or match arm | no map literals |
| `.` | member access and module paths | no range (`..` is a separate token) |
| `..` `..<` | integer ranges in `for` headers, refinements and range patterns (9.8) | — |
| `?` `?.` | optional type suffix; optional chaining | never error propagation |
| `??` | absent-value fallback | — |
| `@` | apply an aspect: `@name(args)` on the line above a function head | nothing else; contracts are not applied with `@` |
| `${ }` | string interpolation | — |
| `//` | comment; documentation when directly above a declaration | — |
| `,` | separator in every list | — |
| `...` | spread of a place into a constructor; forwarding of remaining aspect arguments | — |

Keywords that look like ceremony but carry a decision: `let` (a new name, not a reassignment), `mut` (this binding changes), `copy`/`alias`/`move`/`editable` (how this place is used, including as a receiver), `owned`/`editable` on a parameter (what the callee may do), `try`/`pure`/`noalloc`/`async`/`recovers` and a named contract in the same position (what the function may do), `or fail`/`or recover`/`catch` (what happens to a failure), `give` (this block produces a value), `export` (visible outside the module). Each of these would otherwise be inferred from somewhere the reader cannot see.

Silence also has exactly one meaning per position: an unmarked argument or receiver is a read loan that ends when the call returns (or, for an `async` call, with the future it produces), an unmarked `for` source is a read loan that lasts for the loop, and an unmarked assignment or return is a fresh value or a trivial one. A reader who sees no marker knows the line neither mutates nor transfers nor keeps a loan beyond the call or the future it is in.

Two deliberate costs. `(f() or fail).amount` needs its parentheses because `or` binds loosest; the idiom is `let v = f() or fail` on its own line, which is also where a reviewer wants the failure decision to be. And an `async` call looks like a call: it builds a `Future`, and the `await` or `launch` that runs it is the visible point.

What was removed to keep noise down: semicolons; `/* */` comments and a separate `///` documentation-comment form (a `///` line is a `//` comment, 3.7); `yield`; `or die`; `nostate`; a separate `self: editable Self` spelling (now `editable self`, like any parameter); `alias editable` (now `editable`); `alias type` transparent aliases (so `alias` has one meaning and `type X = …` is always nominal); `within` (a loan names its origin with `from`, and is never stored in a field, 7.7); `give` in single-expression match arms (only block arms need it); empty `fn[]` capture lists; `::` paths; operator overloading; implicit `it`; postfix `?` for errors; `new` (constructors are named `create`, `of` or `from`); `return` in expression-bodied functions.

The formatter prints every inferred fact in canonical form, so a formatted file shows the closure kind, the loan modes and the modifiers the checker used; a reader of a formatted file never has to infer them. The one exception is a lambda's inferred `pure` and `noalloc`, which the formatter does not print back (one the author wrote is kept): the function type the lambda is passed to states what it must be, and the checker enforces it there (8.2, X-345).

The v0.2 reading migrations retain the older accepted forms (X-795). A rewrite resolves declarations by identity
and preserves grouping, evaluation order, ownership, failures and effects. Release migration evidence compares
the old and new programs' output, exit status and test results on the interpreter, VM and native backend.
Rejected programs retain their diagnostic codes; fragments and declarations without an entry point or tests
are checked as such, rather than counted as executed programs. Fixtures specifically demonstrating an older
accepted form are kept in that form.
An explicit string conversion that itself fixes a generic argument is not redundant contextual notation:
the formatter retains it so that an owned `String` cannot become an inferred `StringView` (X-795, D-820).

## 2. A complete worked module

This module is the running example for the rest of the document. It is a small invoicing library in a package named `acme.billing`, in the file `src/invoices.ft`, so its module path is `invoices` and other packages import it as `acme.billing.invoices`.

```fortis
// accept
import fortis.text
import fortis.money { Money, Currency }

// A customer identifier. Distinct from every other Int-backed id.
export type CustomerId = Int<1..>

// A line on an invoice. All fields are exported, so the generated
// constructor Line(description: ..., quantity: ..., unitPrice: ...)
// is usable from other modules.
export class Line derive Equatable {
  export description: String
  export quantity: Int<1..10000>
  export unitPrice: Money

  // Read-only method: `self` borrows read-only by default.
  export pure try func total(self) Money {
    return Money.multiply(self.unitPrice, self.quantity) or fail
  }
}

// Invoice status is a closed enum with payloads.
export enum InvoiceStatus derive Equatable {
  Draft
  Issued(at: Timestamp)
  Paid(at: Timestamp, reference: String)
  Voided(reason: String)
}

// Declared failure kinds with stable codes.
export error EmptyInvoice {
  code: "billing.invoice.empty"
  message: "An invoice must have at least one line"
}

export error CurrencyMismatch {
  code: "billing.invoice.currency_mismatch"
  payload { expected: Currency, found: Currency }
  message: "Line currency ${found} does not match invoice currency ${expected}"
}

// An interface: anything that can be rendered to text.
export interface Renderable {
  pure func render(self) String
}

// A mixin contributes methods and requires methods, never fields.
export mixin Summarised {
  requires pure func title(self) String
  requires pure func lineCount(self) Int

  export pure func summary(self) String {
    return "${self.title()} (${self.lineCount()} lines)"
  }
}

export class Invoice implements Renderable with Summarised {
  export customer: CustomerId
  export currency: Currency
  lines: List[Line]            // module-private field
  status: InvoiceStatus

  // Associated constructor function: no `self`, called as Invoice.create(...).
  export pure try func create(customer: CustomerId, currency: Currency, lines: owned List[Line]) Invoice {
    if lines.isEmpty() {
      fail EmptyInvoice()
    }
    for line in lines {
      if line.unitPrice.currency != currency {
        fail CurrencyMismatch(expected: currency, found: line.unitPrice.currency)
      }
    }
    return Invoice(customer: customer, currency: currency, lines: move lines, status: InvoiceStatus.Draft)
  }

  export pure func title(self) String => "Invoice for customer ${self.customer}"
  export pure func lineCount(self) Int => self.lines.count()

  // Mutating method: the receiver is an exclusive loan.
  export pure func issue(editable self, now: Timestamp) Void {
    self.status = InvoiceStatus.Issued(at: now)
  }

  export pure try func total(self) Money {
    let mut sum = Money.zero(self.currency)
    for line in self.lines {
      let lineTotal = line.total() or fail
      sum = Money.add(sum, lineTotal) or fail
    }
    return move sum
  }

  export pure func render(self) String {
    let mut out = text.Builder.create()
    editable out.appendLine(self.summary())
    for line in self.lines {
      editable out.appendLine("${line.quantity} x ${line.description}")
    }
    let statusText = match self.status {
      Draft => "draft"
      Issued(at: issuedAt) => "issued ${issuedAt}"
      Paid(at: paidAt, reference: ref) => "paid ${paidAt} (${ref})"
      Voided(reason: why) => "void: ${why}"
    }
    editable out.appendLine(statusText)
    return out.finish()
  }
}

// A free function using a closure with an explicit capture list and kind.
export pure func countExpensive(invoice: Invoice, threshold: Money) Int {
  let isExpensive = pure fn[alias threshold](line: Line) Bool {
    return Money.greaterThan(line.unitPrice, threshold)
  }
  return invoice.lines.countWhere(isExpensive)
}

// Defer runs at every exit of the block, before locals are dropped; its body
// is checked at each exit, so `audit` may be used freely in between.
export recovers func withAudit(audit: editable List[String], invoice: Invoice) Money? {
  defer {
    editable audit.push("checked ${invoice.customer}")
  }
  let total: Money? = invoice.total() catch e {
    report e
    recover null
  }
  return move total
}

test "total sums lines" {
  let lines = List.of(
    Line(description: "Widget", quantity: 2, unitPrice: Money.of(Currency.GBP, 10d)),
    Line(description: "Gadget", quantity: 1, unitPrice: Money.of(Currency.GBP, 5d)),
  )
  let invoice = Invoice.create(customer: CustomerId(42), currency: Currency.GBP, lines: move lines) or fail
  expect (invoice.total() or fail) == Money.of(Currency.GBP, 25d)
}

test "quantity boundary" cases {
  "minimum": { quantity: 1, expected: 10d }
  "ten":     { quantity: 10, expected: 100d }
} as row {
  let line = Line(description: "x", quantity: row.quantity, unitPrice: Money.of(Currency.GBP, 10d))
  expect (line.total() or fail).amount == row.expected
}
```

An application in another package uses this library through an import and an entry point:

```fortis
// accept — src/app.ft in package acme.invoicing-cli; project.yaml has `entry: app`
import fortis.host { Host }
import acme.billing.invoices { Invoice, Line, CustomerId }
import fortis.money { Money, Currency }

export try func main(args: List[String]) Void {
  let caps = Host.capabilities()               // the only source of I/O authority (section 11.6)
  let lines = List.of(Line(description: "Consulting", quantity: 3, unitPrice: Money.of(Currency.GBP, 120d)))
  let mut invoice = Invoice.create(customer: CustomerId(7), currency: Currency.GBP, lines: move lines) or fail
  editable invoice.issue(Timestamp.epoch())
  caps.console.print(invoice.render())
}
```

The rest of this document explains every construct used above.

## 3. Lexical structure

### 3.1 Source text

Source files are UTF-8 with the extension `.ft`. Identifiers are ASCII in v1: a letter or underscore followed by letters, digits or underscores. Unicode is permitted in string literals, comments and data. A byte-order mark is rejected. A file that is not UTF-8 is refused as unreadable (`E-NAM-001`), naming the line and column of its first byte that is not, in the same words on both checkers; a character no token starts with is `E-SYN-000` at it. A record's message, and its `found_token`, write a character as every reader of the toolchain writes one: `\n`, `\t`, `\r`, `\0`, `\\` and `\'` for those six, `\u{HEX}` for a control character, a blank other than the space, a line or paragraph separator and an invisible character, and the character itself otherwise, so a message never holds a character that breaks its line, drives a terminal or cannot be seen (X-1298, for review). An invisible character is any of Unicode's format characters (general category Cf, such as U+200B, U+FEFF, U+0600 and the tags U+E0000 to U+E007F) and any default-ignorable code point (such as U+034F, U+115F, U+3164 and the variation selectors U+FE00 to U+FE0F), by one table both checkers share (X-1309, for review; D-2035). Source text is an untrusted input with quotas (PROG-SEC-01): a file over 16 MiB or 2,000,000 tokens, or nesting brackets, blocks, prefix operators or string interpolations more than 256 deep, is `E-LIM-002` and is not parsed.
Expression nesting within this quota is checked normally, including its expected type; it must not overflow the checker's stack (X-753).

### 3.2 Lines, statements and continuation

LF and CRLF end a line; a lone U+000D is whitespace between tokens and an ordinary character inside a string literal, comment or block (X-1019).

A newline ends a statement unless one of the following holds:

- the newline is inside `(`…`)`, `[`…`]` or `{`…`}` that belongs to the same expression or argument list;
- the last token on the line is one of the **trailing continuation tokens**: `,` `(` `[` `=` `=>` `+` `-` `*` `/` `%` `<<` `>>` `&` `|` `^` `&&` `||` `??` `==` `!=` `<` `<=` `>` `>=` `..` `..<` `.`; the `<` that opens a refinement and the `>` that closes one are distinct tokens from the comparison operators (the lexer knows it is in a refinement, Appendix lexer note 2) and are **not** continuation tokens, so `type Score = Int<0..100>` ends its line normally;
- the first token on the next line is one of the **leading continuation tokens**: `.` `or` `catch` `??` `else` `)` `]` `with` `where` `implements` `derive` `from`.

`[` is not a leading continuation token, so a line that begins with `[` after a line that ends in an operand begins a new statement, a list literal (6.2), and is never an index of the line before; inside `(`…`)` or `[`…`]`, where a newline ends nothing, `a` and a `[` on the next line are an index, as on one line (X-1379, for review).

**Parsing decisions.** The grammar is parsed with a bounded lookahead over token classes and no symbol table (LANG-03-03). Three decisions resolve the places where the grammar alone would allow more than one reading, and a generated parser must make exactly these (X-94): (P1) the lexer emits one `NL` for any run of newlines, blank lines and comment-only lines; (P2) an option or repetition whose body can start is taken, so operator and postfix chains are as long as possible and an expression-bodied lambda or match arm extends to the end of the enclosing expression; (P3) where alternatives overlap they are tried in grammar order and the first that parses wins, within the current statement: a statement that starts with a place is an assignment when an assignment operator follows the place and an expression otherwise, a `for` header is read as `move place`, then a range, then an expression, `let x = move p` is the plain `let`, a parenthesised type is tried before a tuple type, `.name(` or `?.name(` is a method call, and an `application` head entry's `[` is the head's own list before a constant list or map literal (X-1379, X-1415).

Braces are of two kinds. A **body brace** opens a statement block (after a function head, `if`, `else`, `while`, `for`, `loop`, `defer`, `scope`, a match arm's `=>`, `catch e`, or an inner block statement) or a declaration body (`class`, `enum`, `interface`, `mixin`, `error`, `contract`, `aspect`, `observation`, `implement`, `match`, a `cases` table). Inside a body, items are separated by one or more newlines; newlines directly after the `{` and directly before the `}` are permitted and ignored, so a body may be empty, multi-line, or written on one line as `{ statement }`. An **expression brace** (record literal, record type) is an ordinary delimiter under the first rule above. The kind is decided by the token before the `{`: after `=`, `(`, `,`, `:`, `[`, `??`, `==`, `!=`, a compound assignment operator, `return`, `give`, `fail` or `recover` it is an expression brace; after anything else, including the name or parameter list of a declaration head, it is a body brace. The first rule applies to the innermost enclosing delimiter: a newline inside a body brace that is itself inside `(` or `[` still ends a statement, so a multi-line closure body in an argument list is written like any other body. A record type or record literal tolerates newlines directly after its `{` and directly before its `}` whichever kind the lexer assigned, and `,` already continues a line, so a record whose fields each sit on one line parses under either classification. The classification is visible only where a record's `{` is classified as a body brace, which happens for a record type directly after `)` (a return type) and a record literal directly after `=>` (an expression body): inside such a record a field broken across lines is a parse error, so it is written on one line or in parentheses.

There is no automatic semicolon insertion and no semicolon token. A `;` anywhere outside a string, a comment, a fenced block or a raw template region (section 16) is a parse error (`E-SYN-001`). A token sequence that is not a sentence of the grammar and matches no more specific syntax code is `E-SYN-000`. `return`, `fail` and `give` take their operand on the same logical line; a bare `return` on its own line returns `Void`.

### 3.3 Identifier categories by case

The first character of an identifier decides its grammatical category. This rule is lexical, needs no symbol table, and is what lets the parser distinguish generic application from indexing and refinement from comparison.

| First character | Category | Examples |
|---|---|---|
| Uppercase letter | type, interface, mixin, enum, enum variant, contract, error kind, observation schema | `Invoice`, `List`, `Draft`, `FastCalculation` |
| Lowercase letter or `_` | value, function, method, field, parameter, module alias, label | `invoice`, `total`, `text`, `outer` |

Module path segments are lowercase (`billing.invoices`). A package name is a dotted sequence of lowercase segments (`acme.billing`): each segment is a lower-case letter or `_`, then lower-case letters, digits and `_`, so that an import can write it and nothing in it is hidden. A manifest whose `name` is not one is refused as malformed (`E-NAM-001`), with the record at its line (X-1309, for review; D-2035). Constants are ordinary lowercase bindings declared with `const`.

### 3.4 Keywords

Keywords are reserved: they cannot be used as identifiers in any declaration or binding position (`E-SYN-002`). Checking and execution commands report the same syntax record before lowering, including a keyword used as a parameter name (X-809; D-54.6). One check reports every keyword used as an identifier in a source, in source order, up to 100: each is read as the identifier it stands for and the reading goes on, and a fault that no keyword explains ends the list with its own record (`E-SYN-000`). A keyword is reported so where reading it as a name lets its statement read to its end; where the statement fails further on all the same (`let model = = 1`, or a parameter list over several lines with another mistake), that statement's `E-SYN-000` is reported, at the keyword, in its place. The judgements of a source that reads (the operator families, the modifiers' order, and the interpolation holes of 3.6, a keyword inside a hole included) come once it has no such keyword, and of those only the first in source order is reported (4.2), so a keyword in a second hole is reported by a later check (D-2975). The one relaxation is member position: after `.`, and as the name of a method or associated function, a keyword is an ordinary name (the grammar's `memberName`), which is what lets the library spell `String.from(view)` and `Customer.where(...)`. The lexer never reclassifies a keyword; the grammar admits it where `memberName` appears. The complete inventory, with the section that defines each word, is Appendix A. Kits add **declaration heads** (`application`, `model`, `component`, `context`, …); these are also reserved by the core grammar so that no module using any kit can use them as identifiers (section 16).

### 3.5 Literals

| Literal | Form | Type |
|---|---|---|
| Integer | `0`, `42`, `1_000_000`, `0xFF`, `0b1010`, `0o17` | from context; default `Int`. The literal's value must fit the target type and refinement, checked at compile time (`E-REF-001`, a violated refinement: the literal's interval is exact). |
| Float | `1.5`, `2e10`, `3.0f32` | `Float`; suffix `f32` gives `Float32`. A float literal needs a `.` or an exponent. |
| Decimal | `10d`, `19.99d` | `Decimal` |
| Boolean | `true`, `false` | `Bool` |
| String | `"text ${expr}"` | `StringView from static` for literals without interpolation (static storage); `String` (allocates) when interpolation is present: a fresh value that a call may borrow as a `StringView` for the statement, but that a binding annotated `StringView` cannot hold (`E-TYP-040`); every interpolated expression must be `Displayable` (`E-TYP-040` naming `Displayable` as the expected type) |
| Raw string | `"""…"""` | `StringView from static`; no interpolation, no escapes |
| Byte string | `b"abc"` | `BytesView from static` |
| Duration | `250ms`, `3s`, `2min`, `1h` | `Duration` |
| Null | `null` | the absent case of any `T?` |

Underscores may separate digit groups. A literal of a trivial type is a fresh value and never needs an ownership marker. A list literal, `[1, 2, 3]`, is an expression rather than a token: it is `List.of(1, 2, 3)` (6.2).

### 3.6 Strings and interpolation

`${expression}` inside a double-quoted string interpolates. The interpolated text is on one line and contains no comment. The expression is evaluated exactly once, left to right with the rest of the string, and must have a type implementing `Displayable`. An interpolated expression cannot be a fallible call or an `await`; write the call on its own line and interpolate the binding. Interpolation takes an implicit read loan of the places it names. A backslash escapes the character after it: `\n`, `\t`, `\r` and `\0` are the line feed, the tab, the carriage return and the NUL scalar (X-597, D-570), and `\\`, `\"` and `\$` are the backslash, the quote and the dollar sign, so `\${` is the text `${` and opens no hole: a literal whose every `${` is escaped has no interpolation and is a `StringView from static` (3.5, 6.6). Any other escaped character stands for itself too, but it is no escape, and a reader may take it for one: `"\u{1b}"` is the text `u{1b}`. Edition 1 keeps that meaning (4.8); `check` and `test` give the warning `E-NAM-014` at each, whose correction writes the character alone (write `\\` before it for a backslash), and Edition 2 refuses it (D-1911; X-1449). The same holds in a byte string; a raw string has no escapes. Escaping for HTML or other contexts is never part of string interpolation; templates in the Web UI kit apply contextual escaping separately.

### 3.7 Comments and documentation

There is one comment form: `//` to the end of the line. There are no block comments and no separate documentation-comment token.

**Documentation runs** (X-1411). A run of `//` lines immediately above a declaration, with no blank line between the run and the declaration, is that declaration's documentation. The run may stand above the declaration's first aspect, and comment lines between its aspects and its head belong to it. Every module-level declaration, every member of a class, enum, interface or mixin (a method, an associated function, a field, a constant, a conversion, `cleanup`) and every enum variant can have one. The comment run that begins on a module's first line and is followed by a blank line, an `import` or the end of the file is the module's documentation; a run directly above the module's first declaration is that declaration's. A line's text is what follows `//`, less one space if one follows. An example marker on a run's first line (`// accept`, `// reject: …`, `// execute: …`, `// illustrative`; section 0) and a tracing link line (`implements …`, `verifies …`; 4.1) are not documentation text, so a marker directly above a declaration does not become its description. `fortis view`, `fortis trace`, `fortis doc` and the language server read the same run.

**Text.** Documentation is Markdown: paragraphs, lists, emphasis, links, code spans and fenced blocks; anything else is shown as text, and HTML is never interpreted. Its first sentence is its summary.

**References.** A code span whose text is a name path (names joined by `.`, optionally followed by an argument list) is a reference, resolved in the declaration's scope: its parameters, `self` and type parameters, its type's members, the module's declarations and imports, the prelude, then a module path written out, and last a name that exactly one other module of the package, or the standard library, declares at its top level (a comment may name what its module does not import); each further name resolves in the one before it, a parameter's, field's or `self`'s through its declared type. A span equal to the `code` of an error the package can name names that error. A reference that does not resolve is `E-DOC-001` when its first name begins with an upper-case letter, or when its first name resolves to a type, a parameter, a field or `self` and a later name does not; any other span is code text. At `--lint-level strict`, a single lower-case name in a function's or method's documentation that names nothing in its scope is `E-DOC-004`.

**Failure claims.** In a function's or method's documentation, a code span directly after the word `fails` (or `fails with`), or after another claim with only `,`, `or` or `and` between, is a failure claim; `never fails`, `not fail` and `cannot fail` start none. It is `E-DOC-002` when the function is not `try`, or when it names an error that is not in the function's inferred failure set and that set is closed (8.1, 10.3). A comment need not state failures: `fortis doc` shows the set (11.3).

**Code in documentation.** A fenced block in documentation is shown as written and is never compiled or run; a block tagged `fortis` that parses neither as a module nor as statements is `E-DOC-003`. An example that must stay true is an attached `examples` block (14). This is the owner's decision of 9 December: the earlier sentence that a fenced `fortis` block in documentation is compiled as an example with a marker was never implemented, and no comment used it.

These records are reported by `fortis doc` and the language server, never by `fortis check`, and neither checker reads documentation (the owner's decision of 9 December). They are warnings at every lint level and never change a command's exit status.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-03-01 | A `;` outside strings, comments, fenced blocks and raw template regions MUST be a parse error. | Negative lexer corpus. |
| LANG-03-02 | Newline termination and continuation MUST follow the token lists in 3.2 exactly. | Continuation corpus with every listed token. |
| LANG-03-03 | Identifier category MUST be decided by the first character as in 3.3. | Parser ambiguity corpus (no symbol table). |
| LANG-03-04 | Every keyword in Appendix A MUST be reserved in every declaration and binding position except the name of a method or associated function; member position after `.` and that name position MUST admit it as a name (`memberName`). | Keyword-as-identifier negative tests. |
| LANG-03-05 | Literal typing MUST follow 3.5; an out-of-range literal MUST be rejected at compile time. | Literal corpus. |
| LANG-03-06 | Interpolated expressions MUST be evaluated once, in order, and MUST NOT be fallible or suspending. | Side-effect order and negative tests. |
| LANG-03-07 | The documentation of a declaration and of a module MUST be the run 3.7 defines, and every tool that reads documentation MUST read the same run (X-1411). | Documentation-run corpus: aspects, members, variants, markers, link lines, module runs, blank lines. |
| LANG-03-08 | `fortis doc` MUST resolve references and failure claims as 3.7 states and report `E-DOC-001` to `E-DOC-004` as warnings only (X-1411). | Reference corpus with the expected records and link targets. |
| LANG-03-09 | In Edition 1 a backslash before a character that 3.6 gives no escape for MUST leave that character standing for itself, and both checkers MUST report it as the warning `E-NAM-014`, with a correction that writes the character alone (D-1911; X-1449). | Escape corpus: strings, byte strings, holes, raw strings, on every backend. |

### 3.8 Fenced embedded-language blocks

A fenced block is one `BLOCK` token and a primary expression, never a constant expression (v0.4; X-1001).
It opens outside strings and comments with a maximal run of at least three backticks, immediately followed by a
tag of the form `[a-z_][A-Za-z0-9_]*`. A keyword cannot be a tag. The optional hole mark is a run of at least two
`$` characters directly after the tag; without a mark the hole opener is `${`. With a mark of *m* dollar signs,
it is *m* dollar signs followed by `{`. Extra dollar signs before an opener remain text.

If the opening line after the info string contains only spaces and tabs, the block is multi-line. Otherwise it
is inline: one separating space after the info string is removed, and the remaining text ends at the first
maximal run of exactly the opening fence's length on that line, outside a hole. A multi-line block ends at the
first later line whose first characters other than spaces and tabs are exactly that fence, outside a hole.
The rest of the closing line is ordinary Fortis source. Runs of any other length remain text.

In a multi-line block the closing fence's spaces and tabs are its margin. Every non-blank text line begins with
that exact margin, which is removed. A blank line loses the margin when present and otherwise becomes empty.
The lines strictly between the fences are joined with `\n`, without a final line end. CRLF becomes LF; a lone
CR remains. Inline text, trailing spaces and tabs are otherwise unchanged. Positions inside a block count the
original source's Unicode scalars, including the removed margin. Formatting may move the margin with the
surrounding code but preserves the block's text and value.

A hole holds one Fortis expression on one line, with balanced braces and string literals scanned as in 3.6.
It contains no comment, no line end and no run of three backticks, even inside a string. Holes are evaluated
once, left to right, with implicit read loans, and cannot be fallible or suspending (LANG-03-06). Each hole's
effects are checked independently of the enclosing function and of other holes; an HTML hole that can fail or
suspend is `E-EMB-004`, even in a `try` or `async` function (D-1293). An empty or
malformed hole is refused. The module's token and nesting quotas include its holes (3.1).

An untagged or unclosed fence is `E-SYN-010`; a text line missing its margin is `E-SYN-011`; an invalid tag,
a single-dollar mark or a missing inline separator is `E-SYN-012`; an invalid hole is `E-SYN-013`. When literal
`${…}` text was mistaken for a hole, lengthen the hole mark and the intended hole openers together.

The tag names an installed binding, not a run-time string or a user function. Importing a module, in any form,
installs its binding: `fortis.web.ssr` installs `html` (16.1), `fortis.regex` installs `regex` (16.2) and
`fortis.data.sqlite` installs `sqlite` (16.3). A tag that names no installed binding is `E-EMB-001`, whose correction imports the module that installs the tag when there is one (X-1405).
Bindings check their text and the types and contexts of holes, then elaborate into ordinary core code checked for
ownership and effects. They cannot add lexical rules or make a hole's value part of the source language's
structure. The code a binding generates carries that binding's mark, which alone permits the private members its
module keeps for generated code; source that spells the same code has no such permission, and one binding's mark
gives none of another's (X-1405). File-backed blocks and user-defined bindings are reserved for later
versions; `embed` remains a reserved word.

## 4. Modules and packages

### 4.1 Packages

A **package** is the unit of distribution, versioning and visibility. It is a directory with `project.yaml` and `src/`, and optionally a lockfile. The manifest names the package (`name: acme.billing`), its version, its edition (`edition:`, 4.8), its dependencies, its public modules (`exports:`) and, for an application, its entry module (`entry:`). Packages are nominal: two different versions of the same package in one build are different packages, and their types never interchange.

```yaml
schema: fortis.project/v1
name: acme.billing
version: 1.4.0
edition: 1
exports: [invoices, money]
dependencies:
  fortis: "1.0"
```

A manifest names each top-level key once: a key written twice, with the same value or another, is refused as a malformed manifest (`E-NAM-001`), never read as its first or its last value (X-1225, for review). So does each section, such as `dependencies:`, for the keys on its lines, however a key is quoted: a dependency named twice is refused before compatibility and resolution. Each key also has one shape. `schema`, `name`, `version`, `entry` and `root` are one value on their line; `exports`, `kits` and `targets` are a list on their line (`exports: [invoices, money]`); `dependencies` is a section whose every line is `NAME: VERSION`; `lint`, `architecture`, `specs`, `features` and `edition` (4.8) take the shapes their own rules state. A key in another shape, such as `dependencies: [lib]`, `entry: [main]` or `exports:` written as a section, is a malformed manifest (`E-NAM-001`). The record of a repeated or mis-shaped key sits at its line (X-1229, for review), and so does the refusal of a `lint`, `specs` or `features` value: at the line of the feature or lint key it concerns, else at the key's own (X-1298, for review).

Both checkers read a manifest, and a lockfile, by one table of what a line, a blank and a character are (X-1298, for review). A line ends at a line feed, or at a carriage return directly before one. The blanks trimmed around a key or a value are the `White_Space` characters 6.6 lists that are not refused here: tab, space, U+00A0, U+1680, U+2000 to U+200A, U+202F, U+205F and U+3000. A control character other than tab (C0, DEL or C1, a carriage return anywhere but before a line feed included) or a line or paragraph separator (U+2028, U+2029) is refused wherever it stands, comments included, as a malformed manifest (`E-NAM-001`) or an unreadable lockfile (`E-NAM-020`), with a record at its line, so that no reader keeps, drops or breaks a line at what another reads otherwise. A record that quotes a manifest's or a lockfile's text, a key, a name or a version, writes its characters as 3.1 says (X-1309, for review; D-2035). In a manifest, a `#` outside quotes that begins a line's text or follows a blank starts a comment, which runs to the line's end and is no part of a key or a value, as in YAML: `edition: 1  # may be left out` states edition 1, while `"1 # x"` and `1#x` are values that hold a `#`. A quote, `"` or `'`, runs to the next of the same character (X-1328, for review; D-2118). A value that opens a quote ends at its closing quote, which only blanks and a comment may follow: `version: "1.0.0"#v`, `entry: 'main'x` and a quote left open are refused as a malformed manifest (`E-NAM-001`) at their line, in a one-value key, a list's item and a section's entry alike, rather than read with their quotes (X-1337, for review; D-2152).

Dependencies name exact versions, found in the root package's parent directory as `<name>@<version>` first, then `<name>`; the found manifest must have the requested identity. The parent directory is the one that holds the package directory however a command names it: `.`, `..` and a path through either name the same package and the same parent, on every command of both toolchains (X-1275, for review; D-2030). A `..` after a symbolic link resolves as the operating system resolves it: with `alias/link` a link to `real/sub`, `alias/link/../app` names the package `real/app` and its dependencies are found in `real/`, whether a command is given the package directory or a module file named through it; a link with no `..` after it keeps its spelling, so `alias/app` searches `alias/` (X-1108; D-2119). Version ranges, path and vendored dependencies arrive with the registry in v1.4 (X-1077).

A manifest may also hold feature tracing's `specs:` and `features:` (X-349). `specs:` names a directory, or a list of directories, whose Markdown files are the package's specifications. `features:` is a section with one line per feature, such as `checkout: { spec: specs/checkout.md, modules: [checkout, domain.orders] }`. Each line gives the feature's name (a lower-case letter, then lower-case letters, digits, `-` and `_`), its spec (a Markdown file) and a non-empty list of module prefixes. Every path stays inside the package. `fortis check` checks only this shape, and refuses a malformed key as it refuses any malformed manifest (`E-NAM-001`); `fortis trace` judges the rest. Any other key is refused (X-1195, X-1207, for review).

**Feature tracing** is tooling only: `fortis check` does not read spec files or links (X-349; PROG-PRD-45). In a spec, an **item** is a Markdown heading, outside fenced code, whose first word is an ID such as `SHOP-CHK-01`: an upper-case letter, then upper-case letters and digits, then one or more parts of upper-case letters and digits, each after a `-`. Its text runs to the next heading of the same or a higher level. A line of a declaration's documentation comment that reads `implements` and then IDs, separated by commas or spaces, links the declaration to those items; on a test or a property, a `verifies` line links the test. A line whose first word after `implements` or `verifies` does not start with an upper-case letter and contain a `-` is prose, not a link (X-1208, for review).

`fortis trace [DIR] [FEATURE...]` lists each feature's items, with the declarations that implement them and the tests that verify them. For the whole package it reports, as errors, a link word that names no item of the package's specs (`E-TRC-001`), and a missing spec file or `specs:` directory, a module prefix that matches no module, an ID two items share, `verifies` on a declaration that is not a test, `implements` on a test, or a link line that no declaration's documentation run holds, such as one above an enum's variant, in an error's body or a function's, or set apart from every declaration by a blank line (`E-TRC-004`; X-1294, for review). For the features it traces it lists, as warnings, an item nothing implements (`E-TRC-002`), and an exported top-level declaration of the feature's modules that neither it nor one of its members names in an `implements` line (`E-TRC-003`). An `implement` block is named by the type it is for, and its methods are that type's members (`module.Type.method`, X-1200). Its exit status is 1 when it reports an error (X-1209, for review). `fortis view --spec ID [DIR]` shows an item with the code and tests that name it, and `fortis view --why FILE:LINE` the declaration at a line with its items and features (X-1210, for review).

The lockfile `fortis.lock` (written by `fortis lock [DIR] [--search DIR]` or `fortisc lock`) pins what a build depends on (PROG-ARC-04). It names the root package's identity, the digests of the compiler, the standard library and the Rust toolchain, and the identity (`name@version`) and content digest of every package the manifests reach, so two versions of one package are two entries. When a package has a lockfile, resolution uses only it. A dependency a manifest names that the lockfile does not pin at that version, a pinned package no manifest reaches, or an unreadable lockfile is `E-NAM-020`. A lockfile names each key once and pins each package once: a key or a package written twice, with the same value or another, makes it unreadable, never read as its first or its last value, with the record at the repeated line, as is any refusal of one of its lines (X-1298, for review). A lockfile that is not a regular file after following symbolic links is refused with the same code before reading or writing it (X-1114, for review). A package, compiler, standard library or Rust toolchain whose digest differs from the pinned one is `E-NAM-021`. Each record names the divergence. Nothing is fetched to resolve a lockfile. `fortis check` verifies the package pins and the compiler and standard-library digests, which it computes without running anything; a native build also verifies the Rust toolchain (X-133), which is the one that the build runs: Rust's tools are never started in a project's folder, so a `rust-toolchain.toml` or a `.cargo/config.toml` there has no effect (D-2430). The toolchain's own pins are held within a compatibility set: when the lockfile's standard-library pin names a set of this toolchain's major version (`fortis 1.0 sha256:…`; all of 1.x is one set), a compiler or standard-library digest that differs is an `E-NAM-021` warning on `check`, `run` and `test`, whose message says so, and the command goes on, so a package locked by an earlier 1.x toolchain, or by a v0.x one of set 1.0, keeps checking (4.8). Every command that reads the lockfile to run or test the package reports the warning the same way, on each backend, before the program runs: `fortis run`, `fortis run --vm` and `fortis test`, and `fortisc vm`, `run`, `test` and `native`, with or without `--tests` (X-1337, for review; D-2151). It stays an error for `fortis lock --check` and for a release build (`fortis build`), so reproducible builds stay enforced, and `fortis lock` pins the toolchain in use. A pin of another set, or one that names none, is an error everywhere (the owner, 27 November 2026; X-1326, for review; D-2111).

`fortis lock` defaults to the current directory; `--search DIR` replaces the sibling search directory. `--check` verifies all pins without writing. Both commands write identical bytes: the compiler pin hashes the built production `fortisc` executable beside the reference toolchain, not the Python interpreter; checking reads that executable without running it (X-1081, for review).

The content digest frames each file's package-relative UTF-8 path, a zero byte, its byte length as an
unsigned eight-byte big-endian integer, and its contents, in path order. It includes the manifest and every
file below the package, including dot-names and files below `src/build/`, `src/target/` and `tests/`.
Only the root `fortis.lock`, root version-control directory `.git/`, and root output directories `build/`
and `target/` are excluded. Symbolic links naming `src/` or `tests/` are traversed; other directory symbolic links are not, as
in module loading. File symbolic links contribute the bytes read through them. A non-UTF-8 file or directory name anywhere in the walked tree, including an excluded output or
version-control directory, is a package-load refusal, `E-NAM-001` at its manifest, before locking or
checking. An entry whose metadata, directory listing or included file contents cannot be read is the same
refusal; a symbolic-link loop is a read failure, never an empty file. An included entry that is neither
a regular file nor a directory after following symbolic links is refused before its contents are read,
including a device or FIFO (X-1092, X-1109, X-1114, for review).

Resolution assigns each package identity to one directory, including the root package. An identity found
in a second directory is refused with `E-NAM-001` at the manifest requesting it. Lock writing and
verification use this same mapping; they cannot pin another directory in place of the loaded package.
Directories are compared after resolving symbolic links. An entry module listed in `exports:` also has
a library role: formatting preserves its exported `main` signature and capability acquisition. The enclosing
package is found from the path supplied, before following a source-root or file symbolic link. If that
path has no enclosing manifest, the link target may supply the package; a file outside the source roots
of an enclosing package remains standalone (X-1093, X-1110, for review). For formatting, both the
supplied path and the file resolved by the operating system determine the role. A legacy entry is
migrated only when both identify it as the root package's entry, and neither identifies it as an
exported module. Directory formatting visits each resolved file once, through its own path, and
follows directory links only for a package's `src/` and `tests/` roots. Module names collapse `.` and
`..` lexically before the entry comparison (X-1116, for review).

Diagnostic paths are normalised lexically: `.` and `..` components are collapsed without following
symbolic links. Paths inside the toolchain checkout are repository-relative and paths outside it are
absolute (X-1094, for review). Before reading or writing an input, every command (`check`, `run`,
`vm`, `test`, `build`, `view`, `fmt`, `lock`, `migrate`, `effects`, `parse`, `mir`, `ir`, `syntax`,
`elaborate`, `decls`, `cfg`, `summaries`, `validate` and `dev`, where provided) compares the supplied path with
its lexical normalisation.
If they name distinct existing files or directories, the command refuses with one `E-NAM-001` naming
both paths, without reading or writing either. Otherwise file access retains parent components for
the operating system to resolve after symbolic links (X-1116, for review). Both lock writers use that same absolute path, without resolving links or collapsing parent components,
to choose the search parent; link resolution is used to compare directory identities (X-1108, for review).
A source operand may be a regular file or a pipe or FIFO after following symbolic links, including
`/dev/stdin` when backed by one. A pipe or FIFO is read to its end, up to 16 MiB (16,777,216 bytes);
reading one byte beyond that limit is `E-NAM-001`, saying the source is too large. Character and block
devices (including a terminal, `/dev/zero` and `/dev/null`), sockets and source directories named with
`.ft` are refused with `E-NAM-001` before reading. Package directories remain package operands, with
the package-entry rules above. A command retains one source snapshot for all its phases, and source
paths embedded in a development-session script obey the same checks (D-1545; X-1138, for review).

A dependency on a standard package (`fortis` or `fortis.…`) must name a package of the published compatibility set (`library/fortis/compatibility.yaml`) at the set's version, because kits are versioned separately and tested only together within a set (PLAT-01-01); a version outside the set, or a name that is not in it, is `E-NAM-031`. The names `fortis` and `fortis.…` are the standard library's namespace, whose packages the toolchain supplies and never reads from a folder: a package whose manifest names it so is refused with `E-NAM-001` at its `name` line, which gives the correction (a name of its own, such as `tools` for `fortis.tools`), and its modules are still checked, so that their own findings are reported too (D-3021). A name that only begins with the letters `fortis`, such as `fortissimo` or `fortisapp`, is a package like any other. The standard library's declarations are known by identity, as its types are: a declaration is the library's only when the toolchain read it from its own library, never because its module's name is spelt `fortis…`, so a program's declaration of the same spelling meets no rule that only the library's meet, such as a constant's `of` constructors (5.1), the authorities (11.6), the `Authority` marker of a server context (Platform 4.1), the effects the toolchain tables for its body-less declarations (11.3) or the range refinements of the built-in integer types (6.3) (D-3020). A build target's feature set decides which standard modules exist (Platform Specification 1.5): `fortis check --target T` and `fortis build --target T` reject an import of a module the target lacks with `E-NAM-030`, naming the module, the feature set it needs and the target's, before any native compilation (PLAT-01-03). A package that ships a Cargo build script is refused by a native build with `E-NAM-032` (PROG-CMP-06). A program that links two versions of one package checks with the versions' types kept apart and runs on every backend, each version's functions and types running where they are named; so does a program in which two packages, or two modules, declare the same name (X-136). A type's nominal identity is its name, its declaring package and version, and its declaring module: two modules' types of one name are different types, and a type written through a module alias (`one.Node`) is that module's type. A single-file program also has its own module identity. Identity is retained at every nesting depth, including type arguments, optional, tuple, record and function types, generic substitutions and newtype representations; the same spelling never makes a program type a prelude type. Assignment, argument and result checking use that identity (`E-TYP-040` for a mismatch), as do implementation coherence, conversion pairs, interface requirements and patterns. Built-in operations and backend representations belong to the built-in declaration, not to its spelling (X-640). A manifest over 1 MiB or 10,000 lines is `E-LIM-003`, a lockfile over 8 MiB or 100,000 lines `E-LIM-004`, and JSON the toolchain reads (caches, saved fuzz inputs) over 256 MiB or nested more than 128 deep `E-LIM-005` (PROG-SEC-01). A failure inside the toolchain itself is never a crash of the command: a checker defect is `E-INT-001`, whose `reproduction` names a directory holding the input minimised to what still fails and the command that reproduces it, a native build whose generated Rust does not compile is `E-INT-002`, at the Fortis function the code came from, and a native build that cannot run a tool it needs (cargo, rustc or the linker driver missing or failing before any generated code is compiled) is `E-INT-003`, naming the tool (PROG-CMP-05). A pool launch whose work native code runs on the scheduler's thread instead of the pool's threads (12.5) is named by the warning `E-INT-004`, at the launch, with the reason: both checkers give it where they can see the shape (`fortis check`, `fortisc check`), and a native build gives it for the rest; the program still runs correctly, and the warning never changes an exit status (X-1451, for review; D-1809, D-1810, D-3045, D-3046).

A package-load refusal is a diagnostic record before checking or execution: `check`, `run` and `test`
report the same code, location and fields and exit with status 1. A refused manifest is `E-NAM-001` at
its `project.yaml`, except that the manifest quota is `E-LIM-003` (X-810; D-285). Every diagnostic record
conforms to `reference/schemas/diagnostic.schema.json`: its written class must agree with its code, its
severity and proof status must be admitted by the schema, and a correction must contain its kind and a
non-empty list of complete typed edits. Reading a record does not repair malformed fields. Additional
fields remain permitted, and existing kit records remain valid (X-810; D-640).

### 4.2 Modules

A **module** is one source file under `src/`. Its path is the file path relative to `src/`, with directory separators replaced by `.` and the extension removed: `src/invoices.ft` is `invoices` and `src/ledger/entries.ft` is `ledger.entries`. The import path seen by other packages is the package name followed by the module path: `acme.billing.invoices`, `acme.billing.ledger.entries`. A directory is not itself a module. A module has no header line; its identity comes from its path.

A package may also have a `tests/` directory beside `src/`. Every `.ft` file below it is a
**test-only module**: `tests/price.ft` in package `shop` has import path `shop.tests.price`, and
`tests/data/rows.ft` has path `shop.tests.data.rows`. All its declarations, including helpers, classes
and constants, exist only for checking and test builds. `check DIR`, `fmt` and `view` include these
modules; `test DIR` runs the selected package's tests, without running its dependencies' tests, and `test FILE` retains its package context. `run` and `build`
exclude them. A package containing both `tests/` and `src/tests/` is refused at load with `E-NAM-011`,
even if either directory is empty. A source module named `tests` (`src/tests.ft`) remains a distinct
module. Any test-only module path also supplied by an ordinary source file is the same collision
(`E-NAM-011`); dotted file names cannot bypass the boundary. More generally, a module path names one file:
two files that give one path, such as `src/a.b.ft` and `src/a/b.ft`, refuse the package at load with
`E-NAM-011`, naming both, and neither is ever read in place of the other. A source file's name is a name
followed by `.ft`; a file named `.ft` alone is not one (X-1293, for review). A test-only module cannot be the
application entry (`E-NAM-001`). These paths and the collision rule are the integrator's reading for review (X-815, v0.2 R24).

A package check or test command warns once at each `.ft` file outside `src/` and `tests/`, with
`E-NAM-008`, because that file is ignored. One in the folder that the package's application serves
(`files:`, Platform 2.3) is published, not ignored, and has no warning (X-1366). A nested package has its own source roots and is not part
of its enclosing package: the walk of `src/` and `tests/` does not enter a directory that holds a
`project.yaml`. Version-control metadata is not package source. This warning does not stop checking or testing (X-815; D-853).

A `.ft` file inside a package's directory but outside its `src/` and `tests/` is no module of the package, and is
checked alone (4.1). Nothing can resolve its import of that package, or of one of the package's dependencies, when
it runs, so such an import is `E-NAM-001` at the import, on every command that checks the file. The walk of `src/`
and `tests/` follows a link at either root and a link to a file, but no link to a directory below them, so a file
reached only through such a link (`src/shared/x.ft` with `src/shared` a link) is outside the roots in the same way,
whichever command or tool is given it, saved or held (X-1308, for review; D-2022). Every tool maps a
package's files to its modules and refusals by these rules alone, with the texts an editor or an agent holds read
as saved over their files: `check`, the daemon, the language server and the MCP subset give the same modules, the
same refusals and the same records (X-1293, for review).

Modules of one package may import each other freely, including cyclically for type declarations. Value initialisation across modules is impossible because modules have no initialisation code: a module may contain only declarations and `const` bindings whose initialisers are compile-time constant expressions. Importing a module therefore never executes anything. A single file given to `check`, `test` or another command is read as a module too: a statement outside any function is `E-SYN-000` at that statement, so a file of statements alone is refused at its first, whatever the statements hold. Every command that reports the checker's facts about a file or rewrites it reads it through that one judgement and refuses what it refuses, with `check`'s records: `effects` and the toolchain's analysis commands, `fortis trace` and its views, a module of a package read in its package as `check` reads it, and `fortis fmt` in each of its modes, `--claims` and the language server's formatting included, which first writes the modifiers' canonical order (8.1), the one refusal it fixes, and judges the text it rewrites, the rest of its package read as `check` reads it. A lockfile's pins verify the build, not the text, and stop no reading: a digest that differs (`E-NAM-021`) or a lockfile that disagrees with the manifests (`E-NAM-020`) stops `check`, `run`, `build` and `test`, never `effects`, an analysis command or `fmt`, except that a compiler or standard-library digest of the lockfile's own compatibility set warns on `check`, `run` and `test` and stops only `build` and `lock --check` (4.1; X-1326); a lockfile whose text cannot be read stops every reading, as it stops `check` (X-1297, for review; D-2039). An analysis command that refuses writes its records to standard error and nothing to standard output, a read failure's record included (D-2040). `fortis view` shows a file's text as written, and the syntax tool judges the corpus. Only a Language Reference example is read as a function body (section 0), by the conformance tooling (X-1226, for review; D-1731). A package module gets the judgement a single file gets, however it is reached (a package check, a check of its file, `run`, `build`, the daemon or an editor): its grammar, then the operator families (5.6), the modifiers' order (8.1) and each interpolation hole (3.6), with the same records and corrections, and its test syntax judged even where the command leaves the tests out (X-1284, for review). Of the findings after the grammar, the one first in source order is the module's, so a misordered lambda inside a string's hole is reported before one on a later line; and a correction inside a string's hole is given only when the whole file holds it, so none breaks the hole's line (3.6) (X-1298, for review).

### 4.3 Imports

An `import` statement appears only at the top of a module, before any declaration. Every program depends on the
standard library, and the toolchain holds all of it: an import whose path is in the `fortis` package and names none of
its modules imports nothing, and is `E-NAM-001` (D-953, X-863). A missing module of another package is judged where the package set is resolved.

```fortis
// accept
import acme.billing.invoices                 // package acme.billing, module invoices; binds the alias `invoices`
import acme.billing.invoices as inv          // binds the alias `inv`
import acme.billing.invoices { Invoice, Line } // binds the named members directly
import fortis.text                           // binds `text`
```

An import path is a package name followed by a module path. The split is decided by the manifest: the longest prefix of the path that names the current package or one of its declared dependencies is the package, and the remainder is the module path; if no prefix matches, the import is an error naming the undeclared package. A package may declare a **root module** in its manifest (`root: data`), which an import of the bare package name denotes (`import fortis.data { Db }`); without one, an empty remainder is an error. Package names and the module paths of other packages a project depends on must not be prefixes of one another in a way that makes the split ambiguous; the toolchain rejects a dependency set in which they are (`E-NAM-010`). The core package `fortis` has the modules `prelude`, `text`, `collections`, `numeric`, `time`, `money` and `host`, and every kit package is named `fortis.<kit>` with a kit name that is not one of those module names. Until kits become declared packages with the registry (v1.4, X-1077), the kits that ship with the toolchain are modules of the standard package itself (`fortis.http.server`, `fortis.http.client`, `fortis.runtime`, `fortis.codec.json`, beside `fortis.config` and `fortis.security`): a package imports them with no manifest entry, exactly as a one-module program does, and an import of `fortis.` followed by a path that is neither a core module nor a kit's module, such as `fortis.http` or `fortis.http.servers`, is `E-NAM-001` (v0.3, X-911; D-1055). Only modules listed in the exporting package's `exports:` can be imported from another package. Inside a package, any module can be imported by its siblings.

A plain import binds the final path segment as a module alias; members are accessed as `alias.member`. A braced import binds the listed members directly and nothing else. A listed name may also name extension methods that the module exports: it brings every one of that name into scope, besides the module's top-level declaration of that name if it has one; a plain import brings none (9.9; X-1403). Importing the same name twice, or importing a name that collides with a local declaration, is an error. Imports are unused-checked: an unused import is a warning at the baseline lint level and an error at the strict lint level. Both checker commands report `E-NAM-007` at the import, once for each unused bound name, with the name and its module in the record. A use in a type, expression, contract, interpolation, annotation argument or declaration head entry counts only when it resolves to that binding; comments, literal text and an unrelated member of the same spelling do not. The error keys in an HTTP annotation's `failures:` map, the target of an aspect specialisation and the type named by an application head's `caller:` entry are such uses (D-1200); ordinary record labels are not. A bare variant read from its expected enum (9.7) uses the braced import that binds that enum (D-905). Refinement bounds in parameter, return, field, local binding and alias types are value uses of their resolved bindings, including for the test-only import restriction (D-868). The implicit prelude is not an explicit import. Strict linting changes this record to an error without changing its code (X-809; D-51.5).

A test-only module may import the exported names of ordinary modules and of test-only modules in
its own package. Ordinary visibility still applies: separate files have no access to private declarations
or members (`E-NAM-001` or `E-NAM-004`). Test-only modules cannot be imported from another package,
even if listed in `exports:`. White-box tests remain beside the implementation they test (X-816).

An ordinary `src/` module may import a test-only module of its own package, but may use that binding
only within a `test` or `property` declaration, including an attached `examples` body and lambdas written
there. Uses in signatures, constants, other bodies, contracts or aspects are `E-TYP-120` at the use,
naming the imported binding and module. An imported type or constant used in a pattern follows the same rule, including a range bound. A class destructuring pattern uses its resolved class; an enum variant
with the same spelling does not use an unrelated class import.
A test body's use counts for unused-import checking. The
import and the test declarations have no program-build dependency on the test-only module, even
when the test directory is absent. A bare-package import of a test-only root module follows the same
use restriction. Test-only
helpers retain ordinary function rules: this does not permit `expect` in a helper function (X-816,
integrator's reading for the owner's review).

The standard package is `fortis`. Its module `fortis.prelude` is imported implicitly into every module and provides the core types (`Int`, `String`, `List`, `Map`, `Outcome`, the optional operators, …), the built-in interfaces of section 6.10 and the failure kinds of its own operations (10.3), and nothing else. Every other standard module needs an import. The implicit prelude is a fallback: a module may declare a type, interface or error named `Bool`, `Int`, `String`, `Hashable`, `NumericOverflow` or any other prelude name, and an unqualified use then names that declaration. An explicit module alias (`import fortis.prelude`, then `prelude.Bool`) still names the prelude declaration. This differs from an explicit braced import, whose collision with a local declaration is rejected (X-640; D-592, D-591).

### 4.4 Visibility

There is one visibility modifier, `export`. A declaration without `export` is private to its module. An exported declaration is visible to every module that imports the module. Whether it is visible *outside the package* depends on the manifest: only modules listed in `exports:` are importable from other packages, so an `export` in an unlisted module reaches sibling modules only.

Fields, methods, associated functions and associated constants of a class or an enum are private unless marked `export` (X-1318). A use of a declaration or member that is not visible in the using scope is rejected at the use site (`E-NAM-004 not visible`). An extension method (9.9) is exported by its own `export`; an exported one names only exported types, its target included (`E-TYP-030`; X-1403). An exported signature may name only exported types: a non-exported class, enum, newtype or interface in an exported function, method, field or constant signature is rejected (`E-TYP-030`, the same code as for structural types in 6.9). An exported field is readable through any loan and writable through an `editable` loan. The generated constructor of a class (section 9.2) is available in a scope only if every field of the class is visible in that scope. Enum variants, interface members and mixin requirement declarations have no visibility of their own: they are visible wherever their enum, interface or mixin is. A mixin requirement does not export the class method that meets it (9.6, X-478); a method a mixin provides keeps its written visibility when contributed to the class.

**What a change does to the exported surface (v0.9; X-1291, X-1292, X-1307, for review).** `fortis diff` (PROG-PRD-03) judges each change to a package's exported surface: which of its modules its `exports:` lists (4.1), every declaration a module exports, and every member of an exported type, private members included, because a user's code can meet their names. The surface of a declaration is its head (a parameter's default, a field's initialiser and the aspects applied to it included, since removing `@ignorable` makes a dropped result `E-TYP-140`), its modifiers and named contracts, the ranges of its positions, its failures, effects and authorities, and, for a type, its members: methods (those a mixin contributes included), fields, associated constants, conversions and its cleanup, or an interface's required members. A mixin and an aspect are compared whole, since their bodies run as their users' code. A change is **compatible** only when it is one of these, none of which any use of the old version can observe:

1. a declaration added at a module's top level and exported, or a declaration or member made exported, or a module added to `exports:` (an import names what it binds, 4.3); an exported extension method (9.9) is such a declaration, compared as a method, so one added is compatible and one removed, renamed or given another target is breaking (X-1403);
2. for a function, or a method of a class or an enum: an effect or an authority its body uses removed, or a failure that can leave it (a `fails` bound written where there was none removes the open rest a caller in another module saw, 8.4; a binding whose type is inferred and that is written later keeps the open rest, as mutable data keeps no failure provenance, so `let mut b = bounded` followed by `b = move g` stays accepted); a default given to a parameter that had none;
3. for an instance method, which no caller can take as a value (only a named or an associated function is one, 8.1): a parameter's range widened; its result's range narrowed; `pure` or `noalloc` written where it was not, itself or through a named contract (11.2, 11.5);
4. a default given to a field that had none;
5. an authority a type reaches removed (11.6).
6. `derive Arithmetic` written on a newtype (6.9; X-1404), which gives it operators and takes nothing away; removing it is breaking.

Every other change to the surface is **breaking**. Among them: `try`, `async` or `recovers` written or removed, since each changes the call (`or fail`, `await`); a coercion written on a parameter, removed from one or named anew (8.5), since the same argument then gives the body another value, while the call reads as before (D-3002); a written `fails` bound removed, since a function value's bound then no longer holds (`E-TYP-040`); a parameter's range widened on a function or an associated function, since a function value's parameter must match its type's (`E-TYP-040`); a result's range narrowed on a function or an associated function, since a function value's type carries its result's range (8.4), so `let mut f = small` followed by `f = move wide` for a `wide` with the old, wider range is then `E-TYP-040` (X-1273, for review; D-2031); `pure` or `noalloc` written on a function or an associated function, itself or through a named contract, since a function value's type carries its modifiers, so `let mut f = plain` followed by `f = move g` for a `g` without them is then `E-TYP-040` (X-1307); any change to an interface's member, since its implementors must follow (`E-TYP-080`); a default removed or changed; and a member added to an exported type whatever its visibility or default, since an implementor lacks it, a destructure names every field (`E-TYP-050`), a class with a cleanup cannot be destructured, and a user's `implement` block may already declare its name (`E-TYP-070`), as an extension method of that name may, in any package (`E-TYP-070`, 9.9). A change to a declaration exported in neither version, other than such a member, and a change to a module's architecture facts (4.7 constrains the package's own modules only) is neither (`none`). A module of a package is its path there, so comparing two of its files gives what comparing the two packages gives for it: its layer, and its package's identity without the version.

### 4.5 Names and resolution

Each module has one namespace containing its declarations, imported aliases and imported members. A name resolves to the innermost enclosing block that declares it, then to the module namespace. Qualified names have the forms `module.member`, `Type.associated`, `Enum.Variant` and `value.field` or `value.method(...)`, where `value.method(...)` names a member of the value's type or an extension method in scope (9.9). There is no `::`. A type is not a value: a type name in an expression is a constructor call, the qualifier of an associated member or a variant, or a variant the expected enum type names (9.7); anything else is `E-TYP-040`. `Void` alone is also its one value. It has no constructor: `Void()` is `E-TYP-040`; use a block lambda `fn(n) { }` or a function returning nothing when a callback returns `Void` (X-675, D-420).

Shadowing a visible binding with a `let` is an error (`E-NAM-003`). Fields are always accessed through a receiver (`self.lines`, `invoice.lines`); a bare field name is not in scope inside a method.

### 4.6 Entry point

An application package names an entry module in `project.yaml` (`entry: app`). That module must declare a function named `main` with one of these heads, where `…` is the parameter list described below:

```fortis
// illustrative
func main(…)
try func main(…)
async func main(…)
async try func main(…)
```

`main` returns nothing: its result type is `Void`, written or left out (8.1, X-345). Each form may also carry `recovers`, which a `main` whose summary has that effect writes like any function (8.1, 11.2; X-155): it is transitive, so without it no program could recover a failure anywhere `main` reaches, and it changes nothing a caller relies on, since `main` has none. An `async` entry runs on the core cooperative executor as the root task; its completion ends the process. `export` may be written before any form and is implied when it is not: the entry module's `main` is the entry whether or not it is exported (X-345).

**Parameters, supplied by type.** The runtime supplies each parameter of the entry `main` by its type, so the parameters say what the program needs and nothing else (X-345). A parameter is `name: T` with no mode, default or `...`, in any order and under any name, where `T` is either `List[String]` (the prelude's), which receives the command-line arguments (under `fortis run` and the development VM, the words after the program that the toolchain does not read as its own options, one `--` removed, so an argument that looks like an option reaches `main` untouched; D-924), or one of the ten capability types of 11.6, imported from `fortis.host`, which receives that capability. Each type appears at most once, and a `main` that needs nothing takes no parameters. A parameter of any other type is rejected (`E-NAM-005`), as is a second parameter of a type already taken (`E-NAM-006`). `main` owns its capability parameters, as it owns a value it created: it lends them to the functions it calls, and it may move one, for example into a `Shared` (`Shared.create(move console)`, 7.8). The command-line arguments are lent to `main`, as before.

```fortis
// accept
import fortis.host { Console, FileSystem, Path }
try func main(console: Console, files: FileSystem) Void {
  let path = Path.parse("greeting.txt") or fail
  files.writeAll(path, "hello from main") or fail
  console.print(files.readText(path) or fail)
}
```

The v0.0.1 form, `export func main(args: List[String]) Void` with `Host.capabilities()` called in the body, stays accepted: `args` is one parameter of that list, and a `main` that takes no capability parameter may still create its capabilities with one direct call of `Host.capabilities()` (11.6). A `main` that takes a capability parameter has had its capabilities created by the runtime, so it may not call `Host.capabilities()` (`E-EFF-010`). The formatter rewrites the v0.0.1 form to this one wherever the rewrite keeps the program's meaning: the capabilities the body reaches through `caps.console` and its siblings, or through a `Capabilities(...)` destructuring, become parameters named after their fields or bindings, `args` is dropped when nothing reads it, and the `export` is dropped.

The **entry `main`** is that function: the `main` of the manifest's entry module, or of a single-file program. It obtains I/O authority through its capability parameters, or by calling `Host.capabilities()` from `fortis.host` exactly once, directly in its own body (section 11.6; the capability types and `Host.capabilities()` are part of the core runtime inventory, section 15). Only the root program's entry `main` receives capabilities (X-271): a function named `main` anywhere else is an ordinary function, and every other function receives a capability as an ordinary parameter. Only the runtime calls the entry `main`, once: Fortis code never refers to it (`E-EFF-010`). If a `try main` fails, the runtime prints exactly one report of the failure to standard error and exits with status 1. That report, like every record written by `report`, is a structured failure record (code, payload, receipt) rendered as text on a terminal and as one JSON line otherwise (Delivery Programme 7.4). There is no `or die` operator.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-04-01 | Module identity MUST be derived from the file path; modules MUST contain only declarations and constant bindings. | Module with statement at top level rejected. |
| LANG-04-02 | Importing a module MUST NOT execute any code. (old MOD-001) | Module initialisation tests. |
| LANG-04-03 | Only modules listed in the exporting package's `exports:` MAY be imported across packages. | Cross-package negative tests. |
| LANG-04-04 | Different versions of one package, and different modules, MUST have distinct nominal types. | Diamond-dependency corpus; same-name types of two modules. |
| LANG-04-05 | Shadowing a visible binding MUST be rejected. | Nested block corpus. |
| LANG-04-06 | The entry point MUST be the `main` of the manifest's entry module, exported or not, with a head from 4.6 (the four forms, each optionally `recovers`); each of its parameters MUST be `List[String]` or a capability type, each type at most once (`E-NAM-005`, `E-NAM-006`), and the runtime MUST supply each by its type. | Missing/wrong entry fixtures; a `recovers` entry; capability-parameter fixtures (unknown, duplicate, moved into `Shared`) executed on every backend. |
| LANG-04-08 | A name MUST resolve to a declaration in its scope as in 4.5; an undeclared or ambiguous name MUST be rejected (`E-NAM-001`). (X-1215, for review) | Name-resolution and member-access negative fixtures. |
| LANG-04-09 | A declaration or member MUST be visible at its use as in 4.4 (`E-NAM-004`); an exported signature MUST name only exported types and MUST exclude tuples, records and variant maps except where 6.9 permits them (`E-TYP-030`). (X-1215, for review) | Private-member and exported-signature negative fixtures. |
| LANG-04-10 | A package's manifest MUST be what 4.1 states: a readable UTF-8 `project.yaml` of `fortis.project/v1`'s keys, each written once and in its shape, `name` and `version` among them, with each section's keys written once, and no control character or line separator; its package tree MUST have UTF-8 names and readable entries. Any other is refused at load, before checking, as `E-NAM-001` at the manifest, at the line of a repeated or mis-shaped key, of a refused character, or of the feature or lint key a refusal concerns (`E-LIM-003` past the quota). (D-1762, X-1229, X-1298, for review) | Manifest refusal fixtures and the shared load table, on both checkers. |

### 4.7 Checked architecture

A package may opt into checked architecture (X-1078, X-1079). Without an `architecture:` block,
checking is unchanged. The hexagonal preset has three layers and the entry module as its root:

```yaml
architecture:
  style: hexagonal
  domain: [shop.domain]
  application: [shop.application]
  adapters: [shop.adapters]
```

Each list contains fully qualified module-name prefixes. A prefix covers the named module and all
modules below it, including modules of a dependency package. Test-only modules (4.2) sit outside the
layers. Ordinary source modules, including `src/tests.ft`, keep their ordinary module identity.

A domain module imports no application, adapter or root module; an application module imports no
adapter or root module (`E-ARC-001`). Domain and application modules import no platform kit
(`E-ARC-002`). A platform kit is a standard module outside `fortis.collections`, `fortis.config`,
`fortis.host`, `fortis.money`, `fortis.numeric`, `fortis.prelude`, `fortis.security`, `fortis.text` and
`fortis.time` and their submodules. Reach the database through a port, such as an interface the domain
declares, and implement it in an adapter.

A module with no assigned layer that a domain or application module imports, directly or through
other unassigned modules, obeys those same two import rules for the importing layer. Traversal stops
at a module with an assigned layer; that module obeys its own layer's rules (X-1096, for review).
Assignments belong to the architecture block being checked. A dependency's own block assigns no
layer in that check, so traversal continues through it unless this block assigns it (X-1113, for review).

No declaration in a domain or application module takes, holds, returns or captures authority
(`E-ARC-003`). Authority is a type implementing `Authority` (11.6), including capabilities and the
authorities kits mint (`Database`, `Db`, `Tx`, `RequestContext`). It counts at every depth of a type,
including type arguments, fields, results, locals and closure captures. An interface requiring
`Authority`, directly or through other interfaces, counts as authority too,
including in a `dynamic` type or a type parameter's `where` bounds (X-1098, for review).
Properties are not exempt. An `examples` block is a container (14): its `test` declarations are exempt
and its `property` declarations are checked (X-1097, for review).
A `test` declaration is exempt; its module's imports still obey the first two rules. Put a test that needs
another layer in `tests/`.
Shared types belong in the domain. A generic declaration in an inner layer remains authority-free at
each use: concrete type arguments, including those passed through generic forwarding functions, obey
the same rule (X-1087, for review). Move authority access into an adapter that implements a port.

An unknown style or key, a malformed layer list, a prefix matching no module, a module in two layers,
a source module of this package in no layer other than the entry, or the entry inside a layer is
`E-ARC-004`. Layer membership is checked against the resolved package graph; dependency modules not
named by a layer need not be assigned one (X-1085, for review). Each record names the module, layer,
import or declaration, and rule, and explains the correction. Root-only wiring and complete port
bindings are not checked by this preset until full dependency injection arrives (X-1079).

`fortis view --architecture [DIR]` checks the package and prints its name and style, each layer's
modules, domain and application interfaces with the adapter classes implementing them, adapter
authority types, and the root. It refuses a package with no architecture block. Modules and declarations
are ordered by name; the view shows explicit implementations rather than inferring runtime bindings
from calls in `main` (X-1085, for review).

The authority list contains only named types implementing or requiring `Authority`, found through
wrappers, fields, inferred locals and loans; it does not list the wrappers or loan descriptions
(X-1099, for review). A repeated `architecture` section or key, including in an inline block, is
refused as a duplicate manifest setting (`E-NAM-001`, X-1099, for review). An inline block is scanned
with balanced brackets and braces, respecting quoted text and trailing comments. An unmatched closing
or missing closing delimiter makes it malformed (`E-ARC-004`); duplicate keys are reported only after
a well-formed scan. Remove outer quotes from the architecture value before that scan. Layer lists
use the same balanced, quote-aware scan: a quoted item is one prefix, including any comma within it.
Quoted keys name the same keys as their unquoted forms, in both indented and inline blocks and
when detecting duplicates (X-1112, for review; D-1548).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-04-07 | An opted-in package MUST satisfy its hexagonal architecture: inward imports, kits at the edge and no authority inside; the block MUST assign its source modules unambiguously. | Checked architecture package fixtures and view golden. |

### 4.8 Editions and stability

An **edition** is a version of the language's rules. Incompatible changes to the language come only in a new
edition, after Rust's (PROG-PRD-23). Fortis 1.0 fixes edition 1. A package states its edition in its manifest,
`edition: 1`. The key is optional, and a manifest without it is edition 1, so every v0.x package is an edition 1
package (X-1244).

```yaml
schema: fortis.project/v1
name: acme.billing
version: 1.4.0
edition: 1            # may be left out
exports: [invoices, money]
dependencies:
  fortis: "1.0"
```

The value is the decimal number of an edition this toolchain knows, written without a sign, a leading zero or a
fraction; it may be quoted, like every manifest value, and a comment may follow it (4.1). Any other value, including
an edition later than this toolchain knows, refuses the package before checking with `E-NAM-001` at the manifest's
`edition` line. The record's message quotes the value as written (`edition: [1]`), names the editions the toolchain
knows and the correction (state one of them, or leave the key out), and its `candidates` list them (X-1244; D-2084).
An `edition` key stated twice is a key written twice (4.1), refused at its second line, and its record names the
known editions and the correction in the same way (X-1328, for review). A form an edition retires is refused at the
form, with a correction that rewrites it: the test edition's `export` on the entry `main` is removed with the blanks
after it.

Each module is checked under its own package's edition. A package therefore builds with dependencies of other
editions, and a form that a later edition retires stays accepted in the modules of a package that states an
earlier one. An edition only refuses forms, each with a diagnostic and a correction. It never disables a check
(PROG-FND-04) and never changes what an accepted program means, so the backends do not read it. Edition 1 retires
nothing. The mechanism is tested with an edition that exists only in the toolchain's tests (X-1245): no release toolchain
knows it, whatever its environment or arguments (X-1328, for review; D-2117).

`fortis migrate [DIR] [--check] [--backends LIST]` (and `fortisc migrate`) moves a package to the next edition
mechanically: a package that states no edition to edition 1, and a package at edition N to edition N + 1 when the
toolchain knows it. At the latest edition it reports that there is nothing to do. It works on copies of the package
and of the dependency directories it resolves. It checks the copy and runs its tests on each backend of LIST
(`interpreter`, `vm` and `native`; `fortis` uses the interpreter and `fortisc` the VM unless LIST names others),
and builds an application natively when LIST names `native`. It then applies `fortis fmt` to the package's
`src/` and `tests/` modules (the release migrations of 1.1 and the canonical layout) and states the new edition in
the manifest, and checks and runs the result the same way. A package with a lockfile keeps its package pins, which
must hold, and its copies are locked to the toolchain in use, so the migrated package's lockfile names it (4.1;
X-1326). It writes the rewritten files only when the check passes and every test passes, before and after, and
every backend gives the same test results both times; otherwise it writes nothing and says why. Dependencies are
never rewritten: each keeps its own edition. `--check` lists the edits, writes nothing, and exits with status 1 if
there are any. The exit status is 0 when the package was migrated or there was nothing to do, 1 when the command
refused, and 2 for an invalid invocation, a `--format` value other than `json` or `text` included (X-1246).

It changes only files the package alone holds, all or nothing. Each file it writes, a module, the manifest or the
lockfile, is a regular file reached from the package's directory through no symbolic link, outside every dependency's
directory, with one name (a hard link is refused) and not a file of any dependency, and the user may write it; a
dependency directory it cannot resolve is refused, never left out. Every one is judged before anything is written.
Each replacement is then written completely to a new file beside its original, with the original's mode and owner,
and only when every replacement is written is each renamed over its original, so a failure before the renames, a
full disk included, leaves every original as it was and writes nothing. A rename that fails after others have been
done says exactly which files changed and which did not (X-1336, for review; D-2146 to D-2150). Its copies hold the
files the package's digest reads (4.1), as new files of the user, in a working directory it creates with an
unpredictable name, never one that exists. Each run it makes has a deadline, and runs in a process group of its
own that the deadline ends whole; a group it cannot stop is named in the refusal. An operating-system error is a
refusal that names it, and the two toolchains print the same lines (X-1327, for review; D-2112 to D-2116). With
`--format json` each line is a record, `migrate-plan`, `migrate-run`, `migrate-edit` or `migrate-result`, whose
`message` is the line's text; without it the lines are text (X-1338, for review; D-2153).

**Stability.** A package that states edition 1 and checks with Fortis 1.0 keeps checking, and keeps computing the
same results on the interpreter, the VM and native code, with every later 1.x toolchain. There are four
exceptions. A soundness fix may refuse a program the Language Reference always rejected, with a diagnostic and a
correction. A method that a later 1.x toolchain adds to a core type refuses an extension method of that name (9.9),
with a correction that renames it, and each release lists the core members it adds. What the Language Reference
leaves unspecified may change: the timing of interleavings (12.7),
performance and the wording of messages. Anything marked as a preview may change. Incompatible changes come only
in a new edition, which `fortis migrate` reaches mechanically, and every 1.x and 2.x toolchain builds edition 1
packages together with packages of later editions. Diagnostic codes, the record schemas and `fortis.project/v1`
keep their meaning: fields may be added, never removed or changed. The core modules (15) only grow within 1.x.
Kits (`fortis.http`, `fortis.data`, `fortis.security` and the rest) follow semantic versioning within published
compatibility sets (Platform Specification 1.3) (X-1247; the second exception: X-1403, the owner's
decision of 9 December).

**Failure sets.** A failure kind is a name of the module that declares it, so it is added and never renamed, and its code never
changes (10.3). A core operation's failure set may narrow, never widen: a `fails` bound written where there was none
closes it, a compatible change (4.4), which the stability check allows (X-1401). It narrows only to the
kinds the operation raises on every backend, so a program written against the wider set keeps its verdict and its
results. A catch-all arm over the narrowed set stays accepted (10.5). An `is` arm, an
`expect … fails` or a `failures:` key naming a kind the set no longer lists stays accepted, with no diagnostic, and
never matches, as it never matched before, since the operation never raised that kind. A `fails` bound of the
program's that lists it is a larger list, which 8.1 permits. A binding whose type was inferred from the operation and
that is written later keeps the open rest (4.4), so it still takes a function value of the wider set.

**Soundness fixes in 1.1.** Under the first exception, Fortis 1.1 refuses these programs, each with its record: a
program's declaration taken for the library's by its module's spelling (4.1; D-3020); a package named in the standard
library's namespace (4.1; D-3021); a constant that calls a program's own `of`, or a `default()` written by hand (5.1;
D-3023); a constant whose derived `default()` runs one written by hand, or whose string's hole calls a function (5.1;
D-3022), or is no constant expression or shows a value through a `display` written by hand (5.1; D-3111); a read of a
place after `match (move p)` or `if let present(x) = (move p)`, whose parentheses keep the move (5.6; D-2814); a
variadic parameter outside the standard library (6.2; D-3027); an integer of a tuple or record literal read as the
literal's exact value, inside an optional too (6.3; D-2570, D-3052); `Int`'s checked operations on arguments whose
type `Int` does not contain, `Int.add(a, b)` on `UInt64` values, and a positional argument after a named one, which
the backends bound apart (6.4; D-2516); a hand-written `Encodable` or `Decodable` over a field that is not encodable
(6.10; D-3025); a derived or hand-written codec over a type argument that is not encodable, a generic body's codec
use without its bound, and a derived `Displayable` over a field that is not displayable (6.10; D-3066); `==`, `<` or
a written `equals`, `hash` or `compare` on a type that does not implement the interface at its instantiation, a tuple
or a record included (6.10; D-2982, D-2983, D-3063); a written `equals`, `compare`, `hash`, `display` or `encode`
given another argument than its interface's one, under another label, of another type or without its marker (6.10;
D-3101); `copy` of a value that is not copyable, a generic class's field judged at its type arguments and a handle
without fields such as `File`, a kit value that owns a running server such as `TestIssuer`, an `Authenticator`, whose
signature now names the closure it holds to identify a caller, which no backend copies, and a `Secret[T]` whose `T`
is not copyable (6.11; D-2556, D-2984, D-3078, D-3113, D-3115); `List.at` on an element that is not copyable (6.11;
D-2980); a refined integer where an integer type whose range does not contain its interval is expected, alone or
inside an optional, a tuple, a record, a list or an outcome, `Int<0..1000>` as a `UInt8` (6.13; D-2960); a list's
element bound, returned or passed on without a marker (7.2; D-2369); a read of a place that a path out of a loop
moved, and a move at the top of a loop that a `continue` returns to without assigning the place again (7.4; D-3072,
D-3073); a tuple, record or outcome result holding views without `from` (7.7; D-2978); a let-bound aggregate of views
returned under `from` (7.6; D-2979); a view assigned to a `mut` binding that outlives the view's owner, or returned
as a loan of another (7.7; D-3070), on any path that gave it one, after a branch that gave it a view, or through a
view drawn from it (7.3, 7.7; D-3100); the construction of the library's factory-only classes, `Sqlite()`,
`Client()`, `Response(…)` or `Shared[Int]()`, and a spread that would copy another module's private fields (9.2;
D-1182, D-2330, D-2961, D-3114); an error payload that holds a secret, a library class's private field such as
`SmtpLogin`'s password included (10.3; D-3067, D-3112); a `pure` lambda that calls `TestIssuer.rotate`, and a
`noalloc` function that calls a library operation that allocates, such as `Claims.text`, `Money.add` or `List.sumOf`,
or a kit's, such as `Postgres.open`, `Tls.load`, `Logger.info`, `Queue.enqueue` or `Tokens.checkKey`, where the
library's effect facts left `alloc` out, and an `async` function that calls a kit operation that blocks the thread,
such as `Postgres.open` or `Tls.load`, where they left `block` out (11.1; D-2872, D-2880, D-3140); a function that
starts or ends a `Session` with no authority in its signature, such as the request's context it is reached through
(11.6; D-3140); an aspect written above a declaration that is not a function or a method (11.8; D-3028); a member of
`fortis.security.testing` taken as a function value outside test code, as its call is refused (14; D-3077); a
`noalloc` function that calls `Shared.create` or `Mutex.create` (C.2; D-3010); a `model` taken as an endpoint's
request parameter, or anywhere inside its type (Platform 4.1; D-2326, D-3001); an endpoint parameter of a capability
type, or of a `Database`, `Db` or `Tx` (Platform 4.1; D-2332); and a route group read or built as a value outside a
constant, which exists only when the program is compiled (Platform 4.1; D-3116). Each is a program the Language
Reference or the Platform Specification always rejected, or one that a backend could not run as written: a value held
outside its type, a caller's value changed through a read loan, one failure with two dispositions, or a refused
build. So refusing it changes what an earlier toolchain accepted only where that acceptance was unsound.

A package's lockfile does not break the promise: one written by any toolchain of compatibility set 1.x, a v0.x
toolchain of set 1.0 included, keeps checking, running and testing, with a warning at its toolchain pins, and
`fortis lock` or `fortis migrate` pins the toolchain in use (4.1; X-1326).

Each promise is kept by a check that exists. The conformance corpus is the compatibility suite: every program it
accepts keeps its verdict and its output on every backend. `fortis diff OLD NEW` judges a change to a package's
exported surface (4.4), and a removal or a change a caller can observe is a `breaking` record. The release keeps a
baseline of what it promises (`conformance/stability/`), and the gate's stability check refuses any removal or
change of it and allows additions: the exported surface of each core module and each kit's signature module (each
declaration and every member of an exported type, its constants and conversions included, each with its complete
signature and its visibility, as 4.4 defines the surface, read the same in every environment), every diagnostic code
with its class and the rules it names, the paths, types, constants, patterns, formats, bounds and required fields of
every record schema in `reference/schemas/` and `fortis.project/v1`'s keys, and the verdict and expected output of
every corpus program and package. A kit's surface may break only with a new major version, a strictly greater
integer, within the published compatibility sets that `library/fortis/compatibility.yaml` names; a kit's version
removed or lowered is itself a change (X-1341, for review). A declaration whose failure set narrows, by a `fails`
bound written where there was none or by naming fewer failures, with nothing else about it changed, is 4.4's
compatible change 2, which the check allows with no listing; a bound removed, changed or widened, and a set that
widens, are changes (X-1401). A change one of the three exceptions allows is listed
with its register row. Once the release is tagged its baseline is frozen. The schema checks hold every record to
`reference/schemas/`. `fortis check --api-baseline OLD` reports only the effect claims an exported function gives
up (11.3), not the rest of its interface (X-1329).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-04-11 | A manifest MAY state its edition, and a manifest without one is edition 1; an edition this toolchain does not know MUST be refused before checking (`E-NAM-001`); each module MUST be checked under its own package's edition. | Edition package fixtures on every backend; a test-only second edition in both checkers' tests; the migration of a package before and after on every backend. |

## 5. Statements and expressions

### 5.1 Blocks and bindings

A block is `{` statements `}`. A block introduces a scope. A `give null` produces the optional null value, just as an expression arm containing `null` does; it is distinct from reaching the end without a given value (v0.3.1, D-1215). Leaving a block by any route (falling off the end, `return`, `fail`, `break`, `continue`, `give`) first ends every loan whose holding binding was declared in the block (section 7.3), then runs the block's registered `defer`s in reverse order of registration, then drops the block's owned locals in reverse order of initialisation.

`let name = expression` declares an immutable binding; `let mut name = expression` declares a mutable one. `let Pattern = expression` destructures an owned class, tuple or record (X-783): a fresh result needs no marker, while an existing ownership-bearing place still needs `move` or `copy` (7.5). The old `let Pattern = move place` remains accepted. It destructures a class, tuple or record (section 9.8) into new bindings, so its pattern matches every value of the place's type: a pattern that can fail to match, a variant, a literal, `null`, `present(…)`, `success(…)`, `failure(…)` or `is …`, at any depth, is `E-MAT-004`, and `match` handles the other cases (D-243); for an optional, `if let present(x) = e` does (5.2). The binding is visible from the next statement to the end of the enclosing block. A `let` without an initialiser is not permitted. The type is inferred from the initialiser; `let name: Type = expression` states it explicitly and is required when the initialiser is a literal that should take a refined or wider type.

An inner `{ … }` block is itself a statement; its only purpose is to end loans and drop locals early (section 7.3).

`name = expression` is assignment. It is well-formed only when `name` is a visible `let mut` binding, or a field path whose root is a `let mut` binding, an `editable` parameter or an `editable` loan. Assigning to an immutable binding, a parameter or an unknown name is an error. Assignment is a statement, not an expression, and does not chain.

```fortis
// reject: E-NAM-001, E-NAM-002 (at the marked lines)
let a = 1
let mut b = a          // trivial copy, no marker
b = b + 1              // proof: a is 1, b is 2, no overflow
// reject: E-NAM-001 — `c` is not declared
c = 3
// reject: E-NAM-002 — `a` is immutable
a = 2
```

`const name = expression` declares a module-level constant whose initialiser is a **constant expression**: a literal, a `const`, arithmetic over those, an enum value, a record or variant-map literal of constant expressions, the name of a function or declaration, a call to one of the `of` constructors (`List.of`, `Routes.of` and the other `Type.of(…)` constructors the `fortis` package marks as constant-foldable) with constant arguments, a list literal of constant expressions (`[2, 3, 5]`, which is `List.of(2, 3, 5)`; 6.2), a map literal of constant expressions (`["GBP": 2, "JPY": 0]`, which is `Map.of(("GBP", 2), ("JPY", 0))`; 6.2, X-1415, for review), a tuple of constant expressions (`(1, 2)`; X-1415), or `Type.default()` of a type whose `Default` is derived. A program's own `Type.of`, and a `default()` a program writes by hand, run the program's code, so a constant, a field default or a parameter default that calls one is `E-TYP-040`, whatever the program's package is called (D-3023). So is a derived `default()` that would run one for a field written without an initialiser, at any depth (D-3022). A `${…}` hole of a constant's string, or of a field's or a parameter's default, is evaluated where the string is built, so it is a constant expression itself, read on its syntax tree as any other is: a call of a function, a method or a function value in it, a program's `of` and a field of a constant are `E-TYP-040`, and the library's `List[Int].of(1)` is not; and the value it shows has the library's display or a derived one at any depth (through fields, payloads, newtypes, optionals and containers), never a `display` a program writes by hand, which is `E-TYP-040` too (D-3022, D-3111). Constants are built once at load with no code of the program running; they are not captures and need no marker. A constant is built from the constants its initialiser names (`name`, `module.name`, a class's or an enum's `Type.name`) and from the field defaults a constructor or a derived `default()` it calls evaluates, so one whose initialiser reaches back to it, directly or through others in any module, has no value and is `E-TYP-040` at each constant on the cycle, naming it (`const a: Int = b` with `const b: Int = a`). A field of a constant (`origin.x`) is none of these forms, and is `E-TYP-040` too (X-1317, for review). A constant also reaches what the `${…}` holes of its strings read (`const a: String = "${b}"`), and a derived `default()` it calls evaluates each field's written default and, for a field written without one, its type's own derived `default()`, so `const root: A = A.default()` with `class A derive Default { b: B }` and `class B derive Default { back: A? = root }` is built from itself (X-1335, for review). Each read of a constant gives its own value, built as at load: a constant is a place no code changes (7.2), so `copy h` copies and a later read is unchanged by whatever a copy undergoes (X-1333, for review).

### 5.2 Conditionals

```fortis
// illustrative
if condition {
  …
} else if condition {
  …
} else {
  …
}
```

The condition is a `Bool` expression; nothing else is accepted (`E-TYP-010`). `if` is a statement. It is also an expression when it has an `else` and every branch block ends with `give value`; the branch types must unify to one type.

```fortis
// accept
let label = if count == 0 { give "none" } else { give "some" }
```

Refinement facts established by the condition apply inside the branch (section 6.3). The `else` branch sees the negation.

**Testing an optional and binding its value (`if let`; X-1414).** `if let present(x) = e { … } else { … }` tests the optional `e` and, when it is present, binds its value to `x` for the first block. It means exactly `match e { present(x) => { … } null => { … } }` (9.8), and without an `else` exactly that match with `null => {}`; an `else if …` is the `null` arm's block holding that `if`, so `else if let` chains. So `e` is evaluated once, before either block; `present` removes one optional layer (6.8); and `x` takes the match's ownership: when `e` is a place, the place is lent for the statement and `x` is a read loan of its value; `move p` consumes the place on both paths and `x` owns the value; a fresh value, a call's result or a `copy p`, is owned by `x`; and a loan that `e` holds (`xs.get(i)` lends from `xs`) ends with the statement. The `else` block binds nothing and may use or write the place, which lends nothing when it is absent. An owned linear value bound to `x` is consumed on every path through the first block (`E-OBL-001`), as a match arm's binding is, and the absent case holds nothing to consume (10.7). The pattern is `present(name)`: any other (`if let x = e`, `present(_)`, `null`, a variant, `success(…)`, `failure(…)`, `is …`, a literal, a range, a tuple, a record, or a pattern inside `present(…)`) is `E-MAT-006`, because a variant, an outcome and a failure are matched with `match`, whose arms name every case (9.8, 10.2); its correction writes `present(x)` for `if let x = e`, and `e != null` for `present(_)`. A scrutinee that is not optional is `E-TYP-040`, the match's only record. There is no guard and no `&&` chain: test a condition inside the block. `if let` is an expression where `if` is one: with an `else`, and every block ending in `give`. It narrows no place: the null test narrows a place (6.8) and is the shorter form when the optional already is one (`if slot != null { … }`). A record of the match lies on the text written: the match on the `if`, its `null` arm on the `else`, or on the `if` when there is none, and a message that would quote `match p` quotes `if let present(x) = p`. An `if let` tests an optional and handles no failure, so in a `test` or `property` body a fallible call as `e` takes the implied `or fail` (14) as an `if` condition's does (D-2818, for review); a parenthesised `(move p)` or `(copy p)` is `move p` or `copy p` (5.6; D-2814, D-2815).

```fortis
// accept
func greeting(names: Map[String, String], id: String) String {
  if let present(name) = names.get(id) {
    return "hello ${name}"
  } else if let present(guest) = names.get("guest") {
    return "hello ${guest}, our guest"
  }
  return "hello"
}
```

### 5.3 Loops

```fortis
// illustrative
while condition { … }
for item in iterable { … }
for i in start..<end { … }      // also start..end (inclusive)
loop { … }
```

`while` evaluates its `Bool` condition before each iteration. `for item in iterable` requires the iterable's type to implement `Iterable[T, I]` for some cursor `I`; `item` is bound once per iteration, immutably. Iterating a collection place by name (`for line in self.lines`) takes a read loan of the place for the duration of the loop and binds `item` as a read loan of each element; iterating a `move` of the place consumes it through `Consumable` and binds owned elements. `for i in a..<b` iterates integers; when `a` and `b` are constants or interval-tracked places, `i` has the refined type `Int<a..<b>` (section 6.3). The index binding is immutable and may not be assigned. A collection lent to a read parameter remains borrowed during iteration even when the caller supplied a temporary; the callee does not drain it or take ownership of its elements (X-794).

`loop` repeats until `break`. `break` and `continue` apply to the innermost loop unless given a label: `outer: for … { … break outer }`. Labels are lowercase identifiers followed by `:` before `while`, `for` or `loop`. `break` carries no value in v1.

**`while let` (X-1414).** `while let present(x) = e { … }` means exactly `loop { match e { present(x) => { … } null => { break } } }`, its label moved to the `loop`: `e` is evaluated before each iteration, and the loop ends the first time it is absent. `break`, `continue` and labels are those of `while`. A `move p` scrutinee moves `p` on every evaluation, so the body must give `p` a value again on every path back (`E-OWN-020`, 7.4). The pattern and the scrutinee follow `if let` (5.2). A `while let` loop is not a consuming loop: no hidden cursor holds a remainder, so the rules below for consuming loops do not apply to it.

```fortis
// accept
func drain(queue: editable List[Int]) Int {
  let mut total = 0
  while let present(n) = queue.pop() {
    total = Int.wrappingAdd(total, n)
  }
  return total
}
```

`break`, `continue`, `return` and `fail` leave every block between the statement and the target; each block is exited in order, innermost first, with the exit sequence of 5.1.

A consuming loop with a linear element type transfers an obligation to its item binding on every iteration, including when the element type is a bounded `T: linear`. Every path to the end of the body or to `continue` must consume that item (`E-OBL-001`, naming the item); `_` cannot discard it. The hidden consuming cursor also owns the unvisited remainder. There is no operation in v0.1 that hands that remainder out of a `for` loop: an exit crossing the loop (`break`, `return`, or a `give` or `recover` targeting an enclosing expression) is `E-OBL-001`, even after consuming the current item. An unwind or cancellation point (`fail`, `or fail`, `await`, or `checkpoint`) is `E-OBL-005` while this remainder is live; the hidden cursor has no `Abandonable` exemption. A `continue` of this loop retains its remainder, but a labelled exit crossing an inner consuming loop must also respect that inner loop's remainder. These rules apply equally to standard collections, their forwarded representations and user `Consumable` implementations (X-620). A `ListView` only lends elements and is not `Consumable`, even when the view itself is moved. The calls to a user implementation's `consume` and `next` contribute their ordinary call effects (11.3). A user consuming cursor whose type is linear is rejected (`E-OBL-003`): `next()` returning `null` does not consume that cursor or prove that its owned fields are empty, and `Consumer` has no consuming terminal operation. Transfer a bounded class's contents into a standard collection and loop over that collection instead (X-622).

The `Iterable` and `Iterator` interfaces are:

```fortis
// accept
interface Iterable[T, I] where I implements Iterator[T] {
  pure func iterate(self) I from self               // I is a standard cursor: an owned value that stores a read loan of self
}
interface Iterator[T] {
  pure func next(editable self) (alias T from self)?   // a read loan of the next element, drawn from the cursor's stored loan
}
interface Consumable[T, I] where I implements Consumer[T] {
  func consume(owned self) I                        // an owned cursor that owns the collection
}
interface Consumer[T] {
  func next(editable self) T?                       // the next element, owned
}
```

A collection names its concrete cursor type as the second parameter (`List[T] implements Iterable[T, ListCursor[T]]`), which is how the result type is static without associated types. Cursors are standard library types (7.7): a user collection implements `Iterable` by returning the cursor of the standard collection it holds, and a `for` over such a class walks that cursor on every backend (D-545; `Deque` and `SortedSet` in 6.7 are two). `for item in p` desugars to `let mut cursor = alias p.iterate()` followed by a `loop` that calls `editable cursor.next()` until `null`. The cursor is an **owned loan-carrying value** (7.7): the binding owns it, so `editable cursor.next()` loans the cursor itself (the child-loan rule applies to loan-holding bindings, not to owners of loan-carrying values); the read loan of `p` it stores stays a read loan for the binding's lifetime; advancing the cursor writes the cursor's own storage and is therefore footprint-free in a `pure` function (11.3); and `item` is the read loan of the element that `next` returns, which lasts for that iteration. The lowering is `fn iterate<'a>(&'a self) -> ListCursor<'a, T>` and `fn next(&mut self) -> Option<&'a T>`, the element reference carrying the cursor's stored lifetime `'a`, not the exclusive borrow of the call, so the exclusive loan of the cursor ends when `next` returns and two consecutive `next` results may both be live (Appendix C). `for item in move p` uses `Consumable` instead and binds owned elements. An `Iterable` implementation alone does not permit consuming iteration, and a `Consumable` implementation alone does not permit reading iteration (`E-TYP-040`, D-589). For the built-in collections the compiler supplies the traversal directly where no public cursor is exposed, including `Map` and `Set` (6.7, X-782); the observable order is the collection's documented order.

### 5.4 Function exits

- `return expression` leaves the enclosing function with a success value. A function whose success type is `Void` may use bare `return` or fall off the end of its body. A function with a non-`Void` success type must end every path in `return`, `fail` or a diverging call; there is no implicit value. A path that reaches the end of such a body is `E-TYP-110`; the same code reports a `match` arm block or `if`-expression branch in expression position that does not end in `give`.
- `fail failure` leaves the enclosing `try` function with a failure. It is an expression of type `Never`, so it may appear where any type is expected, including as a match arm. `fail` outside a `try` function is an error (`E-ERR-001`).
- `give expression` ends the enclosing `match` arm block or `if` expression branch with a value; a `catch` block ends with `recover`, never `give`.
- `recover expression` ends a `catch` block with a replacement success value (section 10.4).

`return` and `fail` always refer to the enclosing *function*, never to an enclosing closure body being written inline as an argument: inside a lambda they refer to the lambda. `give` and `recover` never cross a function or lambda boundary. A `give` outside a match arm or `if`-expression branch, a `recover` outside a `catch` block, and a `break` or `continue` outside a loop are `E-TYP-120`.

### 5.5 Expression statements and `discard`

An expression used as a statement must have type `Void`, `Never`, or be explicitly discarded: `discard expression`; an unused non-`Void` value without `discard` is `E-TYP-140`. Discarding an `Outcome`, a `Future`, a `Task` or any other linear value (section 6.12) is an error (`E-OBL-001`). `discard` exists so that an unused non-linear result is visibly intentional. The single exception is a never-polled future with a non-linear environment (12.3).

A function whose result most callers do not need says so once, on its declaration, with the core aspect `@ignorable` (11.8; X-345): a call of it used directly as a statement (`found.note(line, problem, detail)`, with or without a marker on its receiver) may drop a non-linear result without `discard`. Writing `discard` there stays accepted. Every other unused result still needs `discard`, and a linear result can never be dropped: `@ignorable` on a function whose result is linear (a `try` or `async` function, or a linear success type) is rejected (`E-TYP-150`), and a call whose instantiated result is linear is `E-OBL-001` as before.

```fortis
// accept
@ignorable
func remember(seen: editable Set[Int], n: Int) Bool {
  return editable seen.add(n)
}

func collect() Int {
  let mut seen: Set[Int] = Set.default()
  remember(editable seen, 3)
  discard remember(editable seen, 3)
  return 1
}
```

### 5.6 Operators and precedence

All binary operators are left-associative except where stated. Higher rows bind tighter.

| Level | Operators | Associativity | Notes |
|---|---|---|---|
| 1 | `a.b` `a.b(…)` `a[i]` `a(…)` `a?.b` `a?.b(…)` | left | postfix |
| 2 | `-a` `!a` `await a`; `copy p` `alias p` `editable p` `move p` | right | unary; the markers take a place (optionally followed by a call on it), never an expression, so `await editable db.insert(x)` is `await` of the marked call and `copy await f()` is a parse error |
| 3 | `a as T` | left | conversion (6.13, X-475); `a as Decimal * b` is `(a as Decimal) * b`, and `n as Int as Decimal` converts left to right; `T` is a type name, so a `<` directly after it opens a refinement (`n as Int<0..100>`): a converted value is compared in parentheses, `(a as Decimal) < b` |
| 4 | `*` `/` `%` | left | integer operands need proof (6.4), and so do an arithmetic newtype's over an integer (6.9) |
| 5 | `+` `-` | left | |
| 6 | `<<` `>>` | left | shift amount must be proved in range |
| 7 | `<` `<=` `>` `>=` | none | comparisons do not chain |
| 8 | `==` `!=` | none | |
| 9 | `&` | left | bitwise and |
| 10 | `^` | left | bitwise xor |
| 11 | `\|` | left | bitwise or |
| 12 | `&&` | left | short-circuit |
| 13 | `\|\|` | left | short-circuit |
| 14 | `a ?? b` | right | optional coalescing; `b` evaluated only when `a` is `null` |
| 15 | `a or fail`, `a or recover b`, `a catch e { … }` | right | outcome handling; `b` and the catch body are evaluated only on failure; an `Int` arithmetic `a` is a checked region (6.4), and so is an arithmetic newtype's (6.9) |
| 16 | `a..b` `a..<b` | none | ranges; in `for` headers, refinement types and range patterns (9.8) |

Outcome operators (level 15), `??` (level 14) and the Boolean short-circuit operators (levels 12–13) may not be mixed in one expression without parentheses: `a || b ?? c` and `a ?? b || c` parse and are rejected on the parse tree (`E-SYN-004`); `f() or fail ?? 0` is not a sentence of the grammar at all, because `or fail` ends the expression, and is the generic parse error (`E-SYN-000`). `await f() or fail` parses as `(await f()) or fail`. `copy await f()` is a parse error: markers take a place, and `await f()` is not a place; write `let v = await f()` first. Parentheses group an expression and change nothing else it means, so a marked place keeps its marker through them: `f((move d))` and `f(((move d)))` are, to the checkers and to every backend, the very call `f(move d)` is, and each moves `d` (D-447). The call a marker may be followed by is a call on the place: a method call, or a call of a closure the place holds. A function's name is not a place, so a marker written on a call of a function is refused (`E-OWN-001`): the call is written plain and the markers sit on its arguments, `first(alias xs)` rather than `alias first(alias xs)`, and `make(console, "m")` rather than `move make(console, "m")`, a fresh result needing no marker at all (7.5, 7.6; D-382).

### 5.7 Evaluation order

Operands and arguments are evaluated left to right, exactly once. The receiver of a method call is evaluated before the arguments. Short-circuit operators evaluate their right operand only when needed. `move x || move x` is rejected because the second `move` uses a moved place on a reachable path (section 7).

A call `f(a1, …, an)` executes in four steps:

1. **Evaluate.** Receiver and arguments are evaluated left to right. An argument that is a marked place (`editable p`, `move p`, `copy p`) or an unmarked ownership-bearing place **reserves** a loan or move of that place but does not activate it. An argument that is an expression (a nested call, arithmetic, a literal) is evaluated to a value here; every loan taken *during* that evaluation (for example the receiver loan of `buffer.length()`) ends when the value is produced, unless the value itself **carries** a loan, in which case the carried loan is reserved like a marked place. Three kinds of value carry loans: a `from` result, a view, and a future (an `async` call's result carries every loan its arguments took, 7.3). A loan-carrying value keeps its loans wherever it is moved, into a binding, a `launch`, or another call, and a synchronous call's release step never ends a loan carried by one of its arguments. A reservation is broken by any later argument that moves, assigns or exclusively loans the reserved place or a prefix of it; this is an error at the breaking argument (`E-OWN-012`).
2. **Activate.** All reservations become active at once, after the last argument has been evaluated. Conflicts among them, or with loans already active from enclosing statements, are reported here.
3. **Invoke.** The callee runs.
4. **Release.** Loans activated for the call end **when the call returns**, unless the result carries them: a `from` result (7.6), a view, or the future of an `async` callee (7.3), in which case the loan is held by the value and by the binding that receives it. Because release happens before the enclosing statement finishes, `sum = Money.add(sum, lineTotal) or fail` is legal: the read loan of `sum` taken for the call has ended by the time the assignment drops the old value and stores the new one (7.9).

```fortis
// reject: E-OWN-012 (at the marked lines) — the read loan for buffer.length() ends in step 1; the editable loan activates in step 2
update(editable buffer, buffer.length())
// reject: E-OWN-012 — the second argument moves a place reserved by the first
update(editable buffer, consume(move buffer))
```

Temporaries created in step 1 are dropped at the end of the full statement, in reverse order of creation.

### 5.8 Calls, named arguments and defaults

Arguments may be positional or named (`name: value`). Positional arguments come first and bind in declaration order; named arguments follow in any order. Each parameter is bound once. An argument for a coerced parameter (8.5) has the coercion's parameter type, not the parameter's written type; the function coerces it when entered (X-1413). A **pun** writes a named argument whose value is the local of the label's name once: `wanted` stands for `wanted: wanted` (X-345). A bare local name is a pun where a positional argument cannot stand: after a named argument or another pun, and anywhere in a class's generated constructor, whose arguments are all named (9.2). Before the first named argument of any other call a bare name is positional, as before, and binds the parameter in its position. A pun is matched by its label as the written form is, so a name that is no parameter or field, or one bound twice, is `E-TYP-130`; it passes the place unmarked, so where the parameter or field takes ownership of an ownership-bearing local the marker is written and the argument is not a pun (`name: move name`). The formatter writes the pun wherever it means the same. A positional argument after a named one, a name that is not a parameter, a parameter bound twice and an argument beyond the parameter list are `E-TYP-130`; a parameter without a default that no argument binds is `E-TYP-050`, the code that also reports a constructor call missing a field. Parameter names are part of a function's public signature: renaming an exported parameter is a breaking change. A parameter may declare a default: `func page(size: Int<1..100> = 20)`. A default is a pure, non-allocating constant expression re-evaluated at each call that omits the argument. A coerced parameter's default has the coercion's parameter type and is coerced like any argument (8.5). User functions have no variadic parameters; a function that takes many values takes a `ListView[T]` and the caller passes a list literal (`[a, b]`, 6.2), `List.of(…)` or an existing collection. The `Type.of(…)` constructors in the `fortis` package are the one variadic form, implemented as compiler intrinsics that accept any number of arguments of the element type.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-05-01 | `let` MUST declare, and a `let` pattern MUST match every value of its type (`E-MAT-004`); `=` MUST only assign to a visible mutable target. | Declaration/assignment corpus; refutable-`let` corpus. |
| LANG-05-02 | Every block exit MUST end the block's loans, run defers LIFO, then drop locals in reverse initialisation order. | Exit-order execute tests for each exit kind. |
| LANG-05-03 | `if`, `while` conditions MUST be `Bool`, or an optional's test `let present(name) = e`, which MUST mean the `match` of 5.2 and 5.3; another pattern MUST be rejected (`E-MAT-006`). | Negative corpus; `if let` corpus. |
| LANG-05-04 | A ranged `for` MUST refine its index as in 5.3; the index MUST be immutable. | Refinement execute tests. |
| LANG-05-05 | Non-`Void` functions MUST end every path in `return`, `fail` or `Never`. (old SYN-001 part) | Missing-return corpus. |
| LANG-05-06 | Precedence and associativity MUST follow 5.6; mixing the listed operator families without parentheses MUST be a parse error. | Precedence corpus. |
| LANG-05-07 | Evaluation MUST follow 5.7 and be identical on every backend: the interpreter, the VM and native code. (old SYN-004) | Side-effect order differential tests. |
| LANG-05-08 | Discarding a linear value MUST be rejected; discarding any other non-`Void` value MUST require `discard`, except the result of a call statement of a function declared `@ignorable` (5.5). | Discard corpus; `@ignorable` fixtures. |
| LANG-05-09 | Named arguments MUST follow positionals, bind each parameter once, and be part of the exported signature; a pun MUST bind the parameter or field of its name, exactly where 5.8 allows one (X-345). | Signature-diff tests; pun corpus. |

## 6. Types

### 6.1 Overview

Fortis is nominally typed. A type is one of: a built-in type; a `type` newtype; a class; an enum; an interface used as a `dynamic` type; a function type; a tuple or anonymous record; a refinement of a built-in; a generic instantiation of any of these; a loan or view type. There is no top type, no `Any`, no implicit conversion between distinct types (a coerced parameter names its coercion, 8.5) and no runtime type mutation. A value used where a type it is not assignable to is expected (an argument, an initialiser, an assignment, a return, an operand) is rejected with `E-TYP-040`, naming both types, unless a more specific code applies (a non-`Bool` condition is `E-TYP-010`, an unproved refinement `E-REF-001`); sections 3.5, 9.4 and 10.1 give instances (X-152).

### 6.2 Built-in types

| Group | Types |
|---|---|
| Unit | `Void` (one value), `Never` (no value) |
| Boolean | `Bool` |
| Integers | `Int8` `Int16` `Int32` `Int64` `UInt8` `UInt16` `UInt32` `UInt64`; `Int` = `Int64`; `UInt` = `UInt64`; `Byte` = `UInt8` |
| Floating | `Float32` (binary32), `Float` (binary64) |
| Exact | `Decimal` (sign, 96-bit coefficient, scale 0..28), `BigInt` (heap, allocates) |
| Text | `String` (owned UTF-8), `StringView` (borrowed UTF-8 view), `Bytes` (owned), `BytesView` |
| Time | `Duration`, `Instant` (monotonic), `Timestamp` (wall clock, UTC) |
| Collections | `List[T]`, `Array[T, N]`, `ListView[T]`, `Map[K, V]`, `OrderedMap[K, V]`, `Set[T]`, `FixedList[T, N]`, `FixedMap[K, V, N]` |
| Compound | tuples `(A, B)`, anonymous records `{ name: A, other: B }`, variant maps `VariantMap[E, V]` written `{ Found: 200, NotFound: 404 }` (one entry per variant of `E`, checked for completeness) |
| Optional | `T?` |
| Outcome | `Outcome[T]`, `Failure`, `Report` |
| Concurrency | `Future[T]`, `Task[T]`, `TaskCompletion[T]`, `Shared[T]`, `Weak[T]`, `Mutex[T]`, `AtomicInt`, `AtomicBool` |
| Callable | `fn(Params) Ret`, `fn mut(Params) Ret`, `fn once(Params) Ret`, with modifiers (section 8.4) |

`N` in `Array[T, N]`, `FixedList[T, N]` and `FixedMap[K, V, N]` is a non-negative integer literal. An array constructor uses the size in its resolved type, whether written or supplied by the expected type; a refinement inside its element type does not supply a size. Decimal, hexadecimal, binary, octal and underscore spellings have their ordinary integer meanings here (3.5; X-731), so `FixedList[Int, 0x10]` and `FixedList[Int, 16]` are one type. Functions generic over `N` are not supported in v1. **Capacity range (X-1183, for review).** `N` is at most 65535, a bound every backend holds as an inline count and inline storage; a larger literal, a type, or a type parameter in that position (a class or function generic over a capacity), at any depth of a written or inferred type, is `E-TYP-090`, whose record names the capacity and the range. The standard library's own declarations of these types are the one place a capacity is a type parameter (D-1662, D-1663).

`List.of(a, b, c)` builds a list from zero or more arguments. It is declared with a **variadic last parameter**, `of(...items: T)`, a form allowed only in `trusted` bodiless signatures of the standard package: there are no user-defined variadic functions in v1, and a variadic parameter takes positional arguments only. A variadic parameter in a declaration of any other module, the standard library known by identity (4.1), is `E-TYP-187` at its `...`, with the correction: take a `List[T]` and call with a list literal (`count(items: List[Int])`, `count([1, 2, 3])`). Programs' variadics are the owner's to open in a later release (D-3027).

**List literals (X-1379, for review).** Where an expression begins, `[a, b, c]` is a list literal, and it means exactly the standard `List.of(a, b, c)`: the same type, the same ownership markers on its elements (`[move a, copy b]`, 7.6), the same order of evaluation, effects, allocation and failures, and the same records where something is wrong, a record that `List.of` gives at the call given at the literal's `[`. A trailing comma and a literal over several lines are allowed as in an argument list (3.2). `[]` is `List.of()`: its element type comes from the expected type, as an unsuffixed literal's does (`let xs: List[Int] = []`, an argument, a field, a return), and without one it is `E-TYP-160`, as an untyped `List.of()` is. A literal is allowed wherever `List.of(…)` is, a constant expression (5.1) and a field's default included (`const primes: List[Int] = [2, 3, 5]`), and it may be indexed, called on or nested like any other value (`[3, 1, 2].count()`, `[[1], []]`). It builds a `List` only: where an `Array`, a `FixedList`, a `Set` or another type is expected it is the type mismatch `List.of` is there (`E-TYP-040`), while a `ListView` parameter lends it as it lends any `List`. There are no set literals and no list or map patterns: an arm `[a, b] =>` or `[k: v] =>` is `E-SYN-000`, and a constant literal as a range pattern's bound is not an integer bound (`E-MAT-005`, 9.8). A `[` after an operand is an index or type arguments as before (`xs[0]`, `List[Int]`), and a `[` that begins a line is a new statement (3.2). A literal always builds the standard `List`, never a module's own type of that name (X-1379, the owner's decision of 9 December 2026): in a module that declares or imports a type named `List`, a written `List` and `List.of(…)` name that type, the prelude being a fallback (4.3), and `[…]` is still the prelude's `List.of(…)`, as `prelude.List.of(…)` is under `import fortis.prelude`; a record that names both types names each with its module (`prelude.List[Int] is not main.List`). The formatter keeps a literal and a written `List.of(…)` each as written, and lays a literal out as it lays out a call's arguments.

**Map literals (X-1415).** Where an expression begins, `[k1: v1, k2: v2]` is a map literal, and it means exactly the standard `Map.of((k1, v1), (k2, v2))` (6.7): the same type, the same markers on keys and values (`[copy id: move order]`, 7.5), the same order of evaluation (each key, then its value, entry by entry, 5.7), effects, allocation and failures, and the same records, each at the literal's tokens: a key written twice that the checker can see is `E-TYP-070` at the second, naming the first, and at a linear value type an entry whose key the checker cannot see is `E-OBL-003` (6.7). A bare variant whose enum the expected key type gives is resolved as an argument's is (9.7) and is a key the checker can see. `[:]` is `Map.of()`, the empty map, whose types come from the expected type as `[]`'s do (`E-TYP-160` without one). Keys and values are expressions: `[name: x]` keys by the value of `name`, where a record `{ name: x }` names a field. The first element's `:` makes the literal a map, and a literal mixes no kinds: `[1, 2: 3]` and `[1: 2, 3]` are `E-SYN-000`. A trailing comma and a literal over several lines are allowed as in an argument list (3.2). A map literal is allowed wherever `Map.of(…)` is, a constant expression and a field's default included (5.1), and it builds the standard `Map` only, whatever the module names `Map`: where an `OrderedMap`, a `FixedMap`, a `VariantMap`, a `Set` or another type is expected it is the mismatch `Map.of` is there (`E-TYP-040`; `OrderedMap.of(…)` builds an ordered map, and a variant map is written `{ Variant: value }`, 6.9). Text keys take their type from the expected type as a list's elements do: unannotated, `["tea": 4]` is a `Map[StringView, Int]`, which stores loans (`E-OWN-053`, 7.7). There is no set literal: a set of known members is `Set.of(a, b)` (6.7). The formatter keeps a literal and a written `Map.of(…)` each as written, lays a literal out as a call's arguments, and writes `[:]` with no space.

```fortis
// accept
enum Door derive Hashable, Equatable {
  Closed
  Open
}

const scales: Map[String, Int] = ["GBP": 2, "JPY": 0]

func doors(stock: Map[String, Int]) Map[Door, Int] {
  let nested: Map[Int, Map[String, Int]] = [1: ["a": 1], 2: [:]]
  return [Closed: stock.count(), Open: nested.count()]
}

func places(code: String) Int => scales.get(code) ?? 0
```

### 6.3 Refinements

A refinement restricts a built-in integer, text, byte or collection type by a predicate written in `<…>` after the type name. Refinement syntax is accepted only in type position.

| Form | Meaning |
|---|---|
| `Int<0..100>` | inclusive range |
| `Int<0..<100>` | exclusive upper bound |
| `Int<1..>` / `Int<..0>` | one-sided |
| `String<scalars: 1..120>` | Unicode scalar count |
| `Bytes<length: 0..65536>`, `List[T]<length: 0..100>` | element count |

A refinement is a **structural subtype** of its base and of any refinement whose range contains it: `Int<0..50>` is assignable to `Int<0..100>` and to `Int` without any operation. The reverse direction never happens implicitly. A refinement inside a type argument is proved like the type itself, and only there: a `List[Int]` where a `List[Int<0..5>]` is expected is `E-REF-001` (unproved) unless every element is proved, which for a value no literal built it never is, so the author validates element by element; and the type arguments of a collection, a view or any other container are invariant in their refinement, so a `List[Int<0..5>]` is not a `List[Int]` (`E-TYP-040`), whether lent, moved or copied, since through an alias with the wider element type a 9 could be stored (X-514; D-465). An optional follows its value's subtyping: `Int<0..3>?` is assignable to `Int?`, just as a present value may be injected, because an optional is a value with no way to write through it (X-685, the owner, 30 October 2026: "Yes, optionals widen"). Tuple elements and anonymous record fields follow their own assignability rules (6.9, X-686). These value rules do not permit widening inside a container type argument: `List[Int<0..3>?]` is still not `List[Int?]`. A refinement is well formed only in the forms the table lists: a range over an integer type; `scalars` over `String` or `StringView`; `length` over `Bytes`, `BytesView`, `List[T]` or `ListView[T]`. Each bound is an integer literal or a `const` of the base type resolved at compile time (X-512): a constant whose initialiser is an integer literal, another such constant, or `-`, parentheses and `+ - * / %` over them (products first, division as 6.4 divides), named plainly or through a module alias (`Int<0..Top>`, `Int<low..top * 2>`); an unannotated constant has its literal's type, `Int`. The range is not empty (`Int<5..1>`, `Int<0..<0>`), and it lies within the base's own range (`UInt8<0..300>` does not) or, for a measure, within `0..`. Anything else is rejected with `E-TYP-020`, read as "not a refinement of this base": a float base (`Float<0..1>`, not supported in v1), a base the table does not name (`Bool<0..1>`, `Map[K, V]<length: 0..3>`, a newtype, a type parameter), a measure the base lacks (`Int<scalars: 1..2>`, `String<length: 0..3>`), a bound not resolved at compile time (an undeclared name, a `const` of another type or of a non-integer value, a divisor of zero), an empty range, or a range outside the base (X-510).

**Facts and the interval domain.** The checker tracks, for every integer-typed place in a function, an interval `[lo, hi]` within the bounds of the base type. The rules are:

- A literal has the exact interval of its value. A parameter or field has the interval of its declared type (a coerced parameter's written type, 8.5). A call result has the interval of the callee's declared return type, except that the success value of a checked integer intrinsic (`Int.add(a, b)` and the other members of the checked family, on `Int` and on each sized integer type, 6.4) has the interval of the operation on its operands clipped to the type's range, because the call fails instead of overflowing (X-93); so has a checked operator (6.4, X-345). The integer functions `T.min`, `T.max`, `T.clamp` and `T.abs` (6.4) have the interval the function gives on their arguments' intervals, `abs`'s success value clipped to the type's range (`Int.clamp(n, 0, 100)` is an `Int<0..100>`, and `Int8.abs(x)` an `Outcome[Int8<0..127>]`); `T.pow` has its declared type's (X-1378, for review). A place of an arithmetic newtype (6.9) is tracked as its representation is, with its representation's interval (X-1404). The length methods `fortis.prelude` declares for the built-in collection, text and byte types, matched by resolved declaration and never by name, have the interval `[0, LEN_MAX]`: `count()` of `List`, `ListView`, `Map`, `Set`, `OrderedMap`, `FixedList`, `FixedMap` and `BytesView`, `scalarCount()` and `byteCount()` of `String` and `StringView`, and `byteCount()` of `Bytes` and `BytesView`; `Array[T, N].count()` has `[N, N]`. `LEN_MAX` is `Int.MAX`, which no backend can hold more elements than, so the rule changes nothing a program does at run time: `xs.count() - 1` is proved, `xs.count() + 1` is not (X-1402). This interval, and the narrowing that the comparison rule below and `||` add with it (X-1402), are facts about the value read: they prove the operations, indexes, conversions and refinements that use it, and never make a type. A binding, a tuple, record or optional, an outcome or a function type built from the value, and whether a newtype wrap of it is total, are what the rules without them give, so a program an earlier release accepts is never refused because a later one proves more (D-2610; X-1402).
- `+`, `-`, `*` combine intervals by interval arithmetic; `/` and `%` require the divisor's interval to exclude zero and produce the interval of the quotient or remainder; `<<` requires the amount's interval to lie in `[0, width-1]`.
- An `if`, `while` or `match` condition of the forms `p < c`, `p <= c`, `p > c`, `p >= c`, `p == c`, `p != c` where `p` is a tracked place and `c` is any integer expression narrows `p` by `c`'s interval in the true branch (and `c` too when it is a tracked place): `i < xs.count()` gives `i` at most the count's upper bound minus one, beside the length fact below. Each side is evaluated once, and a narrowing is applied only to a place no later operand of the condition has changed (X-1402); `&&` narrows by both conjuncts; parentheses around either form preserve that narrowing (X-687); the `else` branch receives the negation of a single comparison, and so does the rest of the enclosing block when the true branch ends in `return`, `fail`, `break`, `continue` or a `Never` call (the same diverging-branch rule as null tests, 6.8), which is what lets a guard clause like `if value < low { return low }` narrow `value` afterwards. `a || b` checks `b` from the state where `a` is false. Its false branch, and the rest of the block when its true branch ends in `return`, `fail`, `break`, `continue` or a `Never` call, receive the negation of both disjuncts: after `if v < 0 || v > 100 { return 0 }`, `v` is in `[0, 100]`. Its true branch receives the join of the two ways it can be true, `a` true, or `a` false and `b` true, so neither disjunct alone narrows it: `n == 1 || n == 2` gives `n` the hull `[1, 2]`. Only intervals and length facts pass through `||`: a null test inside it narrows nothing (6.8). Function calls do not narrow (X-1402).
- At a join of control-flow paths, the interval is the hull of the incoming intervals. The result of an if-expression or `match` with integer branches of one base has that hull too, including literal branches; it does not choose the first branch's narrower interval (X-688, 6.10).
- A tuple's items and a record's fields are places of their own (`p.0`, `r.n`). An integer literal in a tuple or record literal has its exact interval as a value, and, with no expected type, the type `Int` (3.5, Appendix B), so `{ n: 1 }` initialising a binding with no annotation binds a `{ n: Int }`, and the assignment establishes each part's interval as a fact of its place, as it does a binding's own (`let r = { n: 1 }` makes `r.n + 1` proved), until the place is written or invalidated. A type parameter such a literal fixes takes `Int` too, inside an optional as well (6.10: `List.of({ n: 1 })` is a `List[{ n: Int }]` and `List.of(present(1))` a `List[Int?]`, whose elements carry no facts), a `let mut` binding of an optional literal is an `Int?` (`let mut x = present(1)` may be given `present(200)`), and branches yielding tuples, records or optionals of one shape join part by part, each part's interval the hull, a `null` part joining any optional; branches that differ otherwise keep no literal's exact value. Where a type is expected (a return, an argument, an annotated binding), a binding's parts give their facts: `let r = { n: 1 }` then `return r` meets a `{ n: Int<1..1> }` result (D-2570, D-3052, for review).
- At a loop header, every tracked place assigned anywhere in the loop body is widened to its declared type's full range, except the index of a ranged `for`, which has the interval of the range. Loop-carried facts therefore come from the declared type of the `let mut` binding, so a counter should be declared with a refined type: `let mut i: Int<0..1000> = 0`.
- **Invalidation.** Every fact about a place is discarded when the place, a prefix of it, or a field of it is passed as an `editable` argument or receiver, exclusively loaned, or reachable from an `editable` capture of a closure that is called; the place then has the interval of its declared type. Assignment to the place itself discards the old facts and establishes the interval of the assigned expression. Inside a loop, a place invalidated anywhere in the body is widened at the header like an assigned place.
- **Length facts.** In the true branch of `i < p.count()`, where `i` is a tracked integer place and `p` a collection place, `i` is known to be below `p`'s length; the index of a ranged `for i in a..<p.count()` is known to be below `p`'s length throughout the body when the body neither assigns nor exclusively loans `p` (X-93); `i <= p.count()` gives only `i ≤ length`, which does not permit indexing; `i >= p.count()` gives the bound in its *else* branch, while the *else* branch of `i > p.count()` gives only `i ≤ length` (X-260). These facts say nothing about the lower bound, which must come from `i`'s type or a separate `i >= 0` test, and are invalidated by the invalidation events on either place, except that a write to one of `p`'s elements (`p[0] = v`) changes no count and keeps `p`'s length facts, so two writes under one test both stand (D-1892). An `Array[T, N]` always has `N` elements, so `i < a.count()` (or the *else* branch of `i >= a.count()`, or a ranged `for i in 0..<a.count()`) also proves `i < N`, which only a write of `i` discards, never a write or loan of the array (X-1282, for review). One index may be below several collections at once: `i < small.count() && i < big.count()` proves it below both, and a later test against another collection never replaces one still in force, so the tighter `N` stands (D-2014). With a lower bound of at least 0 and the strict upper bound, `list[i]` is accepted.
- **Length refinements** (`List[T]<length: 0..100>`) are properties of a value. Every reading operation of the base remains available, including indexing, methods and iteration; its type arguments are unchanged. Refining a view preserves its loan and its origin requirements (7.6, 7.7). A static index must be below the minimum length guaranteed by the refinement, or proved below the actual length by a length fact. Its maximum length alone proves no element exists. A place of such a type may not be loaned `editable` or mutated, including through an index (`E-REF-003`); mutate an unrefined collection and `validate` the result (X-691).
- **Remainder.** For `a % d` with `d`'s interval excluding zero and `m` the largest `|d|`: if `a`'s interval is within `[0, ∞)` the result is `[0, m-1]`; if within `(-∞, 0]`, `[-(m-1), 0]`; otherwise `[-(m-1), m-1]`.
- Assigning a value whose interval lies outside the target's declared refinement is an error (`E-REF-001 unproved refinement`), with the fix being an explicit `validate` or a wider declared type.

There is no solver beyond these rules. A value the rules cannot prove is converted: `n as Int<0..100>` is the pure fallible conversion of a base type into a refinement of it, of type `Outcome[Int<0..100>]`, failing with `refinement.out_of_range` (6.13, X-475); `UserId.validate(x)` for a nominal refined type, and `Int<0..100>.validate(x)`, are the same conversion spelled as a call, and they are the explicit fallback whenever the interval rules cannot prove a bound. The call spelling `T.validate(x)` is retired but remains accepted in v0.1; `fortis fmt` rewrites it to `x as T`, preserving the handling of its outcome (X-552).

```fortis
// accept
pure func clamp(value: Int, low: Int<0..100>, high: Int<0..100>) Int<0..100> {
  if value < low {
    return low
  }
  if value > high {
    return high
  }
  return value                          // interval of value here: [low, high] ⊆ [0, 100]
}
```

```fortis
// reject: E-REF-001 (at the marked line)
pure func sumTo(n: Int<0..1000>) Int<0..500500> {
  let mut total: Int<0..500500> = 0
  for i in 0..n {                       // i : Int<0..1000>
    total = total + i                   // reject: E-REF-001 — interval of total+i is [0, 501500]
  }
  return total
}
```

The second example shows the limit of the domain: the loop widens `total` to its declared range and the addition then exceeds it. The accepted repair accumulates into an unrefined `Int` with a checked operation and validates once at the end:

```fortis
// accept
pure try func sumTo(n: Int<0..1000>) Int<0..500500> {
  let mut total: Int = 0
  for i in 0..n {
    total = Int.add(total, i) or fail       // checked: no proof needed, fails on overflow
  }
  return Int<0..500500>.validate(total) or fail
}
```

### 6.4 Integer arithmetic

An unsuffixed integer literal takes its expected integer type through arithmetic operands and through the
value supplied by `recover` or `give`, including nested branches (X-591). An operand of a binary integer operator
(`+ - * / % << >> & | ^`, and a compound assignment's, since `x += 1` is `x = x + 1`) that is an unsuffixed integer
literal, or `-` before one, takes the integer type of the other operand, whether or not the expression has an expected
type: on `b: Int8`, `b + 1` and `1 - b` are `Int8` arithmetic, as `let one: Int8 = 1` then `b + one` is, and
`x = x + 1 or fail` is `Int8.add(x, 1) or fail` (D-2517, for review). A literal outside that type's range is
`E-REF-001`, as in a binding (`b + 300`). This selects the literal's type; it introduces no implicit conversion of an
existing typed value, so two operands of distinct integer types that are not literals stay `E-TYP-040`.

Integer operators `+ - * / % << >>` and unary `-` are **proof-required**: the operation is accepted only when the interval rules of 6.3 show that overflow, division by zero, out-of-range shift and `MIN / -1` cannot occur. Otherwise the operation is rejected with `E-REF-002` naming the operand intervals and the checked alternative, or, where there is none, asking for a refined type or a test that proves it. The result of an operation that is not proved has the interval of the operation on its operands' intervals, clipped to its type's range, so the code after it is judged as if it had succeeded and one unproved operation gives one record; a division, remainder or shift that is not proved has its type's whole range (X-1402). The result type of a proof-required operation is the base type refined to the computed interval. An arithmetic newtype's operator over an integer representation is the same operation followed by the newtype's construction (6.9); in a checked region an unproved construction is checked, failing with `refinement.out_of_range` (X-1404).

`fortis.prelude` declares three families of named operations on `Int` and on each sized integer type:

| Family | Example | Result | Declared on |
|---|---|---|---|
| Checked | `Int.add(a, b)`, `Int.sub`, `Int.mul`, `Int.div`, `Int.rem`, `Int.shiftLeft`, `Int.shiftRight` | `Outcome` of the type; fails with `numeric.overflow`, `numeric.divide_by_zero` or `numeric.shift_range` (`NumericOverflow`, `NumericDivideByZero`, `NumericShiftRange`, 10.3) | `Int` and each sized integer type but `Byte` |
| Wrapping | `Int.wrappingAdd(a, b)`, `wrappingSub`, `wrappingMul` | total, two's complement wrap modulo 2^width into the type's range | `Int` and each sized integer type but `Byte` |
| Saturating | `Int.saturatingAdd(a, b)`, `saturatingSub`, `saturatingMul` | total, clamps to the type's bounds | `Int` and each sized integer type but `Byte` |

It declares the integer functions `abs`, `min`, `max`, `clamp` and `pow` on the same types (X-1378, below).

**Sized integer families (X-1377, for review).** Each sized integer type (`Int8`, `Int16`, `Int32`, `Int64`, `UInt8`, `UInt16`, `UInt32`, `UInt64` and `UInt`) declares the three families as `Int` does, over its own type and bounds: `Int32.add(a, b)` takes two `Int32` values and is an `Outcome[Int32]` that fails `numeric.overflow` outside [-2^31, 2^31-1], `UInt8.wrappingAdd(250, 10)` is `4`, and `UInt16.saturatingSub(3, 5)` is `0`. A shift's amount has the shifted value's type, as an operator's operands do, and fails `numeric.shift_range` unless it lies in `0..<width`; `shiftRight` is arithmetic on a signed type and logical on an unsigned one, the floor of `a / 2^bits` on both; `div` fails `numeric.overflow` only for MIN / -1 on a signed type; `rem` takes the sign of the dividend. Each failure carries `Int`'s payload: `operation` for `numeric.overflow`, `bits` for `numeric.shift_range`, none for `numeric.divide_by_zero`. `Byte`, the name 6.2 gives `UInt8`, declares none of them: an unproved operator on a `Byte` is made safe by a refined type or a test, or computed with `UInt8`'s operations. The declarations of every type come from one table (conformance/tools/integer_families.py), so the types agree, and the interpreter, the VM and native code give every type's results and failures alike. This was planned for v1.1 beside the integer and range methods (the owner's decision of 24 November 2026; X-1179), and the owner chose it for this release (X-1377).

**A checked operation's arguments (D-2516).** The arguments of a checked operation are its type's, as at any call: a value of an integer type whose range that type contains widens to it (6.13), and so does a refined value whose interval lies within its range, so `Int.add(a, b)` takes an `Int32` and a `UInt8`. A value of an integer type whose range it does not contain is `E-TYP-040`, since its conversion is fallible (6.13) and never implicit: `Int.add(a, b)` on two `UInt64` values is refused, as `Int64.add(a, b)` is, and in a `try` function the record's correction converts each such argument, `Int.add(a as Int or fail, b as Int or fail) or fail`. Fortis 1.0 accepted `Int`'s family on `UInt` and `UInt64` arguments, whose values past `Int`'s range then failed `numeric.overflow` on the interpreter and the VM and stopped a native build; refusing them is a soundness fix that 4.8 allows (the owner's decision of 9 December 2026).

**Integer functions (X-1378, for review).** `Int` and each sized integer type but `Byte` declare five more named operations, called like the families (`Int.abs(n)`, `Int32.max(a, b)`):

| Function | Signature on `T` | Result |
|---|---|---|
| `abs` | `try func abs(a: T) T`, on a signed type only | the absolute value; fails `numeric.overflow` (`operation`: `abs`) for MIN, whose absolute value is past MAX. An unsigned type declares none: it would be the identity |
| `min`, `max` | `func min(a: T, b: T) T` | the lesser or the greater; total |
| `clamp` | `func clamp(value: T, low: T, high: T) T` | `value` when it lies within `low..high`, otherwise the bound nearer it; total, because the call must prove `low <= high` by the interval rules (6.3): an unproved or violated order is `E-REF-002`, as `Array.set`'s index is (6.7), and `T.max(low, T.min(value, high))` is the form for bounds no rule orders |
| `pow` | `try func pow(base: T, exponent: Int<0..>) T` | `base` to the power `exponent`, 1 for an exponent of 0 (`0^0` too); fails `numeric.overflow` (`operation`: `pow`) outside the type's range; a negative exponent is refused by the parameter's refinement (`E-REF-001`) |

They use only the failure kinds the families use. Their declarations come from the families' table, and every backend gives their results and failures alike.

Division truncates toward zero; `%` takes the sign of the dividend; `>>` on signed types is arithmetic, on unsigned types logical. Compound assignment `a += b` is sugar for `a = a + b` and follows the same proof rule. Integer behaviour never depends on the build mode.

**Checked operators** (X-345, X-1164, X-1377, for review). The left operand of an outcome operator (`or fail`, `or recover`, `catch`; 10.2) that is integer or `Decimal` arithmetic is a **checked region**: the operators `+ - * / % << >>` and unary `-` reachable from it through those operators and parentheses, and not through a call's arguments, an index, a field access, a lambda or any other operator. In a checked region an operator on `Int`, or on a sized integer type with the checked family (every one but `Byte`; X-1377), that the interval rules cannot prove safe is not rejected: it is the **checked operation** of its type, `Int.add`, `Int.sub`, `Int.mul`, `Int.div`, `Int.rem`, `Int.shiftLeft` or `Int.shiftRight` on `Int`, and `Int32.add` and the rest of its family on an `Int32` (X-785; unary `-x` is `Int.sub(0, x)`, `Int32.sub(0, x)`), and fails exactly as that function fails, with `numeric.overflow`, `numeric.divide_by_zero` or `numeric.shift_range` and the same payload, on every backend. Its success value has the interval of the operation clipped to its type's range, as the function's does (6.3); an operator the rules prove safe stays a plain value. On two `Decimal` operands, `+ - * / %` are always the checked operations `Decimal.add`, `sub`, `mul`, `div` and `rem` (6.5); unary `-` stays total, and shifts are not defined. Each binary operator requires two operands of the same type: write a Decimal literal (`2d`, never `2`) or convert an integer with `as Decimal` (6.13). A conversion or a handled inner region can separate integer arithmetic from Decimal arithmetic; it does not make either type mix implicitly. A region with a checked operation is an `Outcome` of its result's type (`Outcome[Int]`, `Outcome[Int32]`, `Outcome[Decimal]`), and the outcome operator handles it by the rules of 10.2, as it handles a call: `or fail` needs a `try` function (`E-ERR-001`), and `or recover` or a `catch` that recovers adds `recovers`. Operands are evaluated left to right as everywhere (5.7), and the first checked operation that fails ends the region with its failure: `a * b + c or fail` fails at the multiplication and does not add. One handler covers the whole arithmetic because the outcome operators bind loosest (5.6), so `a * b + c or fail` is `(a * b + c) or fail`. In a `test` or `property` body, integer and `Decimal` arithmetic outside such an operand is a checked region too, with `or fail` implied (14), a compound assignment's included, since `x += e` is `x = x + e` (X-1184, for review; D-1665).

**A region's failures** (8.1; X-1401). A checked operator fails with the kinds its checked operation's signature lists, and a region with the union of its operators' kinds, so a function that writes `fails NumericOverflow` may compute `a + b or fail`, and a `catch` over `a / b` may name each kind without a catch-all (10.5):

| Operator in a checked region | Kinds |
|---|---|
| `+`, `-`, `*`, unary `-` | `NumericOverflow` |
| `/` | `NumericDivideByZero`; and `NumericOverflow` on a signed integer type (MIN / -1) or `Decimal` |
| `%` | `NumericDivideByZero` |
| `<<` | `NumericShiftRange`, `NumericOverflow` |
| `>>` | `NumericShiftRange` |

A region whose operators are all proved safe cannot fail, so its handler never runs. The checker accepts it with the warning `E-REF-004`, whose correction removes the handler (`or fail`, `or recover` and its value, or `catch` and its block), and `fortis fmt` applies that correction. The region keeps the type and failures it would have if a proof were missing, an `Outcome` of its result's type with its operators the checked operations, which cannot fail; so a function's `try`, `recovers` and failures never depend on what the checker proves. A proof never turns an accepted program into a rejected one: a release that proves more turns a handled region into this warning, never into an error. On `Byte`, which has no checked family, a proved region stays `E-TYP-040`, as handling any value that is not an outcome is (X-1402). A binary `Decimal` arithmetic operator outside a region is `E-TYP-040`, with a correction adding `or fail` in a `try` function; an integer operand is `E-TYP-040`, with a correction adding `d` to a literal or `as Decimal` to another integer expression where the operator is in a region. A record carries a correction only where applying it fixes the program at that place: none in an interpolation hole, which may not handle an outcome (3.6), and none for `or fail` outside a `try` function (D-1893). An unproved integer operator outside a region stays `E-REF-002`, and its record names the checked form: in a binding (`let s = a + b`; write `let s = a + b or fail`), under a comparison (`a + b == c or fail`, whose region would be a `Bool`; write `(a + b or fail) == c`), in a call's argument (`f(a + b) or fail` handles the call; write `f(a + b or fail) or fail`), in a compound assignment (`x += 1`; write `x = x + 1 or fail`, which the record's correction writes, as it does for a `Decimal` compound assignment outside a test body; D-1665), and on `Byte`, which has no checked family (X-1377). An operand that is itself an outcome is not taken into a region (`a + f() or fail` is `E-TYP-040`; handle `f()` first). The named functions stay: `Int.add(a, b) or fail` means what `a + b or fail` means where the operator is unproved, and the formatter writes the operator form where the two are equivalent, on `Int` and `Int64`, and leaves the other sized types' named operations as written (X-1377, for review). The named `Decimal` functions also stay accepted, and the formatter writes the equivalent operator form by resolved function identity, keeping evaluation order and grouping (X-1165, for review). Reading-form rewrites add parentheses only where the grammar or the operator-family rule requires them (5.6, X-785): `a + b or fail` stays ungrouped, while `(a + b) * c or fail` keeps the grouping of its sum.

### 6.5 Floating point and Decimal

`Float` and `Float32` operators are total IEEE 754 binary operations with round-to-nearest-even; there is no proof requirement and no overflow failure: a result past the largest finite value is the infinity of its sign, on every backend (`1.0e20f32 * 1.0e20f32` is `Infinity`; D-2131). A float literal, and a number a codec reads (6.10), is the value of its type nearest its decimal digits, rounded once, as IEEE 754 reads decimal text: a `Float32` is never rounded through the `Float` nearest the digits, whose own rounding can land on a tie between two `Float32` values that the digits are not on (`1.00000005960464477539062500001f32` is the `Float32` after 1, and `3.4028235677973366e38f32` the largest finite one; X-1332, for review; D-2133). The implementation must not reassociate, contract into fused multiply-add or otherwise alter results (strict IEEE is the only mode). `+ - * /` and `Float.sqrt` are bit-exact across backends and targets, with every NaN result canonicalised to the positive quiet NaN with zero payload before it is stored or compared, so that parity is defined on canonical bits. Transcendental functions live in `fortis.numeric.math` and are excluded from bit-exact parity claims. Its pure, total functions take and return `Float`: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2(y, x)`, `sinh`, `cosh`, `tanh`, `exp`, `ln`, `log2`, `log10`, `pow(x, y)`, `hypot(x, y)` and `cbrt`. Angles are radians; `ln` is the natural logarithm. Each function's finite results have a tolerance of 8 ULP between backends, with each backend within 4 ULP of the correctly rounded reference result (X-1170). ULP distance counts adjacent binary64 values in numerical order. Conformance checks these bounds before printing finite results through `Decimal.fromFloat(x, 9, HalfEven)`; rounding the output alone is not an accuracy check.

These functions canonicalise NaN results, return NaN outside their real domain, preserve signed zero where the mathematical function does, and return signed infinity on overflow (X-1171). The logarithms of either zero are negative infinity. `pow(x, 0)` and `pow(1, y)` are 1 even with NaN in the other argument; `pow(-1, ±Infinity)` is 1. A negative finite base with a finite non-integral exponent gives NaN. A zero base with a negative exponent gives infinity, negative only for negative zero and an odd integral exponent. `hypot` gives positive infinity if either argument is infinite, even if the other is NaN. Other NaN inputs propagate. `atan2` observes both arguments' signs, including zero, to choose its quadrant. `Float32` variants and named mathematical constants are not provided.

`Float` and `Float32` do not implement `Equatable`, `Hashable` or `Comparable`, because NaN breaks their laws. `==` on floats is IEEE equality (NaN ≠ NaN) and is allowed; to use floats as map keys or sort them, convert with `Float.totalOrder(x)` (an `Int64` with the IEEE total-order mapping) or `Float.bitsEqual(a, b)`.

`Decimal` is a sign, a 96-bit unsigned coefficient and a scale 0..28, matching `rust_decimal` and .NET `decimal`. It has no NaN or infinity. **Literals (X-1184, for review).** A `Decimal` literal is exact: its digits, written without the point, are its coefficient, at most 2^96 − 1 (79228162514264337593543950335), and its fractional digits are its scale, at most 28, trailing zeros included (`1.50d` has scale 2), so every backend reads it to the same value. A literal outside either bound is `E-REF-001`, as an `Int` literal outside `Int` is, in any position a literal can take, an interpolation hole included; where rounding its fraction half to even at 28 digits makes it fit, the record carries that literal as its correction (D-1669). A literal in a hole is reported at its string, and its correction replaces the literal's own span inside the hole (D-1894). The literal is never rounded silently. Binary arithmetic uses the checked operators of 6.4 or the checked functions `Decimal.add`, `sub`, `mul`, `div`, `rem`, which return `Outcome[Decimal]` and fail with `numeric.overflow` or `numeric.divide_by_zero`. Result scale: `add`/`sub` use the larger operand scale; `mul` uses the sum of the scales; `div` uses the largest scale that fits; when a result needs more than 28 fractional digits or more than 96 coefficient bits it is rounded half to even and, if the integer part still does not fit, fails. `Decimal.round(value, scale, mode)` is explicit, with `mode` a `RoundingMode` (`HalfEven`, `HalfAwayFromZero`, `TowardZero`, `AwayFromZero`), and returns `Outcome[Decimal]`: it fails with `numeric.overflow` when the rounded coefficient needs more than 96 bits (`Decimal.round(79228162514264337593543950335d, 1, HalfEven)`), on every backend (D-1680); `Decimal.rem` takes the larger operand scale and the sign of the dividend. Converting from `Float` requires `Decimal.fromFloat(x, scale, mode)` and is fallible: rounding is a choice the call writes, so a `Float` has no `as` conversion into an integer type or a `Decimal` (6.13, X-475). It rounds the shortest decimal digits that read back as `x`, the digits `x` displays, not its exact binary value: `Decimal.fromFloat(2.675, 2, HalfEven)` is `2.68` on every backend, although the binary value nearest 2.675 lies below it (D-1885). A `Decimal` displays with exactly its scale (`1.50d` as `1.50`); `Float.isNaN(x)` and `Float.sqrt(x)` (NaN for a negative argument) are in the prelude. A `Float` displays as the shortest digit string that reads back to the same value (of the shortest, the nearest the value, and of two equally near, the one whose last digit is even, as `2^-25` displays `0.000000029802322387695312` on every backend; X-1303, D-2003), in plain notation with a fractional part (`2e3` as `2000.0`, `0.1 + 0.2` as `0.30000000000000004`), and the non-finite values as `NaN`, `Infinity` and `-Infinity`; `Float32` displays likewise for binary32.

### 6.6 Text and views

`String` is an owned, growable, valid UTF-8 value with value identity: copying it with `copy` produces an independent string. `StringView` is a borrowed, immutable, valid UTF-8 slice with a `from` owner. `Bytes` and `BytesView` are the byte equivalents; both have `byteCount()` and `get(index) Byte?`, which reads one byte in place and is `null` outside the buffer, so a `noalloc` parser can walk a `BytesView`. A string literal is a `StringView from static` and may be used wherever a `StringView` is expected. Where a `String` is expected (a `String` field, parameter, return, `let x: String`, optional present value, fixed generic expectation, coalescing fallback, or a `match`/`if` expression whose other arms are `String` (X-780)), a literal converts implicitly by allocating; this is the one implicit conversion in the language, it adds `alloc` to the summary, and it is therefore rejected inside `noalloc` code. `view as String` makes the allocation explicit (6.13, X-475); `String.from(view)` is retired, remains accepted in v0.1, and is rewritten by `fortis fmt` to `view as String` (X-552). `copy` applies to places only, never to a literal.

In an equality whose left operand has a concrete core `List[T]` type, that type also supplies the expected
type of the right operand (X-818). Thus `List.of("text")` there constructs a `List[String]` when the left
operand is `List[String]`; literal allocation and ownership rules still apply, and operands run left to right.

Indexing a string by integer is not provided. Byte length (`view.byteCount()`, O(1)), scalar count (`view.scalarCount()`, O(n) in bytes) and grapheme count (`fortis.text.graphemes`, O(n)) are separate operations; slicing and `scalarAt` are O(n) in bytes because UTF-8 scalars have variable width, and the `text.Builder` operations are amortised O(length appended) with `finish()` O(total length). Slicing is by scalar offsets through `view.slice(from, to)` returning `Outcome[StringView from view]`, failing on invalid boundaries; `view.scalarAt(i)` returns `Outcome[Scalar]`, failing past the end. A `String` has both, with the same parameters, failures and costs, its slice a `StringView from` the string, made without allocating, so an owned text is sliced without lending it as a view first (the owner's decision of 10 December 2026, review Q7). `Scalar` (in `fortis.text`) is a trivial Unicode scalar value with `Scalar.of(text)` (the single scalar of a one-scalar view, a constant expression for a literal), `Scalar.digitValue(s)` and `Scalar.hexValue(s)` returning `Int<0..9>?` and `Int<0..15>?`. `text.Builder` accumulates text: `Builder.create()`, `append(view)`, `appendLine(view)`, `appendScalar(s)`, `finish() String`.

**Unicode case mapping and normalisation (v0.8; X-596, X-1167).** `fortis.text` has `Text.upper(text)`, `Text.lower(text)`, `Text.nfc(text)` and `Text.nfd(text)`. Each takes a `StringView`, returns a new `String`, is pure and O(n), and allocates, so a call is rejected in `noalloc` code (`E-EFF-001`). `upper` and `lower` are Unicode's full default case mappings (The Unicode Standard, 3.13): each scalar maps to its full uppercase or lowercase mapping, SpecialCasing's unconditional mappings included, so a text may change length (`Text.upper("straße")` is `"STRASSE"`, and `Text.lower("İ")` is `i` followed by U+0307 COMBINING DOT ABOVE). They are language independent: no locale's mapping applies (`Text.lower("I")` is `"i"` everywhere, never the Turkish `ı`). `lower` maps U+03A3 `Σ` to the final `ς` in the Final_Sigma context and to `σ` elsewhere, a lone `Σ` included; the context is Table 3-17's: a cased scalar before it, then any case-ignorable ones, and after it no cased scalar past any case-ignorable ones, where a scalar that is both cased and case-ignorable counts as cased (X-1168). `nfc` and `nfd` are Normalization Forms C and D (UAX #15): canonical decomposition, Hangul syllables by the algorithm, with each run of combining marks in canonical order, and for NFC canonical composition after it. Titlecase, case folding and the compatibility forms NFKC and NFKD are not provided; each would be added under its own name. Every table these operations read is Unicode 15.1's, generated into the interpreter and the runtime from data committed with the toolchain (`conformance/unicode`), and no backend asks the host's Unicode library, so a program gives the same text on every backend and machine. Moving to a later Unicode version is a toolchain change that the release notes name.

**Text essentials (X-479, X-595).** `String` and `StringView` both have the methods below, so a program trims and splits an owned string or a view alike; none of them can fail, and none indexes by integer. "Whitespace" is the Unicode `White_Space` property: U+0009 to U+000D, U+0020, U+0085, U+00A0, U+1680, U+2000 to U+200A, U+2028, U+2029, U+202F, U+205F and U+3000 (so U+001C to U+001F and U+200B are not whitespace). Positions are scalar offsets, the unit `slice` and `scalarAt` take. `n` is the text's length in bytes and `m` the argument's.

| Method | Result | Cost and effect |
|---|---|---|
| `trim()`, `trimStart()`, `trimEnd()` | `StringView from self`: the text without its leading and trailing, leading only, or trailing only whitespace | O(n); a view, no allocation |
| `find(needle: StringView)` | `Int<0..>?`: the scalar offset of the first occurrence, `null` if there is none; the empty needle is found at 0 | O(n·m) at most; no allocation |
| `contains(needle: StringView)` | `Bool`: `find(needle) != null` | as `find` |
| `startsWith(prefix: StringView)`, `endsWith(suffix: StringView)` | `Bool`; the empty prefix or suffix always matches | O(m); no allocation |
| `split(separator: StringView)` | `List[String]`: the pieces between the non-overlapping occurrences of the separator, left to right | O(n); allocates |
| `splitOnce(delimiter: StringView)` | `(String, String)?`: owned text before and after the first delimiter, or `null` if absent (X-783) | O(n·m) at most; allocates |
| `lines()` | `List[String]`: the lines of the text | O(n); allocates |
| `replace(old: StringView, new: StringView)` | `String`: a copy with every non-overlapping occurrence of `old`, left to right, replaced by `new` | O(n) plus the cost of `find`; allocates |
| `asciiUpper()`, `asciiLower()` | `String`: a copy with the ASCII letters mapped, every other scalar unchanged | O(n); allocates |
| `repeat(times: Int<0..>)` | `String`: the text written `times` times in a row | O(times·n); allocates |
| `String.join(parts: ListView[String], separator: StringView)` | `String`: the parts in order with the separator between neighbours | O(total length); allocates |

`splitOnce` evaluates its receiver and delimiter once, left to right. An empty delimiter splits at the start, giving an empty first string and the whole receiver as the second. Both pieces are owned, so neither stores a loan (X-783).

`split` keeps every piece, so a separator at either end, or two in a row, gives an empty piece there; a text without the separator is one piece (itself), the empty text is one empty piece, and an empty separator occurs nowhere, so the text is again its own single piece. `replace` with an empty `old` returns an unchanged copy for the same reason, while `find("")` is 0 and `contains("")`, `startsWith("")` and `endsWith("")` are true. A line ends at a line feed, and a carriage return directly before that line feed ends with it (`\r\n`); the text after the last terminator is a line only when it is not empty, so `"".lines()` is empty, `"a\n".lines()` is one line and `"\n".lines()` is one empty line, and a carriage return not before a line feed stays in its line. `String.join` of no parts is the empty string and of one part is that part. A text too large to allocate is an out-of-memory defect (10.8), as for any allocation. Parsing is not a text method: `text as Int or fail` is the conversion of 6.13.

`trim`, `trimStart` and `trimEnd` return views, so the result is a loan of its text and follows the rules of 7.6 and 7.7: it cannot outlive a local owner (`E-OWN-051`) and the owner cannot be moved while it is held (`E-OWN-011`). `split` and `lines` return owned strings and not views, because a `List` of views would store loans, which Language 1.0 does not have (7.7); each piece is an allocation, which the `alloc` effect of the method says (the effect data of `fortis.prelude` lists `split`, `lines`, `replace`, `asciiUpper`, `asciiLower`, `repeat` and `join`), and a call is rejected in `noalloc` code. A program that wants no allocation walks the text with `find` and `slice`. `find` answers a scalar offset, not a view or a pair, because the offset is the one position the model already has; it can be passed to `slice`, and it is `Int<0..>?`, so a missing needle is `null` and never a sentinel. These methods map case in ASCII only (X-596): `asciiUpper` and `asciiLower` say what they do in their names and never change a text's length. Unicode case mapping depends on a Unicode version, lengthens some texts (`ß`) and depends on context (the final sigma), so it is `Text.upper` and `Text.lower` in `fortis.text` (above), with that version pinned. The operations are the same on the interpreter, the VM and native code (the VM and native code share the runtime's implementation).

### 6.7 Collections

`List[T]` is an owned growable sequence. `Array[T, N]` is an owned fixed-size inline sequence. `ListView[T]` is a borrowed sequence view `from` a `List`, `Array`, `FixedList` or another view. `Map[K, V]` and `Set[T]` are hash containers requiring `K: Hashable, Equatable`; `OrderedMap[K, V]` requires `K: Comparable`. `FixedList[T, N]` and `FixedMap[K, V, N]` have inline capacity `N`, never allocate, and fail with `collection.full` when inserting beyond capacity. `Deque[T]`, a double-ended queue, and `SortedSet[T]`, a set kept in ascending order, are written in Fortis in `fortis.collections` and are imported from it (`import fortis.collections { Deque, SortedSet }`; X-576, X-577, below).

**Fixed collections (X-1176, X-1177).** `FixedList[T, N].default()` and `FixedMap[K, V, N].default()` are empty; `N` is their non-negative literal capacity, not their current length. `FixedList` has `push`, `pop`, `get`, `at`, `set`, `count`, `isEmpty`, `first`, `asView`, `each` and `for`, in element order. `push` is a `try` function and fails with `collection.full` when full, leaving the list unchanged. `get` and `first` lend an element or return null; `at` lends an element or fails with `collection.index`, and `set` replaces an element or fails with that code. Index failures carry the index. Indexing requires proof against the current count, never capacity. `asView` lends the occupied elements without copying. `FixedMap` requires `K implements Equatable`, including in nested and instantiated types (`E-TYP-090`), and looks up keys by linear search. It has `Map`'s operations in first-insertion order, but `set` is a `try` function: replacing keeps the original key and position even when full; inserting a new key when full fails with `collection.full` without changing the map. Read keys on `FixedMap[String, V, N]` are `StringView`, as for `Map`. `keys` and `values` return `FixedList[K, N]` and `FixedList[V, N]`, with the respective `Copyable` bound. Removal preserves the remaining entries' order. Zero capacity is permitted. Full failures have no payload. A failed insertion destroys its supplied owned values normally. An operation that may drop a linear value is refused with `E-OBL-003`: `FixedList.push` and `set` for linear elements, `FixedMap.set` for a linear key or value, and `FixedMap.remove` for a linear key (10.7). Fixed collections display, compare, copy and encode as their growable counterparts; decoding more than `N` elements or entries fails with `codec.invalid`. Their own storage and operations, including failure paths, never allocate; element copies and cleanup, callbacks, display and codecs retain their ordinary effects. List lookup, insertion, replacement and removal are O(1); construction and copying are O(N), and visiting is O(n). Map lookup, insertion, replacement and removal are O(n).

`Map` and `Set` use a deterministic hash function fixed per compiler release and iterate in first-insertion order (replacing a value keeps its key's position). Their iteration order is therefore deterministic for one build, identical on every backend, and may be used inside `pure` functions; code that needs an order independent of insertion uses `OrderedMap` or sorts. A `Map` displays as `{key: value, …}` and a `Set` as `{item, …}`, in first-insertion order and each part as it displays on its own (`{}` when empty), through interpolation and `display` alike (X-850; D-945). Equality does not depend on that order: two maps are equal when they hold as many entries and each key of one finds, by the containers' own lookup, an equal value in the other, and two sets when each item of one is in the other (X-851; D-946).

**Ordered maps (X-1174).** `OrderedMap[K, V]` keeps its entries in ascending key order by `compare`, whatever order they were set in, and finds a key by `compare`: two keys are the same key when it gives `Equal`, as two members of a `SortedSet` are. Every written or inferred `OrderedMap[K, V]` requires `K implements Comparable` (`E-TYP-090`), as a hash container's key requires `Hashable` (X-615), and dropping one destroys its keys and values, whose `cleanup` effects the dropping function has. It has `Map`'s operations: `OrderedMap.default()`, `OrderedMap.of(...entries: (K, V))` (the entries in key order), `get(key) (alias V from self)?`, `set(editable self, key: owned K, value: owned V)` (replacing a value keeps the stored key), `add(editable self, key: owned K, value: owned V)`, `replace(editable self, key: owned K, value: owned V) V?`, `containsKey(key)`, `remove(editable self, key) V?`, `count()`, `isEmpty()`, `each(visit)`, `keys()` and `values()`; `for entry in map` binds a `(key, value)` tuple by read loan. Each visits the entries in ascending key order, and on an `OrderedMap[String, V]` the key that `get`, `containsKey` and `remove` read is a `StringView`, as on a `Map`. It displays as `{key: value, …}` in that order, equals another ordered map as two maps are equal (each key found by the container's own lookup), copies structurally (6.11), and encodes as a `Map` does, its pairs in key order; decoding puts the pairs in key order whatever their order in the input, and a key given twice is `codec.invalid`. `get` and `containsKey` are O(log n); `set` and `remove` are O(log n) to find the entry and O(n) in the entries after it, which move to make room or to close the gap; `add` and `replace` cost what `set` costs.

Indexing `list[i]` is proof-required: `i` must have a lower bound of at least 0 from its type or a test, and an upper bound below the length, which the checker knows for `Array[T, N]`, for `List` values refined by `<length: …>`, and from a `i < list.count()` comparison that is still valid (6.3); an index the rules do not prove is rejected with `E-REF-002`, like an unproved operator (6.4; X-152). Otherwise use `list.get(i)` returning `T?` (by read loan) or `list.at(i)` returning `Outcome[T]`, a copy of the element, which needs a copyable `T` (6.11; D-2980). The named operations of `List[T]` are `List.default()`, `List.of(...items: T)` (variadic, 6.2), `count()`, `push(editable self, item: owned T)`, `pop(editable self) T?`, `get`, `at`, `set(editable self, index: Int, value: owned T) Outcome[Void]` (failing past the end), `isEmpty()`, `first() (alias T from self)?`, `reversed()`, `concat`, `countWhere`, `map`, `filter`, the functional methods below, `iterate()`, `consumeEach(owned self, visit: fn mut(owned T) Void)` (10.7); `Array[T, N]` resolves `N` at its constructor type reference, including in a longer postfix chain or an interpolation hole; integer spellings use the ordinary literal rules (3.5, X-735). `Array[T, N]` has `Array.filled(value)`, `count()` (= `N`), indexing, `set` (which replaces in place and cannot fail, so its index needs the proof `a[i]` needs, in [0, N), or it is `E-REF-002` naming `set`; X-1282, for review; D-1891), `get(self, index: Int) (alias T from self)?` (a read loan, null outside [0, N)) and `asView(self) ListView[T] from self` (the array's elements as a view, which has every method `ListView` has: `arr.asView().map(f)`, `arr.asView().each(visit)`; X-578, D-542); `Map[K, V]` has `Map.default()`, `Map.of(...entries: (K, V))`, `get(key) (alias V from self)?`, `set(editable self, key: owned K, value: owned V)`, `add(editable self, key: owned K, value: owned V)` (a `try` function), `replace(editable self, key: owned K, value: owned V) V?`, `containsKey(key)`, `remove(editable self, key) V?`, `count()` and `isEmpty()`; `Set[T]` has `Set.default()`, `Set.of(...items: T)`, `add(editable self, item: owned T) Bool`, `replace(editable self, item: owned T) T?`, `contains(item)`, `remove(editable self, item) Bool`, `take(editable self, item) T?`, `count()` and `isEmpty()`. A `Map` is iterated by `for entry in map`, which binds a `(key, value)` tuple (`entry.0`, `entry.1`) by read loan in first-insertion order, and a `Set` by `for item in set`; neither has an `iterate()` method or a cursor type of its own (X-782, D-535); `for` and `each` are the iteration forms, and v0.8's library adds no cursor (X-1179). `get`, `containsKey` and `remove` only read their key, and `Set`'s `contains` and `remove` only read their item, so on a `Map[String, V]` or a `Set[String]` the key is a `StringView` (X-345, X-479): `counts.get(word)` takes a view or a `String` alike, with no `copy` to make a key that is thrown away, and a view hashes and compares equal to the `String` with the same text. `set` and `add` still take an owned key, so the allocation shows where it is real.

**Replacing without dropping (X-1160, D-1677; X-1400).** `set` drops the value it replaces and a set's `add` the item it turns away, so neither takes a linear value (10.7). `replace` puts its value in and hands back the one it displaced, owned by the caller: on a `Map` or an `OrderedMap` the value that was under the key, whose stored key and position are kept; on a `Set` the equal member, whose place in first-insertion order the new member takes; null when there was none. `Set.take(item)` takes the member equal to `item` out and hands it back, null when there is none, as `Map.remove` hands back a value; `item` is only read, as `contains` and `remove` read theirs, so a linear probe is itself a value the caller consumes. The result is an ordinary optional of the value type: at a linear type it is linear and is consumed like any linear value (6.12, 10.7); at any other type an unused result needs `discard` (5.5), so a program that does not want the old value writes `set` or `add`. A value whose type is itself optional (`Map[Int, Outcome[Int]?]`) comes back as a nested optional, so a displaced null stays apart from no entry. A map's `replace` still drops its key argument when the key is present, so it takes no linear key (`E-OBL-003`).

**Building from known entries (X-1160; X-1400).** `Map.of((k, v), …)` and `OrderedMap.of((k, v), …)` build a map in one expression, as `List.of` builds a list (6.2): each argument is a `(key, value)` entry, taken by move, and the map holds the entries in argument order (an `OrderedMap` in key order). Both checkers judge the keys at the call. A **key the checker can see** is an integer literal, with or without a leading `-`; a text literal with no escape and no interpolation; `true` or `false`; a `const` whose initialiser is one of these; or an enum variant without a payload, named with its type (`Status.Active`) or bare where the key type is that enum (`Active`, as 9.7 resolves it; D-2584). Two such keys that are equal (integers by value, text by its scalars) are `E-TYP-070` at the second, whose message names the first: a key written twice is a mistake whatever the value type. At a linear value type every entry must be a tuple written in the call whose key the checker can see, so that no entry can displace another; any other argument is `E-OBL-003`, whose message names the operations that take a computed key. At any other value type a computed key may repeat at run time, and `of` does what `default()` followed by `set` of each entry in order does: the last value wins, at the first key's position. `Map.of` is expected O(n), and `OrderedMap.of` costs what that many calls of `set` cost. `Set.of(x, …)` builds a set of the items in argument order and judges them as `Map.of` judges its keys: an item the checker can see written twice is `E-TYP-070`, and at any other item type a computed item may repeat, the first being kept, as `add` of each item in turn keeps it. `Set.of` at a linear member type is always `E-OBL-003`: a linear member's equality is the program's own `equals`, which the checker does not run, so one member could displace another; such a set is filled with `replace`. `Set.of` is expected O(n).

**Adding under a new key (X-1160; X-1400).** A map's `add(key, value)` puts an entry under a key that must be new: a key already present fails `collection.duplicate_key` (no payload) and leaves the map unchanged. It is a `try` function, so its call shows how the failure is handled (`m.add(k, v) or fail`), while a set's `add` answers `false` for a member already present. A failure cannot carry a value back (10.3), so on that failure the value is disposed of by its own type's rule, and `add` is refused at a linear value type that has none: a value that is not linear is destroyed, as a failed `FixedList.push` destroys its argument; a linear value whose type is `Abandonable` (a `Task`, a transaction, a program's own handle) is abandoned, as an unwind abandons it (12.4); an `Outcome[T]` whose `T` is not linear hands a failure it holds on as the cause of `collection.duplicate_key`, as `annotate` keeps one obligation through a cause (10.6), and a success's value is destroyed, as `Outcome.collect` may destroy one (10.7); any other linear value type (a `Failure`, a `Future`, a holder of a `Must` that is not `Abandonable`, an outcome of a linear value) is `E-OBL-003` at the call, whose message names `replace`. Its key is dropped on that failure, so a linear key is `E-OBL-003` too. `add` costs what `set` costs.

Eager transformation methods (`map`, `filter`, `countWhere`) take a `pure fn` callback and allocate a new collection where they return one (`filter`, `reversed` and `concat` copy elements and so require `T implements Copyable`); a lambda literal whose inferred summary is pure qualifies (11.3). No collection operation performs hidden I/O. Complexity: `count`, `get`, `at`, `set`, `pop`, `first` and `isEmpty` are O(1); `push` is amortised O(1); `List.of`, `reversed`, `concat`, `countWhere`, `map` and `filter` are O(n) plus the callback's cost per element; a cursor step is O(1); `Map.get`, `Map.containsKey`, `Map.set`, `Map.replace`, `Set.add`, `Set.replace` and `Set.contains` are expected O(1) (`set`, `replace` and `add` amortised); `Map.remove`, `Set.remove` and `Set.take` are amortised O(1): a removal leaves a hole that a walk skips, so the other entries keep their insertion order and none moves, and the holes are compacted once they outnumber the entries, so a walk stays O(n) (D-543); on the development VM of 1.1.0 each of them is O(n) in all the entries, a limit of that backend alone (D-543); each of these costs is for a key whose type derives `Hashable` or is built in: a key whose type writes its own `equals` or `hash` hashes alike with every other value of its type (`Hasher` has no members in Language 1.0; 6.10, X-516), so the container finds it by `equals` alone and each of these operations is O(n) in the entries on every backend (D-3059); `fortis.collections.sorted` is O(n log n).

**Hash-container keys (X-615; D-549).** Every written or inferred `Set[T]` and `Map[K, V]` requires its element or key type to implement both `Hashable` and `Equatable`; an unmet requirement is `E-TYP-090`, even for an empty container. The check applies inside nested types, to fields, parameters and results, and after generic instantiation. In generic code the requirement must follow from the declared `where` bounds: `where K implements Hashable` suffices because `Hashable` requires `Equatable` (6.10); writing both bounds is also accepted. A class has no interface `where` bound in v0.1 (`where T: linear` declares linearity only, 6.12), so a field `Map[K, V]` whose `K` is the class's unbounded parameter is rejected; a concrete key type or a type parameter for the whole container is used instead. Triviality and copyability (6.11) do not imply either interface; tuples and anonymous records do not satisfy interfaces (6.9), so they are not keys. In particular an enum without an implementation or derivation of these interfaces is not a key merely because its payloads are trivial. The existing scalar and text implementations and newtype forwarding (6.9) are unchanged, and `Bytes` is a key by its content, as `==` compares it, on every backend (X-1312; D-2056); a class or enum may derive `Equatable, Hashable` when its fields or payloads satisfy those interfaces. These requirements belong to the standard containers, not to a user type that happens to be named `Set` or `Map`.

**Collections in a functional style (X-479).** The owner asked for "good collection types and wrappers, including functional designs as well as traditional functions", such as "an 'each' method which takes a lambda and passes the lambda each item as its parameter". `List[T]` and `ListView[T]` have the methods below beside the loops and cursors above, which stay; `Map` and `Set` have `each`, and the helpers of `T?` and `Outcome[T]` follow in 6.8 and 10.2. They are written in Fortis in the standard library, with a `for` loop over `self`, so every backend has them and none needs an intrinsic. Each one's callback is a `pure fn` where the method only computes (`map`, `fold`, `any`, `groupBy`, …), as `map` and `filter` always were, and a lambda that does I/O cannot be passed to one (`E-TYP-040`); `each` and `tryEach` take a callback that may have effects, `editable fn mut`, so a `fn mut` lambda that changes a captured binding qualifies, and they are not `pure`. Callback parameters contribute the effects their function type permits (11.3), so a `pure` function cannot call `each` or `tryEach`, whatever lambda it passes (`E-EFF-001`). The callback sees each element by read loan, so a method that builds a new value from it copies it, and says so in its signature: every method that returns elements (`take`, `skip`, `enumerate`, `zip`, `chunked`, `sortedBy`, `groupBy`, `keys`, `values` and the set operations) requires `Copyable` elements, as `filter` does, while a method that only looks at them (`each`, `fold`, `any`, `all`, `find`, `indexWhere`, `contains` with `Equatable`) does not, so a list of resources can be visited, folded and searched. A method that allocates says so in its effect, and a `noalloc` function cannot call it.

```fortis
// illustrative
// List[T] and ListView[T]
func each(self, visit: editable fn mut(T) Void)
try func tryEach(self, visit: editable fn mut(T) Outcome[Void])
pure func map[U](self, f: pure fn(T) U) List[U] where U: linear
pure try func tryMap[U](self, f: pure fn(T) Outcome[U]) List[U]
pure func filter(self, keep: pure fn(T) Bool) List[T] where T implements Copyable
pure func fold[A](self, initial: owned A, step: pure fn(A, T) A) A
pure try func tryFold[A](self, initial: owned A, step: pure fn(A, T) Outcome[A]) A
pure func any(self, holds: pure fn(T) Bool) Bool
pure func all(self, holds: pure fn(T) Bool) Bool
pure func find(self, holds: pure fn(T) Bool) (alias T from self)?
pure func indexWhere(self, holds: pure fn(T) Bool) Int?
pure func contains(self, target: T) Bool where T implements Equatable
pure try func sumOf(self, value: pure fn(T) Int) Int
pure func countBy(self, holds: pure fn(T) Bool) Int
pure func minBy[K](self, key: pure fn(T) K) T? where T implements Copyable, K implements Comparable
pure func maxBy[K](self, key: pure fn(T) K) T? where T implements Copyable, K implements Comparable
pure func toSet(self) Set[T] where T implements Copyable, T implements Hashable
pure func sortedBy[K](self, key: pure fn(T) K) List[T] where T implements Copyable, K implements Comparable
pure func enumerate(self) List[(Int, T)] where T implements Copyable
pure func zip[U](self, other: ListView[U]) List[(T, U)] where T implements Copyable, U implements Copyable
pure func take(self, n: Int) List[T] where T implements Copyable
pure func skip(self, n: Int) List[T] where T implements Copyable
pure func flatMap[U](self, f: pure fn(T) List[U]) List[U] where U: linear
pure func chunked(self, size: Int<1..>) List[List[T]] where T implements Copyable
pure func groupBy[K](self, key: pure fn(T) K) Map[K, List[T]] where T implements Copyable, K implements Copyable, K implements Hashable, K implements Equatable
// Map[K, V]
func each(self, visit: editable fn mut(K, V) Void) where K implements Hashable
pure func keys(self) List[K] where K implements Hashable, K implements Copyable
pure func values(self) List[V] where K implements Hashable, V implements Copyable
// Set[T]
func each(self, visit: editable fn mut(T) Void) where T implements Hashable
pure func union(self, other: Set[T]) Set[T] where T implements Hashable, T implements Copyable
pure func intersection(self, other: Set[T]) Set[T] where T implements Hashable, T implements Copyable
pure func difference(self, other: Set[T]) Set[T] where T implements Hashable, T implements Copyable
```

**Reading helpers (X-782).** `List` and `ListView` provide `sumOf`, `countBy`, `minBy`, `maxBy` and `toSet`. They visit in collection order. `sumOf` starts at zero and uses checked `Int` addition for each projected value, stopping at the first `numeric.overflow`; `countBy` counts the elements satisfying its predicate. `minBy` and `maxBy` compute each key once and return an owned copy of the selected element, or `null` for an empty collection; equal keys retain the first element. The key follows the existing `Comparable` identity, and a callback cannot return a loan into stored keys. `toSet` copies elements using the existing checked `Hashable` and `Equatable` identity, keeping the first occurrence. These helpers are O(n) plus callback and copy costs, with expected O(n) for `toSet`; copies and the set allocate where their ordinary operations do. No helper stores a borrowed result.

The `try` methods take a callback that returns an outcome, which is what a lambda whose body is a call of a `try` function, or a fallible `as` (6.13), has when it is written as it reads: `lines.tryMap(fn(line) => line as Int) or fail`, `rows.tryEach(fn mut[editable store](row) => store.save(row)) or fail`, `prices.tryFold(0 as Pence, fn(sum, p) => addPence(sum, p)) or fail`. They stop at the first failure, in element order, and return it; the later elements are not visited, and a list `tryMap` was building is dropped. They are `try` functions, so their call is handled on the line (10.2): unhandled, the outcome is `E-OBL-001`; `or fail` outside a `try` function, `E-ERR-001`. A callback that returns a plain value is no `try` callback: it is `E-TYP-040`, which names the `Outcome[…]` the callback must return ("must return an outcome, Outcome[U]; the callback returns Int"), in both checkers, where the result type used to be reported unfixed as `E-TYP-160` (X-579, D-536).

Meanings and costs, in the order above (n is `count()`, m the other collection's, and "plus the callback" means plus its cost per call). `each`, `tryEach`, `any`, `all`, `find`, `indexWhere`, `contains`, `fold` and `tryFold` are O(n) plus the callback and allocate nothing; `any`, `all`, `find`, `indexWhere`, `contains` and the `try` methods stop early. `find` lends the first element the callback accepts, null when none does; `indexWhere` gives its index. `fold` passes the accumulator by read loan and takes the next one from the callback's result, so it is for values the callback builds anew (a sum, a longer text); accumulating into a collection is `each` over a `let mut`. `tryMap`, `flatMap`, `enumerate`, `zip` (as many pairs as the shorter list has, O(min(n, m))), `take` and `skip` (`take(n)` is empty for an `n` of 0 or less and everything for an `n` past the end, `skip(n)` the reverse, so neither fails), `chunked` (lists of `size` elements, the last one shorter; the size is an `Int<1..>`, so `chunked(0)` is `E-REF-001` and a size not shown to be at least 1 needs a test) allocate and are O(n) plus the callback. `sortedBy` is a stable merge sort over the elements' keys, which it computes once each: O(n log n) comparisons plus n calls of the key function, with O(n) extra space; elements with equal keys keep their order. `groupBy` gathers copies under their key in a `Map` whose keys are in the order they first appear, each group in the original order: expected O(n) plus n key calls. `Map.each` and `Set.each` visit in first-insertion order, O(n) plus the callback; `keys` and `values` copy, O(n); `union` gives self's items and then other's items that self lacks, `intersection` and `difference` keep self's order, and each builds a new set in expected O(n + m). `fortis.collections.sorted` is unchanged; the module also holds `Deque` and `SortedSet`, which follow.

**A double-ended queue and a sorted set (X-479, X-576, X-577).** The owner chose "more collection types: a queue or deque, a sorted set, plus helpers" (29 Oct 2026). Both are classes written in Fortis in `fortis.collections`, over `List`, so the interpreter, the VM and native run them with one intrinsic between them (`Deque.iterate`, below), and both are named by an import. Their methods follow the rules above: a callback that only computes is a `pure fn`, `each` and `tryEach` take `editable fn mut`, the methods that return items require `Copyable`, those that only look need none, and a method that allocates has an `alloc` row in the effect data (11.3), so a `noalloc` function cannot call it. Neither type implements `Equatable`, `Hashable` or `Displayable`. Each is `Copyable` exactly when its items are, as every generic class is judged at its type arguments (6.11; X-1381; X-1179, D-548): `copy queue` of a `Deque[String]` is a new queue of copies of its items in the same order, and `copy` of a `Deque[Shared[Int]]` is `E-OWN-002`. For these collections, `toList()` makes copies of the items; `fromList(items: owned List[T])` consumes its list and transfers its items (D-621). Neither declares `T: linear` (6.12): the element type is non-linear, and a queue or set of linear items is to be rejected like any other generic class instantiated at a linear type, as the checkers enforce for every user generic type (D-547). Variadic `of(...)` is the standard package's compiler form for `List.of` alone (6.2), so both are built from a list, `Deque.fromList(items)` and `SortedSet.fromList(items)`, not from arguments.

```fortis
// illustrative
// Deque[T]: the first item is at the front, the last at the back
pure func default() Deque[T]
pure func fromList(items: owned List[T]) Deque[T]
pure func count(self) Int
pure func isEmpty(self) Bool
func pushBack(editable self, item: owned T)
func pushFront(editable self, item: owned T)
func popFront(editable self) T?
func popBack(editable self) T?
pure func get(self, index: Int) (alias T from self)?
pure func peekFront(self) (alias T from self)?
pure func peekBack(self) (alias T from self)?
pure func iterate(self) ListCursor[T] from self
func each(self, visit: editable fn mut(T) Void)
try func tryEach(self, visit: editable fn mut(T) Outcome[Void])
pure func map[U](self, f: pure fn(T) U) Deque[U]
pure try func tryMap[U](self, f: pure fn(T) Outcome[U]) Deque[U]
pure func filter(self, keep: pure fn(T) Bool) Deque[T] where T implements Copyable
pure func fold[A](self, initial: owned A, step: pure fn(A, T) A) A
pure try func tryFold[A](self, initial: owned A, step: pure fn(A, T) Outcome[A]) A
pure func any(self, holds: pure fn(T) Bool) Bool
pure func all(self, holds: pure fn(T) Bool) Bool
pure func find(self, holds: pure fn(T) Bool) (alias T from self)?
pure func indexWhere(self, holds: pure fn(T) Bool) Int?
pure func contains(self, target: T) Bool where T implements Equatable
pure func toList(self) List[T] where T implements Copyable
// SortedSet[T]: the members are in ascending order, each once; every method that compares needs `T implements Comparable`
pure func default() SortedSet[T] where T implements Comparable
pure func fromList(items: owned List[T]) SortedSet[T] where T implements Comparable
pure func count(self) Int
pure func isEmpty(self) Bool
func add(editable self, item: owned T) Bool where T implements Comparable
pure func contains(self, item: T) Bool where T implements Comparable
func remove(editable self, item: T) Bool where T implements Comparable
pure func first(self) (alias T from self)?
pure func last(self) (alias T from self)?
pure func get(self, index: Int) (alias T from self)?
pure func iterate(self) ListCursor[T] from self
func each(self, visit: editable fn mut(T) Void)
pure func fold[A](self, initial: owned A, step: pure fn(A, T) A) A
pure func any(self, holds: pure fn(T) Bool) Bool
pure func all(self, holds: pure fn(T) Bool) Bool
pure func find(self, holds: pure fn(T) Bool) (alias T from self)?
pure func toList(self) List[T] where T implements Copyable
pure func between(self, low: T, high: T) List[T] where T implements Comparable, T implements Copyable
pure func union(self, other: SortedSet[T]) SortedSet[T] where T implements Comparable, T implements Copyable
pure func intersection(self, other: SortedSet[T]) SortedSet[T] where T implements Comparable, T implements Copyable
pure func difference(self, other: SortedSet[T]) SortedSet[T] where T implements Comparable, T implements Copyable
```

*The queue.* A `Deque[T]` keeps its items in two lists, `front` with the first item last and `back` with the last item last, so `pushFront`, `pushBack` and the two pops are each a `push` or a `pop` of a list. A pop at an end that has no items takes half of the other end's items over (a rebalance) before it pops; the moves of a rebalance are paid for by the pushes that made it necessary, so `pushBack`, `pushFront`, `popFront` and `popBack` are amortised O(1) at both ends and O(count) in the worst call, no item is ever copied, and a queue holds resources. `count`, `isEmpty`, `get`, `peekFront` and `peekBack` are O(1) and lend their item by read loan, as `first()` does; `get(i)` counts from the front and is null outside [0, count). `popFront` and `popBack` return the item owned, or null when the queue is empty. A `for` over a queue visits the items from the front to the back (the `Iterable` implementation below); `each`, `map`, `filter`, `fold`, `any`, `all`, `find`, `indexWhere`, `contains`, `toList` and the `try` forms visit in that order too, `map` and `filter` give queues, `find` lends, `indexWhere` counts from the front, and the costs are those of the `List` methods of the same name. A queue that ends while it holds items destroys them in no order the language promises (they are cleaned up once each); one that is drained with `popFront` or `popBack` cleans each item up when the binding that received it ends.

*The sorted set.* A `SortedSet[T]` keeps its members in a list in ascending order, each once, ordered by the `compare` of `Comparable` (`<`). `contains` and the search inside `add` and `remove` are a binary search over `get`, O(log n); making room for a new member or closing the gap a removal leaves moves the members after it, one `pop` and one `push` each, so `add` and `remove` cost O(log n) comparisons plus O(n) moves in the members after the one added or removed (D-546); `fromList` adds its items one by one, so it is O(n) times that. `add` says whether the item was new and a duplicate changes nothing (two members never compare equal); `remove` says whether the item was a member. `first`, `last` and `get(i)` lend the smallest, the largest and the `i`th member in O(1). A `for` over a set visits the members from the smallest to the largest (the `Iterable` implementation below), as `each`, `fold`, `any`, `all`, `find` and `toList` do. `between(low, high)` copies the members from `low` up to, but not including, `high`, in ascending order: O(log n) to find `low` and O(k) for the `k` copied, and empty when `high` is not above `low`. `union`, `intersection` and `difference` merge two ascending lists in one pass, O(n + m), and give sets of copies. A class that `derive`s `Comparable` orders by its fields in declaration order (9.2), so it can be a member.

*`for` over a class that implements `Iterable` (X-576, D-545).* Both types implement `Iterable[T, ListCursor[T]]`. A `for` over any class that implements `Iterable[T, I]` calls its `iterate()` and walks the cursor it returns, binding each item by read loan, on the interpreter, the VM and native alike; until now the checkers accepted such a loop and every backend stopped on it (D-545). A library collection that keeps its items in one list returns that list's cursor (`SortedSet`); `Deque.iterate` is a trusted intrinsic, the one this part adds, because a class may not store a cursor (7.7) and a queue's items are in two lists: it makes a standard cursor that walks the items of `front` from the last to the first and then those of `back`, which costs O(count) to make on the interpreter and the VM, which list the items, and O(1) on native, and O(1) per step everywhere.


A write to an index place of a `List[T]`, `Array[T, N]` or `FixedList[T, N]` checks the assigned value against `T`, including its refinements and optional members, exactly as `set` checks its value argument (X-711; `E-REF-001` for an excluded value). This does not add new place syntax (7.2). **Index places (X-1181, for review).** The index of a write, `xs[0] = v` or `xs[0] += v`, needs the proof a read needs, against the current count, never the capacity: an `Array[T, N]` proves a literal below `N`, a `List` refined by `<length: …>` cannot be written through an index (`E-REF-003`), and a `List` or `FixedList` index place is proved by a test `n < xs.count()` still in force (6.3) whose literal `n` is at least the index, as a variable index is by `i < xs.count()` (a literal index read is proved the same way); without one it is `E-REF-002`, whose message names `set`, which fails `collection.index` (D-1674). Only these three types have index places and index reads beside `ListView`'s reads: a `Map`, `OrderedMap` or `FixedMap` is read with `get(key)` and written with `set(key, value)`, so `m[k]` and `m[k] = v` are `E-TYP-040`, with a correction to `m.get(k)` where an optional is expected, or to `m.set(k, v)` (`m.set(k, v) or fail` for a `FixedMap` in a `try` function, `m.set(k, v)` in a test body, and none elsewhere, since its `set` fails `collection.full`; D-1893); an index write into any other type (a `Set`, a `ListView`, a tuple, an optional collection, which is read only after a null test, a scalar) is `E-TYP-040` too (D-1675).

### 6.8 Optional values

`T?` is either `null` or a present `T`. A value of type `T` is accepted where `T?` is expected (present injection is implicit and free); nothing converts in the other direction. `a ?? b` yields `a`'s value when present, otherwise `b` (evaluated lazily). `a?.field` is `null` when `a` is `null`. `match` over `T?` uses the patterns `present(x)` and `null`. Null tests narrow flow-sensitively: after `if value != null { … }` the place `value` has type `T` inside the branch; after `if value == null { … }` whose block ends in `return`, `fail`, `break`, `continue` or a `Never` call, `value` has type `T` for the rest of the enclosing block; and in `a != null && e`, `a` has type `T` inside `e`. A null test inside `||` narrows nothing, in `||`'s operands or after it (X-1402). Narrowing ends at any invalidation event on the place (6.3). `T?` is never an error and never a Boolean: `if maybe { }` is rejected (`E-TYP-010`).

Optional layers remain distinct (X-800; D-815). For `(T?)?`, `null` is outer absence and
`present(null)` is outer presence containing inner absence. Each explicit `present` and each implicit injection
from `T` into `T?` adds one layer, including when `T` is itself optional or a type parameter instantiated with
an optional. Assignment, arguments, returns, fields and collection elements obey the same rule. A literal
`null` denotes absence at the expected layer. An expected `T?` gives the payload of `present(e)`
the expected type `T`: at `((Int?)?)?`, `present(null)` is present with an absent `(Int?)?` payload,
just as `present(y)` is when `y: (Int?)?` is null (X-800). The payload keeps what it holds: `present(v)` of
a loan is an optional of that loan even where an owned `T?` is expected, so it may go where a read `T?` is
taken, an owned position is `E-OWN-001`, and an async call's future holds the loan (12.5; X-1148, for review;
D-1840). This context also reaches collection
elements, generic arguments, coalescing fallbacks and selected branch results. A present pattern, `??`, optional `or fail ErrorName(...)` and a null-test narrowing remove exactly
one layer, leaving any inner absence intact. Equality first injects the operand with fewer optional layers
to the common optional type; a literal `null` still tests absence at that type. It distinguishes absence at
different layers; display prints
the present payload recursively, so either absence prints `null` (X-801).
An `Outcome[U]?` may contain a present outcome (X-800; D-833). The optional layer does not handle its failure:
a present pattern binds the outcome, which still must be consumed by an outcome handler.

Narrowing preserves the place's ownership (X-794). A copy of a narrowed optional copies its present payload;
a move transfers that payload. Reading a field through a narrowed `Shared[T]?` reads through the present shared
handle. Present injection into a read `dynamic I?` parameter lends the implementing value as that interface for
the call; it does not allocate an owned dynamic value.

An optional result declared `T? from source` carries its presence tag as a value and lends its present
payload from `source` (X-823). The tag does not require an optional slot in the source: a collection lookup
can produce it. This applies when `T` is itself optional, without copying its payload or extending its loan.

An inferred `Never?` represents absence and can widen to the expected optional payload type (X-824).
Widening nested optionals retains every presence tag. In particular, mapping a present optional with a
callback returning `null` gives present inner absence; mapping an absent optional gives outer absence.
This holds at every depth: a `Never` payload under any number of optional layers widens by its payload and
never gains a present layer (D-887). This also applies to a recovery whose match or value block
yields absence (D-1244).

`value or fail ErrorName(...)` evaluates the optional once and yields its present value; only on absence does it evaluate the failure expression and propagate it from the enclosing `try` function (X-783; 10.4). The expression after `fail` must have type `Failure`. An owned present value retains the ordinary move or copy requirement, and a loan retains its owner and lifetime. This does not turn an optional into an outcome, or permit discarding an existing obligation on either path.

**`map` on an optional (X-479).** A `T?` has one method, `map[U](self, f: pure fn(T) U) U? where U: linear`: `maybeSize.map(fn(s) => s.label()) ?? "none"` applies `f` to the present value, lent by read loan, and gives its result as the present result; `null` stays `null` and `f` is not called. It is the one method called with `.` on a `T?` without a null test; `?.` calls a method of the present value (below). The receiver is an ordinary read argument: a place is lent for the call, and the callback's `T` is the value, not a loan of it. `map` is the only helper because the operators already do the rest: `??` supplies a value for `null`, `?.` reaches into a member, a `match` or a null test narrows, and `map` applies an arbitrary function to the value. A `filter`, a `flatMap` or an `each` on `T?` would only be a second way to write a null test (`E-TYP-040` stays for them). The standard library holds it as `Optional.map(value, f)` (the call `maybe.map(f)` is that call with the receiver first), and `Optional` is not a type a program names.

**Optional method calls (X-630, X-632).** `a?.m(args)` evaluates `a` once. If it is null, the result is null and no argument is evaluated; otherwise it calls `m` on the present value and injects its result into an optional. A result `U` becomes `U?`; a result already `U?` stays `U?`. Postfix precedence is unchanged: chains such as `a?.b()?.c()` and `a?.field?.m()` apply this rule at each step. Mixin and interface methods resolve as on the present value after a null test. In v0.1 the method must have a read receiver (`self`) and must not be `try`; an editable, consuming or `try` method is `E-TYP-040`, with the correction to test for null and call the method in that branch, using its receiver mode and handling its outcome. An argument must not consume or discharge an obligation that exists outside that argument, including an outcome or a `T: linear` value (X-710, X-730; `E-OBL-001` at the argument). This includes `move`, `or fail`, `or recover`, returning from `catch`, `match`, `discard` and passing the value on, at any depth inside the argument or a chain of optional calls, including a move into a closure capture. A value created and handled wholly inside the argument remains permitted: it is never created on the skipped path. A closure body is checked as its own activation; moving an existing obligation into its capture is still forbidden. Test for null (`if c != null { … }`, `if let present(x) = c { … }` or a `match`) and call in the present branch, consuming the obligation on the null branch too. Non-linear owned arguments remain permitted. A call imports the method's effects (11.3), even when its receiver may be null. A field projection used as the receiver of a following postfix call lends that field from its owner, like an ordinary field receiver; a standalone optional field read keeps its existing value rule. A result carrying a loan, including `(alias T from self)?` and `StringView from self`, carries the same owner as the receiver, with the same lifetime, escape and conflict rules as the ordinary call after a null test (7.6, 7.7). The formatter preserves both `?.m()` and `map(fn(x) => x.m())` as written.

### 6.9 Tuples, anonymous records and newtypes

`(A, B)` is a tuple; fields are `t.0`, `t.1`. `{ name: A, other: B }` is an anonymous record type; a value is written `{ name: x, other: y }`; record types carry no field defaults. `VariantMap[E, V]` is a map from the variants of an enum `E` to values of `V`, written with the variant names as keys (`{ Found: 200, NotFound: 404 }`) where a `VariantMap[E, V]` is expected (a binding's annotation, a parameter, a result, a field or a constant, or an aspect's parameter, whose `E` is then the target's result), and checked for one entry per variant (X-1173, D-1643): a key that names no variant of `E` is `E-NAM-001`, a variant named twice `E-TYP-070`, a variant with no entry `E-TYP-050` (an entry left unbound, as a constructor field is) and a value that is not a `V` `E-TYP-040`. A variant map is written with braces and holds every variant; a `Map` with variant keys is written with brackets, `[Found: 200]`, and may hold some (6.2; X-1415). A variant-keyed literal where no `VariantMap` is expected is `E-TYP-040`, because nothing would check its keys, except as an aspect's argument that its aspect checks itself (the HTTP kit's `failures:`, Platform 4.1). The HTTP kit's `responses:` is a variant map of the route's result, so it gives every variant a status, the `fallback:` variant included. `get(self, variant: E) (alias V from self)` reads an entry by read loan; it is total, because the literal is complete, and its argument takes a bare variant from its type (9.7). A variant map is neither `Displayable` nor copyable (6.11). A type may be parenthesised for grouping, which is how an optional callable is written: `(fn(Int) Bool)?` is an optional function, while `fn(Int) Bool?` is a function returning an optional. Tuples, records and variant maps are structural, local conveniences: they may not appear in an exported signature (`E-TYP-030`) except as aspect parameters and in the signatures of the `fortis` package itself (`join` returns `(A, B)`, 12.5), and do not satisfy interfaces. This includes every generic `implements` bound, including `Copyable` and `Shareable` (X-802); an unmet bound is `E-TYP-090`. The structural `copy` operation and trivial duplication of 6.11 remain available independently of interface satisfaction. Use a nominal class or enum with the required implementation for an interface argument. Since a derivation needs every field to implement the interface (6.10), deriving `Equatable`, `Hashable`, `Comparable` or `Displayable` on a class or enum with a field or payload that holds a tuple or an anonymous record (as its type, an optional's value or a standard container's element) is `E-TYP-090`, naming the field, and `==` on two records is refused alike. `derive Codec` (`Encodable`, `Decodable`) is the deliberate exception: the canonical formats encode records and tuples (`conformance/codec/FORMAT.md`), so a derived codec may hold them, pending the owner's ruling (the integrator's decision of 5 November 2026, recorded for the owner's review; X-916, D-943). The rule holds through a type argument and a container as it does in a field: a generic class or enum that derives `Equatable`, `Hashable` or `Comparable` is judged at each instantiation, as 6.11 judges copyability, so `==`, `!=` and a written `equals` on `Box[{ x: Int }]`, and on a `List` or `Map` that holds a tuple or a record, are `E-TYP-040`, as `Set[Box[{ x: Int }]]` is `E-TYP-090`, and `<` or `compare` on such an instantiation of a class deriving `Comparable` is `E-TYP-040`; a `where T implements Equatable` bound at one is `E-TYP-090` (D-2982). A written `equals`, `hash` or `compare` needs its own interface, as the operator does: on a class that only derives `Displayable` or `Codec` it is `E-TYP-040` (D-2983); in a generic body the `where` bounds decide, as they do for `==`, so `a.equals(b)` on a `Box[T]` with no `T implements Equatable` is `E-TYP-040`; a written `display` or `encode` needs `Displayable` or `Encodable` likewise; and `equals` and `compare` take one argument of the receiver's type, the interface's `other: Self` (D-3063). Each of the five is its interface's method, so its call is judged by the interface's declared parameter as any call is (5.8): one argument (`E-TYP-040` otherwise), under that parameter's label where one is written (`p.equals(other: q)`; any other is `E-TYP-130`), of its type, and with the marker its mode asks: `p.display(editable b)` for `display`'s `into: editable Builder`, `p.hash(editable h)`, `p.encode(editable e)` (D-3101). A derivation judges a field whose type names no type parameter at that instantiation, as `==` does: deriving `Equatable` over a field `Box[{ x: Int }]`, or over a newtype whose representation is a tuple, is `E-TYP-090` (D-3063). Earlier toolchains accepted these comparisons and calls; refusing them narrows acceptance through 4.8's soundness exception, since this section always said that tuples and records satisfy no interface.

Tuple assignability requires the same number of elements and checks each corresponding element. Anonymous record assignability requires exactly the same field names and checks the corresponding field types; field order does not change the type. The runtime representation distinguishes corresponding field types recursively, including optional layers; refinements retain the representation of their base type (X-732). Each element or field follows its own assignability rules, including refinement widening where its type permits it, and an unproved refinement is `E-REF-001`. A mismatched shape or element type is `E-TYP-040`. These checks apply in every value position (X-686). Read loans, owned moves and copies keep this covariant walk. An `editable` loan compares corresponding fields and elements invariantly, recursively through optional, record, tuple, container and function-signature members (X-712): a writable place cannot be widened, for the same reason that optional widening (6.3, D-636) cannot widen a container element. A different field or element type in such a loan is `E-TYP-040`. Container type arguments remain invariant.

`type Name = Representation` declares a nominal newtype with a private representation; it is the only form `type` has, so a reader never has to ask whether a `type` is transparent. `CustomerId` and `OrderId` over the same `Int<1..>` never interchange: a `CustomerId` where an `OrderId` is expected, or where its representation is (`let n: Int = id`), is `E-TYP-040`, as is a value of any other type where the newtype is expected. A value is constructed by `raw as Name` (pure, fallible unless the representation is proved), by its accepted v0.1 call spelling `Name.validate(raw)`, or by `Name(x)`, which is checked as a call of `func Name(value: Representation) Name`, with `value` taken `owned` where the representation is ownership-bearing: `x` is a literal the checker proves in range (`Name(42)`), a value of the representation type, or a value whose interval the rules of 6.3 prove within the representation's refinement. A literal or value the rules do not prove in range is `E-REF-001` (`Percent(140)` for `type Percent = Int<0..100>`; `Small(n)` for an `Int` nothing has narrowed), and a value of another type is `E-TYP-040` (`Small("five")`) (X-511). There are no transparent type aliases in v1. A newtype implements `Equatable`, `Hashable`, `Comparable` and `Displayable` exactly when its representation does, whatever the representation (display shows the underlying value), so `CustomerId` can be interpolated and used as a map key without a declaration, and so can a `type Code = String<scalars: 1..10>`; a newtype over a trivial representation is itself trivial (6.11) (X-511).

**Newtypes in and out (X-552).** For `type Pence = Int<0..>`, `raw as Pence` takes the representation and returns `Outcome[Pence]` when its range is unproved, failing with `refinement.out_of_range`; `42 as Pence` and a value proved non-negative return `Pence` directly, under the construction judgement above. A proved wrap that a handler handles directly (`n as Pence or fail`, `or recover`, `catch`) keeps `Outcome[Pence]` and cannot fail, and is the warning `E-REF-004`, whose correction removes the handler, so a release that proves more never makes the handler an error (X-1402). Inside the declaring module, `p as Int` unwraps a `Pence` totally and has type `Int<0..>`, keeping the representation's refinement even when the target writes only its base. Outside that module, the same unwrap is `E-NAM-004` (not visible). An unwrap is one step to the declared representation, never a search through nested newtypes. An ownership-bearing representation requires `move` or `copy` for a place in either direction, following the construction and move rules of 7.5; a conversion cannot turn a loan into an owner. Newtypes declare no conversion members. The retired `Name.validate(raw)` call keeps its outcome result in v0.1; a borrowed `Copyable` representation is copied, with the allocation effect of `copy`, while a non-copyable representation must be passed owned. Borrowing a resource cannot create a second owner (D-518, X-553).

A representation that is linear (6.12), including a collection of linear elements, may be wrapped only when the representation refinement is proved. A refinement preserves the linearity of its base, so refining a collection never removes its elements' obligations. An unproved `as` or retired `validate` call is `E-OBL-001`: its failure would discard the representation without consuming its obligations (10.7). A proved `as` remains total, a proved `validate` retains its outcome result, and an unwrap still transfers the obligations to the representation (X-554, D-522).

**Arithmetic newtypes (X-1404).** A newtype over a number may take its representation's arithmetic, opting in on its declaration: `type Pence = Int<0..> derive Arithmetic` (the owner's decision of 9 December 2026). The representation is an integer type of 6.2 or a refinement of one, `Decimal`, `Float` or `Float32`; on any other representation (another newtype, `BigInt`, `Duration`, text, a collection) the derivation is `E-TYP-090`. `Arithmetic` is a word of the derivation, as `convert from` is (6.13): it names no declaration and is not an interface, so nothing implements it, it is never a bound or `dynamic`, and it is the only name a newtype's `derive` takes (another is `E-TYP-090`, whose message says that a newtype already has `Equatable`, `Hashable`, `Comparable`, `Displayable` and the codec interfaces exactly when its representation does). Only the newtype's own declaration derives it: no other module, and no `implement` block, gives a newtype operators. With `N` the newtype and `B` its representation's base type (`Int` for `Int<0..>`, `Int32` for `Int32<1..>`), the operations are those of the unit table (the owner's decision of 9 December 2026):

| Operation | Result | A literal operand is read as |
|---|---|---|
| `N + N`, `N - N` | `N` | `N` |
| `N * B`, `B * N` | `N` | `B` |
| `N / B`, `N % B` | `N` | `B` |
| `N / N` | `B` | |
| `N % N` | `N` | |
| `-N` | `N` | |
| `N == N`, `N != N`, `N < N`, `N <= N`, `N > N`, `N >= N` | `Bool` | `N` |

A `B` operand is a value of `B` or of a refinement of it (`Int<1..100>`). A literal operand is an unsuffixed integer literal, or one negated: beside `+`, `-` or a comparison it is read as `N`, and beside `*`, `/` or `%` as `B`, so `total % 100` is `N % B`, whose result is `N` as `total % Pence(100)`'s is, and `100 / total` is `B / N`, which is refused. Read as `N`, a literal is judged as `N(literal)` is, so out of the representation's range it is `E-REF-001` (`total < -1` for `Pence`); read as `B`, it takes `B`'s type, as an unsuffixed literal takes its expected type (6.4), and must fit it. A compound assignment `x op= e` is `x = x op e` (6.4). Every other operator with an `N` operand stays `E-TYP-040`: `N * N`, `N + B` and `N - B` for a `B` that is not a literal, `B / N`, an operand of another newtype, the shifts and the bitwise operators, and any operator on a newtype that does not derive `Arithmetic`, as before. The record names the form the table allows (`Pence(quantity)` to make a `Pence`, or a plain number to scale by) and carries no correction, since the unit is the author's choice. The operators are the only names the derivation gives: `Pence.add(a, b)` is `E-NAM-001`, and `Int.add` does not take a `Pence`, so wrapping or saturating arithmetic is written on the representation in the declaring module.

Each operation is its representation's own operation (6.4) on the operands' values, with its meaning, proof and failures, followed, where its result is an `N`, by the construction of `N` from that result (`Pence(x)`, above). Outside a checked region the interval rules must exclude overflow, division by zero and `MIN / -1` (`E-REF-002`, as for `Int`), and the result's interval must lie within the representation's refinement (`E-REF-001`, as for `Pence(x)`). In a checked region (6.4) neither is refused: an unproved operator is its base type's checked operation (`Int.add` and the rest of its family, 6.4), and an unproved construction is the checked conversion `x as N`, which fails with `refinement.out_of_range` and the payload `as` gives (6.13), at that operator and before the next one runs (the owner's decision of 9 December 2026). So `budget - spent or fail` on two `Pence` fails `refinement.out_of_range` when `spent` is the larger, and `a + b or fail` fails `numeric.overflow` past `Int`'s range. The region's first failure ends it (5.7); it is an `Outcome` of its result's type, `Outcome[Pence]` for these, and a region whose operators and constructions are all proved cannot fail, so handling it is `E-TYP-040`, as 6.4 says. A representation with no checked family (`Byte`) keeps `E-REF-002` in a region, as 6.4 says for its own operators. `N / N` is `B` refined to the computed interval, as an integer operator's result is (6.4). A test body's implied `or fail` (14) covers newtype arithmetic as it covers `Int`'s. Over `Decimal`, a literal operand is a `Decimal` literal (`price * 2d`; an integer literal is `E-TYP-040`, as for `Decimal`), and `+ - * / %` are always the checked operations of 6.5: such a newtype's arithmetic is written in a checked region, and outside one it is `E-TYP-040`, as `Decimal`'s is (6.4); unary `-` is total, and the construction is total too, since `Decimal` has no refinement. Over `Float` and `Float32`, a literal operand is a float literal of the representation's type (`leg / 2.0`, `t * 2.0f32`), the operators are the total IEEE operations of 6.5, with no `%`, which 6.5 does not give, and the comparisons are IEEE comparisons, `NaN` equal to nothing and ordered with nothing; the derivation gives them, but such a newtype is still neither `Equatable` nor `Comparable` (no map key, no sorting), exactly as its representation is (6.5). The tracked places and the patterns below are an integer representation's alone.

A place of an arithmetic newtype is a tracked place of 6.3, with its representation's interval: a comparison with a literal or with another place of the same newtype narrows it as 6.3 narrows an integer place, so after `if budget == 0 { return 0 }` the rest of the block knows `budget` is not zero, and `let` and assignment give it their value's interval. The domain has no relations between places, as 6.3 says, so `if spent <= budget` proves nothing about `budget - spent`. A range pattern, and an integer literal pattern, matches such a scrutinee (9.8), its bounds read as `N`, and over a refined representation the range arms count for exhaustiveness as over that refinement. A refinement of a newtype (`Pence<0..100000>`) is still `E-TYP-020` (6.3; the owner's decision of 9 December 2026). The operators are visible wherever `N` is, and none unwraps it: outside its module `p as Int` stays `E-NAM-004`. `N / N` is a plain number, though, so `p / Pence(1)` reads `p`'s value: a newtype that derives `Arithmetic` keeps its unwrap private but not its value, which its display already shows. A newtype has no run-time identity (9.5), so every backend runs the operator as its representation's, with the construction's check where a region needs one. There are still no user-defined operators (6.10): the derivation chooses which of the built-in operators a newtype has, never what they do.

**Collection newtypes (X-479, X-581).** A newtype whose declared representation is a collection of 6.7 offers that collection's instance methods, with the representation's type arguments and result types. A reading method (`self`) is visible outside the declaring module; an editing or consuming method (`editable self`, `owned self`) is visible only inside it, and a call outside is `E-NAM-004`, naming the method. Reading iteration (`for item in basket`) follows the representation too; consuming iteration is private like a consuming method. A method returning `List[T]` returns `List[T]`, never the newtype. A representation of `ListView[T]` keeps its loan and region when wrapped; construction and conversion preserve the argument’s loan, and a function returning the nominal view must name its origin. Receiver loans and refinements keep their ordinary rules, including the prohibition on editing a length-refined collection (6.3). This rule looks through a refinement of a collection, but not through another newtype. It exposes no associated functions, fields, indexing, conversion or interchange with the representation; 6.9's construction rules and private unwrap (X-552) are unchanged.

### 6.10 Generics and built-in interfaces

Type parameters are written `[T]` on functions, classes, enums and interfaces. A type parameter names a type, never
a value: written where a value is expected (`=> T`, `discard T`, `"${T}"`) it is `E-TYP-040` (`type parameter T is used
as a value`; D-958). Constraints use `where`:

```fortis
// illustrative
export pure func largest[T](items: ListView[T]) T? where T implements Comparable, T implements Copyable {
  …
}
```

Inside a generic body each type parameter is a rigid type (X-750). `T` is assignable to itself, including through
optional injection, but not to another parameter or a concrete type; a concrete type is not assignable to `T`
(`E-TYP-040`, naming both types). The same rule applies recursively in fields, containers, tuples, records and
function signatures. A bound permits the operations of its interface and the checked conversion to `dynamic`
(9.5); it does not make the parameter equal to the interface or to any implementing type. A method called on a
type parameter must be declared by an interface that an in-scope bound names; otherwise the call is `E-TYP-040`
naming the missing bound, never a lookup at run time (D-913). At a call, inference
substitutes the chosen types before checking every argument and the result. A container or derived generic implementation proves its element or substituted field obligations at use.
An unresolved inference variable may be unknown; a rigid parameter is never unknown merely because its instantiation is not yet chosen.
The bare value `Void` has type `Void` without an expected type, including as a callback's result. It fixes a
generic result argument just as any other concrete value does; `Void()` remains invalid (X-754).
Written owner arguments remain part of an associated function call or value even when no value argument determines
them. An anonymous record containing a type parameter retains that parameter in its representation (X-792).

A generic function is compiled once per instantiation, so one that calls itself at an ever larger type (`nest(Box(value: copy x))` inside `nest[T]`) has no last instantiation; a native build stops with `E-LIM-001`, naming the instantiation-depth budget (32) and the chain, before lowering (X-134). A generic type that holds itself at an ever larger type argument (`Chain[T]` holding `Chain[List[T]]`, `Chain[T?]` or `Chain[List[T]<length: 0..10>]`) has no last instantiation either, so what destroying a value of it runs cannot be known: a function that owns one is `E-LIM-001` in both checkers, naming the same budget, where the drop analyses followed the instantiations without end; a derived comparison, ordering, hash or display of one is `E-LIM-001` too, and the type proves no such interface past the budget. The budget counts the instantiations of one declaration that grow along a path, so a written type, however deep it nests (`List[List[...]]` forty deep), never reaches it (D-2562, D-3051, for review). Every other walk of a type's parts at its type arguments stops at the same budget, so no check runs without end on such a type: an error payload's secrets, a derived default's or a constant's display's hand-written code, a request parameter's model, a hash key's interfaces and a callable's cleanup (D-3110). `where` follows the return type (and a `from` clause when present) and precedes `{` or `=>`. A generic body is checked once against its bounds; a use at a type that satisfies the bounds cannot fail to compile. Inside the body a `T` is ownership-bearing whatever it is instantiated at: a parameter `x: T` is a loan, so returning it, storing it or passing it to an `owned` position is judged as for any loan (7.5): the place needs a marker (`E-OWN-001`), `copy x` is allowed only with `T implements Copyable` (`E-OWN-002` without it), and a loaned `T` a call returns (`xs.get(0)` in `first[T]`) cannot be made owned at all without that bound (`E-OWN-002`), as 6.12 says a function that only takes `T` by loan never owns one (X-513; D-352). The native lowering gives a type parameter the Rust bounds its `where` clause names (`Copyable` is `Clone`, `Equatable` is `PartialEq`, `Comparable` adds `PartialOrd`, `Hashable` adds `Eq` and `Hash`, `Displayable` is the display trait, a program's interface is its trait) and no other, which is what makes a use at a type that satisfies the bounds build (X-515; D-396). Type arguments at a call are always inferred; there is no `f[Int](x)` syntax in v1 (a lowercase name followed by `[` is an index). A type argument is fixed by the call's arguments, or by the call's expected type: an annotated binding, a return, a parameter, the success type a `catch` recovers to, or the type a `match` or if-expression gives. An argument of the parameter's type fixes it; arguments that disagree are joined to their common type, two integer refinements of one base to the hull of their intervals and a narrower type to the wider one that contains it (`pick(small, big)` with `small: Int<0..3>` and `big: Int<0..9>` is an `Int<0..9>`), and are `E-TYP-040` when they have none; `null`, the absent case of any `T?`, fixes nothing (`orElse(null, 3)` is an `Int`). A parameter that only the arguments fix and that the result names inside a type argument takes an integer argument's base type, as an unannotated `let` widens its initialiser (5.1), the interval staying a fact of the argument: `List.of(i)` with `i: Int` known to be 4 is a `List[Int]`, not a `List[Int<4..4>]` that the invariance of type arguments (6.3) would set apart from `List[Int]`, and `List.of(small, big)` is a `List[Int]` too, a `List[Int<0..9>]` being written as the expected type (`let xs: List[Int<0..9>] = List.of(small, big)`); a result that is the parameter itself (`pick`, `T?`) keeps the argument's interval, since the value passes through. Where the call has an expected type, it fixes the parameters it names first and every argument is checked against them, which is how `let xs: List[dynamic Shape] = List.of(Circle(…), Square(…))` boxes each element as it is made; a parameter the expected type does not name is the arguments' alone (X-513, after the owner's answer to Q3 of the v0.1 plan). A generic class's constructor takes its type arguments from the written type, else from the expected type (`let p: Pair[Int, String] = Pair(a: 1, b: "x")`), and checks each argument against them (D-66). A call that leaves a type argument unfixed (`let names = List.default()`) is `E-TYP-160`, repaired by annotating the receiving binding. A member written on such a call's result (`Wiper.make(1).wipe2(editable xs)`, `Outcome.failure(e).isFailure()`, `mk().size`) is `E-TYP-160` at the member, since the member's signature, its failures and its result are unknown until the type arguments are; a binding of the value has its record at its initialiser, and a member of the binding adds none (D-2051; X-1311, for review). Static dispatch is the default and the backend monomorphises. Higher-kinded types, recursive associated types and overloading are not supported.

Inference against `dynamic I[T]` considers the complete instantiated interfaces an argument provides, including
inherited requirements (X-1137, for review). Distinct arguments of one interface are distinct candidates, whatever
their declaration order. Only a substitution shared by all candidates is inferred until another argument or the
expected result selects one. If distinct candidates still leave a type argument ambiguous, the call is
`E-TYP-160`; annotate an argument or the receiving binding to select its instantiation. Present injection into
an optional parameter infers from its inner type against a non-optional argument, while `null` still fixes nothing.

**Language 1.0 limit: no associated call on a type parameter (X-180).** Inside a generic body, a type parameter's associated functions cannot be called: `T.default()`, `T.fromText(text)`, `T.fromBytes(bytes)`, `T.from(source)` and an interface's own associated function (`T.create()`, also written with type arguments, `T[Int].create()`) are `E-TYP-170`, in a function, a method, a class's `cleanup`, field defaults and constants, and a parameter's default alike. Calling one needs the type argument at run time, which Language 1.0's VM and definitional interpreter do not carry; the full type-passing implementation lifts the limit in a later release. A generic body works with the values of `T` its caller passes: a value to fall back to, or a function that makes one (`make: fn() T`). Methods of `T`'s bounds with a receiver are unaffected (`value.label()` where `T implements Labelled`), and a concrete type's associated functions stay callable (`Point.fromText(text)`).

**Language 1.0 limit: a decoder names its whole type (X-1314, for review; D-1651).** A decoder (`fromText`, `fromBytes`, and `fromJson` where the class applies `JsonDeserialised`) on a generic type writes every type argument of that type: `List[Int].fromText(text)`, `FixedList[Int, 2].fromBytes(bytes)`, `Holder[String].fromJson(text)`. Decoding follows the type the decoder names, and every backend reads its arguments at run time, as for X-180, so `List.fromText(text)` is `E-TYP-160` (LANG-06-11) even where the expected type would fix the arguments, naming the form to write. A capacity in a written argument is its value, whatever its spelling (6.2), so `FixedList[Int, 0x2].fromText(text)` initialises a `FixedList[Int, 2]`.

**A type is written whole (X-1319, for review; D-2062, D-2080, D-2085).** Wherever a type is written (an annotation, a parameter, a result, a field, an alias, a function type, `dynamic I`, an `as` target, a declared conversion, an `implement` block, and each type argument of these and of an associated call, at every depth), a generic type is written with every type argument its declaration takes. `func size(xs: List) Int`, `let m: Map[String] = …`, and `List[List]` or `Map[String, List]` one level down, are `E-TYP-160` (LANG-06-11) at the type, whose message names the form to write (`List[T]`): a type with its arguments erased would be assignable to every instantiation and from it, so a `List[String]` could be read as a `List[Int]`. The record carries no correction object, since the arguments are the program's to choose. A type written with more arguments than its declaration takes (`List[String, Int]`, and `Int[String]`, whose declaration takes none) is `E-TYP-040`, and is read with the arguments it takes, so one record names the form. A type parameter takes none either: `T[String]`, and `Box[Int]` where `Box` is a type parameter of the enclosing declaration, is `E-TYP-040` ("gives T 1 type argument; it takes none"), not `T` with its arguments dropped (X-1335, for review). Only an associated call's or value's owner leaves the arguments it does not write to inference (`List.of(1)`, and `Array[Int<0..9>].filled(1)` where the expected type fixes the capacity, as above), a decoder excepted (above); each argument it writes is written whole (`Map[String, List].default()` is `E-TYP-160` at `List`), and it writes no more than its declaration takes. This holds inside a constant expression too: `const k: Int = Box.n` reads the constant of a generic `Box[T]` as a body does (X-1335).

The built-in interfaces in `fortis.prelude` are:

| Interface | Methods | Notes |
|---|---|---|
| `Equatable` | `pure func equals(self, other: Self) Bool` | `==` and `!=` require it |
| `Hashable` | `pure func hash(self, into: editable Hasher) Void` | requires `Equatable` |
| `Comparable` | `pure func compare(self, other: Self) Ordering` | `<` `<=` `>` `>=` require it; requires `Equatable` |
| `Displayable` | `pure func display(self, into: editable text.Builder) Void` | interpolation requires it |
| `Iterable[T, I]`, `Iterator[T]`, `Consumable[T, I]`, `Consumer[T]` | section 5.3 | read and consuming iteration |
| `Copyable` | structural; no methods | section 6.11 |
| `Shareable` | structural; no methods | section 12.7 |
| `Abandonable` | `func abandon(owned self) Void` | lets a linear value live across a cancellation point or an `or fail`; the unwind abandons it (12.4) |
| `Default` | `pure func default() Self` | associated function |
| `Encodable` | `pure func encode(self, into: editable Encoder) Void` | describes the value as a tree of fields, lists, scalars, optionals and variants; format-agnostic |
| `Decodable` | `try func decode(source: editable Decoder) Self` | the reverse, running refinements and nominal constructors; associated |
| `Codec` | bundle: `requires Encodable, Decodable` | `derive Codec` derives both |
| `Authority` | marker | implemented by capabilities and per-activation authorities (11.6) |
| `From[S]` (retired) | `func from(source: S) Self` | accepted in v0.1; its conversion is written `source as Self`, and `derive From[S]` is rewritten by `fortis fmt` to `derive convert from S` (6.13, X-552) |

There are no user-defined operators and no operator overloading: `Money + Money` is written `Money.add(a, b)`. A newtype over a number may derive its representation's arithmetic (6.9, X-1404); its operators are then the representation's, with the same meaning, proof and failures, and no user code runs for them. The operators `== != < <= > >=` dispatch to the built-in interfaces only: `==` and `!=` call the type's `equals` and `< <= > >=` its `compare`, on every backend, whether the implementation is hand-written or derived, and a `Map` or `Set` finds a key by the same `equals` and `hash` (X-516; D-84). A core type that implements `Equatable` or `Comparable` provides `equals` and `compare` as ordinary methods, callable directly (`"a".compare("b")`, `a.equals(b)`) and through a `where` bound, on every backend (X-516; D-85). `Hasher` has no members in Language 1.0, so a hand-written `hash` writes nothing and every value of the type hashes alike: the containers then decide by `equals` alone, and a hand-written `equals` is what `==`, a container lookup and a `where T implements Equatable` body call (X-516). The core types' orders are fixed, and `< <= > >=`, `compare`, a sorted container (`SortedSet`, an `OrderedMap` key) and `sortedBy`, `minBy` and `maxBy` all use the same one for every type the checkers call `Comparable`: the integer types and `Byte` by value, `Bool` with `false` first, `String`, `StringView` and `Scalar` by Unicode code point (the order of their UTF-8 bytes), `Decimal` by value (`1.0d` and `1.00d` are equal), and `Duration` and `Timestamp` by their signed nanosecond counts (D-1670). `Instant` is not `Comparable`: it has no count that every backend orders by, so `<` and `compare` on it are `E-TYP-040` (D-1896, X-1283, for review). Equality and hashing agree in the same way: a `Decimal` is equal to, and hashes as, every other spelling of its value, so `1.0d` and `1.00d`, or `-0d` and `0d`, are one key of a `Map`, `Set`, `FixedMap` or `OrderedMap` and one element of a codec's duplicate check, alone or inside a key's fields, payloads or optional, and the key a container keeps is the first one stored (D-1672).

A derivation may qualify its interface through a module import (`derive p.Codec`), with the identity of the
imported interface. An unrelated declaration with the same final name is not a built-in derivation (D-1208).

`derive` on a class or enum generates an implementation of `Equatable`, `Hashable`, `Comparable`, `Displayable`, `Encodable`, `Decodable` or `Codec` field-wise, and is accepted only when every field (or payload) implements the interface (`From[S]` and `Default` have their own rules; a derivation whose rule is not met is `E-TYP-090`); on a newtype, `derive` names only `Arithmetic`, the derivation of 6.9, since a newtype has its representation's interfaces already (X-1404); `derive Default` builds the value from each field's declared initialiser, falling back to the field type's `Default` only for fields without one, so a class whose fields all have initialisers derives `Default` regardless of their types. On a class it generates `Name.default()`, the interface's associated function, which takes no arguments: a class whose fields all start at a default is created without a hand-written constructor, and the header says so (X-345); a field that starts otherwise is written with its initialiser. Written without its call, `Name.default` is that function's value (`let make = HttpLimits.default`), which builds the value when it is called (X-516; D-170). A field with neither an initialiser nor a type that has `Default` (a class that does not derive or implement it, a capability, a refinement that excludes 0 or empty, an `Array`, or a type parameter, which a class has no `where` clause to require a default of) makes the derivation `E-TYP-090`, and so does `derive Default` on an enum, where nothing chooses the variant: an enum that has a default implements `Default` itself (D-242). A newtype's default is its representation's, so the rule looks through newtypes, at any depth; the containers are the prelude's, known by their declaration, so a class a program names `Array` is judged by what it declares. A default that contains itself has no end: a field without an initialiser whose type unfolds, through newtypes and classes that derive `Default`, back to a class or newtype whose default is being built (`type Wrap = Inner` with `class Inner derive Default { w: Wrap }`, two classes that hold each other, a class that holds itself) makes the derivation `E-TYP-090`, naming the cycle (D-335, D-336); an optional field (`null`), a collection (empty), an initialiser or a class that implements `Default` itself ends it. An `OrderedMap` field without an initialiser is empty: every backend builds an empty one, which is what X-345 waited for (D-1648). So is a `FixedList` or a `FixedMap` field, at the capacity its type names (X-1178). `Bool` (`false`), the unrefined integers (`0`), `Float` (`0.0`), `Duration` (`0s`), `String`, `Bytes`, `List`, `Map`, `OrderedMap`, `Set`, `FixedList`, `FixedMap` (empty) and `T?` (`null`) implement `Default`; a refined type does only when its refinement admits the representation's default; a class or enum that implements `Default` gives its own `default()`; `Encodable` and `Decodable` additionally require every field to be exported, so a class with private state writes `encode`/`decode` by hand or stays off the wire. A class that declares a method an interface would derive cannot also derive that interface (`E-MIX-001`). `Comparable` derivation orders by declaration order: a class compares its fields in order and the first difference decides, and an enum orders by variant declaration order first and, within one variant, by the payload's fields in order (X-516, after R5 of the v0.1 plan; D-54.1).

The retired generic method `func to[T](self) T where T implements From[Self]` remains accepted in v0.1, usable wherever the target type is already known (an argument, a return, a field initialiser, an annotated `let`): `Found(customer: customer.to())`. Where it is not known, write `customer as CustomerResponse`. The documented conversion is `source as Target` (6.13, X-475). `fortis fmt` rewrites the retired `to()` when its expected target is written in an argument parameter, return type, field type or annotated `let`; otherwise it keeps the call and prints a note (X-552).

A class or enum without type parameters may reach itself through a `List` or an optional, as a tree's node holds its children and a chain's node the next (`next: Node?`): every backend encodes and decodes it, from the canonical text and from bytes (D-2720, for review). Native code does not yet decode one that reaches itself through a generic class or enum (`children: List[Box[Tree]]`), and refuses to build it (`E-INT-001`; D-3050). Encodability is recursive: a derived `Encodable` requires every field type to be `Encodable`, so a class containing a `Secret[T]`, the Security kit's `PasswordHash` (v0.4 R8, X-993), or a resource cannot be derived, and the same holds for `Decodable`. A hand-written `encode` or `decode` does not change this, because every backend encodes a value by its fields: a class or enum that holds a `Secret[T]`, a `PasswordHash`, an authority, a loan, a closure, a `dynamic` value, a future, a task or another core type that is not `Encodable`, anywhere inside it and at any depth (through its fields, payloads, newtypes, optionals, tuples and containers), implements neither interface whatever it declares. It is not a log or observation field (13), a response body (Platform 4.5) or an argument for `where T implements Encodable`, and calling the canonical pair on it is `E-TYP-090` (D-1130). For the same reason a class or enum that implements `Encodable` or `Decodable` by hand holds only fields and payloads that implement it themselves, as a derived one does: one that holds a type that does not, such as a program's own class that implements no codec, which its author keeps off the wire, implements neither interface whatever it declares (D-3025). A derived codec is judged the same way at each use, with its type arguments: `Box[ApiKey]` of a `class Box[T] derive Codec` implements neither, and a generic body passes a value of its type parameter through a codec, a log field or a response body only under `where T implements Encodable` (D-3066). A derived `Displayable` shows its fields, so it holds only fields that are `Displayable` themselves: `ShowBox[PasswordHash]` is not `Displayable`, and its `display` is not called (D-3066). A `type` newtype implements `Encodable`/`Decodable` exactly when its representation does, encoding as that representation and decoding through `validate`. On top of the two interfaces the core defines one canonical pair that needs no format package, with these signatures in `fortis.prelude`: `pure func toBytes(self) Bytes` and `try func fromBytes(input: BytesView) Self` (deterministic, versioned binary, identical on every backend; the byte format is published with the conformance suite), and `pure func toText(self) String` and `try func fromText(input: StringView) Self` (canonical text: JSON with keys in declaration order, no insignificant whitespace). All four allocate; decoding follows the expected type and fails with `codec.invalid` (malformed input, a number RFC 8259 does not write among it: a leading zero as in `01` or `-00`, a plus sign, or a point or exponent without digits (D-1805); arrays and objects nested more than 128 deep (D-1162), a value that does not fit its type, a missing field that has neither an initialiser nor an optional type, trailing data) or `codec.unknown_field` (a text key the type does not declare), and a value outside a refinement or a newtype's refinement fails with that refinement's own failure, exactly as `validate` would (both formats, version 1, are published as `conformance/codec/FORMAT.md`; a nested optional `(T?)?` has no canonical form and is not `Encodable`). Calling the pair on a type that is not `Encodable`/`Decodable` is `E-TYP-090`. Named formats (`fortis.codec.json`, `…yaml`, `…csv`, `…toml`, `…msgpack`) consume the same tree and add their own methods through mixins: `JsonSerialised`, which requires `encode`, provides `toJson()`, and `JsonDeserialised`, which requires `decode`, provides `fromJson(input)`, so an output-only type takes just the first; `fromJson` is associated, which a mixin body cannot provide (9.6), so the toolchain provides both members on a class that applies the mixin, as the core provides the canonical pair, typed and run alike (`E-TYP-090` for a type that is not `Encodable` or `Decodable`; X-903). The four canonical operations `toText`, `fromText`, `toBytes` and `fromBytes` are never overridable: a type that derives or implements the corresponding `Encodable` or `Decodable` interface (including the `Codec` bundle) must not declare a member with that name, whether in its body, a mixin or an `implement` block (`E-MIX-001`, as for a derived member declared by hand; D-1211). This applies to a model's generated `Codec` too. A `PasswordHash` is not `Displayable`, including through a structural derivation. Only authenticated model-generated storage operations encode or decode it as its PHC string; this grants neither the hash nor a containing model a public codec (Platform 5.2). A password model retains every public generated model operation, from any module, including `find`, `where`, its query operations, `create`, `save`, `delete` and `createTable` (v0.4 R8, X-993; D-1235). Authored code cannot call a private generated storage helper or take its function value, including inside the model itself (`E-TYP-090`). `Displayable` stays separate from encoding: `${value}` is a human rendering and never the encoded record. `Secret[T]`, capabilities, loans, resources, closures, futures and tasks implement none of these.

A codec refinement failure carries the same `detail` on every backend (D-1218): `integer outside LO..HI`,
`string of N scalars outside LO..HI`, or `N elements outside LO..HI`. Bounds are inclusive and an absent
bound is empty. The detail contains the bounds and, for measured refinements, the count; it never contains
the decoded integer, string or collection contents. This applies to canonical text, binary and named formats.

A codec reads a JSON number of any size into a `Float` or a `Float32` as 6.5 rounds a literal, from the number's text and never from an integer value read first, the infinity of its sign past the type's range (`Float.fromText` of 400 nines is `Infinity`, and of `-0`, `-0.0` or `-0e0` negative zero, whose reciprocal is `-Infinity`; X-1339, for review; D-2156), and an integer type or a `Duration` refuses an integer it cannot hold, `codec.invalid` "N does not fit LO..HI" and `numeric.overflow` "duration out of range", however many digits it has. A `Timestamp` is a signed 64-bit count of nanoseconds, so text naming an instant after 2262-04-11T23:47:16.854775807Z or before 1677-09-21T00:12:43.145224192Z is `codec.invalid` "timestamp out of range", as in binary (X-1332, for review; D-2132, D-2135). A codec reads a `Decimal` from text with the one grammar of `as Decimal` (6.13), the text the value displays: `"+1"`, `".5"`, `"1."`, `"01.5"`, `"-0.0"` and `"1_0"` are `codec.invalid` on every backend, in canonical text, the JSON wire and request bodies (X-1188, for review; D-1689). In binary its coefficient takes up to 14 LEB128 groups and is at most 2^96 − 1, so every `Decimal` that encodes decodes (D-1686).

### 6.11 Trivial and copyable types

A **trivial** type is duplicated implicitly: assigning or passing a trivial value never needs an ownership marker. The set is closed:

| Trivial types |
|---|
| `Void`, `Never`, `Bool`, all integer types, `Float32`, `Float`, `Decimal`, `Byte`, `Scalar`, `Duration`, `Instant`, `Timestamp` |
| `type` newtypes over a trivial representation |
| enums whose payload fields are all trivial; `T?` where `T` is trivial |
| tuples and anonymous records all of whose fields are trivial |
| `trivial class Name { … }` — explicit opt-in; rejected if any field is non-trivial (`E-OWN-030`) |

Everything else is **ownership-bearing** and needs `copy`, `alias` or `move` when an existing place is assigned, returned or passed to an `owned` parameter. A class is ownership-bearing unless declared `trivial`, so adding a field to an ordinary class never changes the meaning of an assignment elsewhere.

A **copyable** type supports `copy`. The set is structural: trivials; `String`, `Bytes`, `BigInt`; `List`, `Array`, `Map`, `OrderedMap`, `Set`, `FixedList`, `FixedMap` with copyable elements; tuples and records all of whose fields are copyable; and classes, enums and newtypes all of whose fields, payloads or representation are copyable. **A generic class, enum or newtype is judged at each instantiation (X-1381; X-1179, D-548, D-2556):** its type parameters are replaced by the instantiation's type arguments before its fields are judged, so `Deque[Int]`, `SortedSet[String]` and `Pair[String, Int]` are copyable and `Deque[Shared[Int]]` is not. Inside a generic body a type parameter that a field still names after that replacement is the body's own, and is copyable only when the body's `where ... implements Copyable` bound says so: `copy q` for `q: Deque[U]` needs `U implements Copyable`, whatever the parameters are called (D-2560). A type that reaches the same instantiation again through its own fields, as `enum Tree { Leaf, Node(left: Tree, right: Tree) }` does, is not copyable, and neither is one whose instantiations grow along its fields past 6.10's budget of 32 (D-2561; X-1381). Every use of copyability takes this answer: `copy` (`E-OWN-002`), a `Copyable` bound at a call (`E-TYP-090`), `Array.filled`, a derived conversion and the `copy` a correction offers. Triviality stays a property of the declaration, so an assignment means what it meant. Not copyable: `Shared`, `Weak`, `Mutex`, atomics, loans and views, resources (the library's single-owner handles, whose end releases what they hold: `fortis.host`'s `File`, a `Scope`, a `RunningServer` and a test's `TestIssuer`, though they declare no fields that say so, and any class holding one; D-2984, D-3078, D-3113; the library's other handles, a `Client`, a `Mailer`, an `Outbox`, an `Issuer`, an `OpenIdProvider` and a `Tls`, are shared, and a copy is another owner of the same value on every backend; a `Secret[T]` keeps its value, so it is copyable exactly when `T` is, D-3115), `Future`, `Task`, `Outcome`, `Failure`, `Must`, closures. A linear type is never Copyable (6.12, 10.7; X-696): this exclusion applies before the structural rules, including a generic instantiation or aggregate containing a linear value. Neither `derive Copyable` nor a `Copyable` bound permits copying a linear value. `copy` is a compiler-generated field-wise duplicate; it cannot fail and never shares mutable state. A type that needs a fallible or custom duplication exposes an ordinary `try func clone(self) Self`. `copy` of a `String`, `List` or other heap-owning type allocates and is rejected inside `noalloc`. A library operation that makes copies of a value it only reads needs the same: `Array.filled(value)` makes one copy per element, so its element type must be copyable (`E-TYP-090`), which no linear type and no `dynamic I` is (D-1007, X-894). `List.at(i)` hands back an owned copy of the element it reads, so every call of `at` needs a copyable element type too (`E-TYP-090`; D-2980): a list of outcomes, failures, futures, `dynamic I` values, `Shared` handles, closures or any other type that is not copyable, or of a type parameter without `T implements Copyable`, is read by loan, with `get(i)` or with an index `xs[i]` proved in range (6.7). The copy is the element's `copy` on every backend, so a change to it never reaches the list, and a class's `cleanup` runs once for the copy and once for the element. Earlier toolchains accepted `at` at any element type, which let a function change its caller's element through a read loan on the interpreter and the VM, and gave one failure two dispositions; refusing it narrows what they accepted through 4.8's soundness exception, since this section always required a copyable type for a copy.

### 6.12 Linear types

A **linear** value must be consumed exactly once on every path. The linear types are `Outcome[T]`, `Failure`, `Future[T]`, `Task[T]`, the zero-sized witness `Must` (created by `Must.create()` and consumed only by `Must.discharge(move m)`, which a library uses as a private field to make a handle such as a transaction linear), `fn once` closures that capture one, and any type whose values can contain a linear value: `T?`, classes, enums, tuples, records and collections over a linear type. `pop()` and `Consumer.next()` on a linear element type therefore return a linear `T?`, which must be consumed with `match` or `??`, or tested for null: a condition that is exactly `x == null` or `x != null` (or `null == x`, `null != x`), where `x` is a local binding of a linear optional, consumes `x` on the path where it is null, since it holds nothing there, and the present path consumes the narrowed value as usual, so `if older != null { move older.abandon() }` consumes `older` on both paths (Q58, the owner's decision of 9 December 2026; X-1400); `Iterator.next()` only loans the element, leaving the obligation in the collection. A type parameter is non-linear unless declared `T: linear`. The bound matters only where the function *holds* a `T` by value (an `owned T` parameter, a local, a field, a return): such a function cannot be instantiated with a linear type unless it says `T: linear` and consumes the value (`E-OBL-003`, X-519). A user generic type (class or enum) may be instantiated at a linear argument only if its corresponding parameter declares `T: linear` (`E-OBL-003`). Its members (associated functions, methods, constructors and variants) are judged as generic functions are, the owner's type parameters counting as their own against the owner's `T: linear`: a call, a constructor expression (a temporary included) or a function value that fixes the owner's `T` at a linear type is `E-OBL-003` where the member holds that `T` by value (an `owned` parameter, its result, as a constructor's is, a callback's result, or an `editable` parameter that holds it; 10.7), written (`Wiper[Outcome[Int]].wipe(editable xs)`) or inferred (`Wiper.wipe(editable xs)`). A member that only lends `T`, or never names it, leaves the judgement to the value that holds one (D-2010; X-1305, for review). A class or enum writes the bound in a `where` clause at the end of its head, before its body, as a function does (`class Bin[T] where T: linear { … }`, X-611); this clause on a class or enum accepts linear bounds only. This applies to explicit and inferred arguments, including those inferred from a later use or passed through a generic function. Its fields, payloads and representation are substituted before judging linearity, so an instantiation holding a linear value is itself linear; bodies under `T: linear` must consume what they own (10.7). A function that only takes `T` by loan (`x: T` or `x: editable T`) never owns one, so it may be instantiated with a linear type freely; the obligation stays with the caller. For the same reason it cannot return, store or give away the `T` it was lent: a `T` is ownership-bearing in every generic body, and only `copy x` with `T implements Copyable` makes an owned one (6.10, X-513; D-352). The consuming operations are listed per type in sections 10 and 12. Dropping a linear value at block exit, overwriting it by assignment or `discard`ing it is an error (`E-OBL-001`), with the single exception for cold futures in 12.3. `Shared[T]`, `Weak[T]` and `Mutex[T]` never hand their value back to be consumed (a shared value has several owners, and a mutex always holds one), so their `T` is not `T: linear`: instantiating one with a linear type, as `Shared.create(op)` for a linear `op` or a `Weak[OP]` parameter does, is `E-OBL-003` (12.7; X-868). A `dynamic I` is not linear either, so converting a linear value to one, at any position, is `E-OBL-003` (9.5; X-880).

### 6.13 Conversions

One operator converts a value from one type to another: `expression as Type` (X-475). It binds tighter than the arithmetic and comparison operators (5.6), so `a as Decimal * b` is `(a as Decimal) * b`, and it chains left to right: `n as Int as Decimal` widens, then converts. The target is a type name, with a module alias, type arguments or a refinement where the type has them; a `<` directly after it opens a refinement, so a converted value is compared in parentheses, `(a as Decimal) < b`.

The HTTP kit also admits a string literal where `LocalPath` is expected when the checker proves the local-path
rule of Platform 4.1 (X-997); constructing its owned path allocates. Other expressions use the fallible `LocalPath.parse`; an unproved literal is
`E-TYP-040` with that correction. This conversion does not apply to another declaration named `LocalPath`.

**Resolution is static.** `x as T` names exactly one conversion for the pair (the type of `x`, `T`): a row of the table below for two built-in types, or, for a base type into a refinement of it, the conversion that `validate` spells (6.3). A pair with no conversion is rejected at the `as` (`E-TYP-180`, naming the pair), including a pair that could be reached through a third type: conversions never chain by search, so `s as Decimal` for a `Scalar` is rejected although `Scalar` converts to `Int` and `Int` to `Decimal`. An identity conversion, `x as T` where `x` already has type `T`, says nothing and is rejected too (`E-TYP-181`); so is a refinement to its base or to a wider refinement, which is a subtype already (6.3). A refinement is judged by the operand's declared type, the type of its binding, parameter or field: a place declared within the target is `E-TYP-181`. Where only the interval rules of 6.3 put the value within the target (a place they narrowed, arithmetic, a call), the conversion is accepted and never fails: it keeps its type `Outcome[T]`, and is reported with the warning `E-REF-004`, whose correction removes `as T` and the handling of its outcome where a handler handles it directly; `fortis fmt` applies it (X-1402). Nothing is resolved at run time. For a newtype, `as` uses only the representation rows below; a newtype declares no conversion members. For classes and enums, it resolves to the conversion the source or target declares or explicitly derives (below); a pair nothing declares is `E-TYP-180` like any other. The retired `From[S]` and `to()` spellings remain accepted in v0.1 and use the same declared pairs (X-475, X-551, X-552).

**Total and fallible.** A conversion that cannot lose information is **total** and has type `T`. One that could lose information is **fallible**, has type `Outcome[T]` and fails exactly when it would lose information; it is handled on the line like any outcome (`or fail`, `or recover`, `catch`, `match`; 10.2), and left unhandled it is caught by the outcome rules (an `Outcome` dropped is `E-OBL-001`, one used as a `T` is `E-TYP-040`). Nothing rounds: a conversion that would need a rounding choice is not a conversion but a named function with the choice written, `Decimal.fromFloat(x, scale, mode)` (6.5), so `f as Int` and `f as Decimal` for a `Float` are rejected (`E-TYP-180`) naming it.

**Built-in types convert automatically.** The table is the whole of what converts without a declaration:

| From | To | Kind |
|---|---|---|
| an integer type | an integer type whose range contains its own (`Int8` to `Int`, `UInt8` to `Int16`) | total |
| an integer type | an integer type whose range does not contain its own (`Int` to `Int8`, `Int` to `UInt`, `UInt64` to `Int`) | fallible: `conversion.out_of_range` |
| an integer type | `Decimal` | total |
| `Decimal` | an integer type | fallible: `conversion.not_integral` for a fractional part, `conversion.out_of_range` beyond the type |
| `Int32` and the smaller integer types | `Float` | total: every value is exactly representable |
| `Int`, `Int64`, `UInt`, `UInt64` | `Float` | fallible: `conversion.not_exact` when the value is not exactly representable |
| `Float`, `Float32` | an integer type, `Decimal` | no conversion: rounding is a choice, and `Decimal.fromFloat(x, scale, mode)` writes it |
| the integer types, `Decimal`, `Bool`, `Scalar`, `Float`, `Float32` | `String` | total: the canonical text, what `Displayable` prints (allocates) |
| `String`, `StringView` | an integer type, `Decimal`, `Bool` | fallible: `conversion.parse` for any text but the canonical form, `conversion.out_of_range` for an integer beyond the type |
| `StringView` | `String` | total: an owned copy (allocates) |
| `Bytes`, `BytesView` | `String` | fallible: `conversion.not_utf8` at the first byte that is not UTF-8 (allocates) |
| `String`, `StringView` | `Bytes` | total: the UTF-8 bytes (allocates) |
| `Scalar` | `Int` | total (`Byte` to `Int` is a widening above) |
| `Int` | `Scalar` | fallible: `conversion.out_of_range` for a surrogate or a value above U+10FFFF |
| a base type | a refinement of it (`n as Int<0..100>`) | fallible: `refinement.out_of_range`, the conversion `T.validate(x)` spells (6.3) |
| a base type | a newtype of it (`raw as Pence`) | total when the representation is proved; otherwise fallible: `refinement.out_of_range` (6.9, X-552) |
| a newtype | its representation (`p as Int`) | total; preserves the representation refinement; visible only in its declaring module, otherwise `E-NAM-004` (6.9, X-552) |
| a refinement | its base or a wider refinement | not a conversion: a structural subtype, free (6.3); `E-TYP-181` |

**A refined value of another integer type (D-2960).** A refined integer converts to another integer type as its interval allows, not its base: `Int<0..200>` widens to `UInt8` without an operation, as the first row says, since `UInt8`'s range contains `[0, 200]`, and so does a place whose facts (6.3) put it within that range, `a` after `if a <= 255`. One whose interval the range does not contain, an `Int<0..1000>` or an `Int<-5..5>` where a `UInt8` is expected, converts only with `as` (the second row), at an argument, an initialiser, an assigned or returned value and a field alike, and wherever it stands inside one: an optional's value, a tuple's element, a record's or a class's field, a list's element; anywhere else it is `E-TYP-040`, and in a `try` function the record's correction writes `a as UInt8 or fail`. Fortis 1.0 accepted such a value, which the interpreter and the VM then held outside its type (a `UInt8` of 500) and native code refused to build; refusing it is a soundness fix that 4.8 allows, the integrator's decision applying the owner's ruling of 9 December 2026 on D-2516.

Two names of one type (`Int` and `Int64`, `UInt` and `UInt64`, `Byte` and `UInt8`; 6.2) are the identity. Text parsing consumes the whole input, using ASCII digits only, without trimming whitespace on either side (including a final line feed), digit separators, exponents or literal suffixes (X-690). The canonical text of an integer has no leading zeros, no `+` and no sign on zero; a `Decimal`'s has exactly its scale's fractional digits and no negative zero (6.5); a `Bool`'s is `true` or `false`. The sized integer types have no other operations yet (6.4); their conversions are these rows all the same, since they are widening and narrowing only.

A canonical integer of any digit count beyond the target range fails with `conversion.out_of_range`, never `conversion.parse`. In its payload, `value` is the integer if it fits a signed 128-bit value, otherwise its exact canonical text; no digits are discarded (X-690). A Decimal text whose coefficient or scale exceeds 6.5's limits is canonical for no Decimal and fails with `conversion.parse`. The table provides no text conversion to `Float`, `Float32` or `BigInt`; `String` and `StringView` also convert directly to a refined integer (X-784): `text as Int<1..maxQuantity> or fail` first parses to the target base, then validates the refinement. Invalid text keeps `conversion.parse`, a canonical integer beyond the base keeps `conversion.out_of_range`, and a base value outside the refinement keeps `refinement.out_of_range`, with the same payloads as the two explicit steps. Bounds remain compile-time constants under 6.3. This is one built-in conversion, not general conversion chaining.

**Failures.** A fallible built-in conversion fails with one of five codes, each with a payload the backends build alike: `conversion.out_of_range` (`value`, `low`, `high`), `conversion.not_integral` (`value`, the Decimal's text), `conversion.not_exact` (`value`), `conversion.parse` (`text`) and `conversion.not_utf8` (`position`, the first byte that is not UTF-8). Each code is a failure kind of the prelude (10.3; X-1401): `ConversionOutOfRange`, `ConversionNotIntegral` (binding `value`), `ConversionNotExact`, `ConversionParse` (binding `text`) and `ConversionNotUtf8` (binding `position`); `refinement.out_of_range`, which a conversion into a refinement or a newtype fails with, is `RefinementOutOfRange`. A fallible built-in conversion's failure set is closed, its row's kinds (8.1; X-1401), so `fails ConversionParse, ConversionOutOfRange` states what `text as Int or fail` lets through; a conversion a type declares keeps an open set:

| Conversion | Kinds |
|---|---|
| an integer type to one whose range does not contain its own; `Int` to `Scalar` | `ConversionOutOfRange` |
| `Decimal` to an integer type | `ConversionNotIntegral`, `ConversionOutOfRange` |
| `Int`, `Int64`, `UInt`, `UInt64` to `Float` | `ConversionNotExact` |
| `String`, `StringView` to an integer type | `ConversionParse`, `ConversionOutOfRange` |
| `String`, `StringView` to a refined integer type | `ConversionParse`, `ConversionOutOfRange`, `RefinementOutOfRange` |
| `String`, `StringView` to `Decimal`, `Bool`, or an enum that derives `convert from String` | `ConversionParse` |
| `Bytes`, `BytesView` to `String` | `ConversionNotUtf8` |
| a base type to a refinement of it or to a newtype of it, and `T.validate(x)` | `RefinementOutOfRange` |

**The operand.** `x as T` passes `x` as a call passes an argument to a parameter taken by read loan (5.7, 7.5): a bare ownership-bearing place is loaned for the conversion and the loan ends when it returns, `move x as T` moves the value in, and `copy x as T` converts a copy. A declared conversion whose head writes `owned` takes the value itself, and its use site writes `move x as T` (below). A conversion into a new `String` or `Bytes` allocates and is rejected in `noalloc` code (6.6); a declared conversion contributes the effects its body has, as a call contributes its callee's (11.3).

```fortis
// accept
try func parsePercent(text: StringView) Int<0..100> {
  let n = text as Int or fail                // fallible: the canonical text of an Int, or conversion.parse
  return n as Int<0..100> or fail            // fallible: the refinement, or refinement.out_of_range
}

func label(count: Int8, price: Decimal) String {
  let total = count as Decimal               // total: an integer widens into a Decimal
  return "${count as String} of ${price} is ${total}"
}
```

```fortis
// reject: E-TYP-180, E-TYP-181 (at the marked lines)
import fortis.text { Scalar }

func wrong(f: Float, n: Int, s: Scalar) Int {
  let rounded = f as Int                     // reject: E-TYP-180 — rounding is a choice: Decimal.fromFloat(f, 0, HalfEven)
  let same = n as Int                        // reject: E-TYP-181 — n is already an Int
  let d = s as Decimal                       // reject: E-TYP-180 — no row for the pair: Scalar to Int to Decimal is not searched
  return n
}
```

**Custom types convert by declaration.** Nothing converts a class or an enum value automatically: its type declares the conversions it takes part in as members, and the head is the what, the body the how (X-475, X-551). `convert to T` converts a value of the declaring type into a `T`; `convert from S(s)` converts an `S`, named `s`, into a value of the declaring type. `try` makes the conversion fallible: its body may `fail`, and `x as T` has type `Outcome[T]`, handled on the line like any outcome. The body is a method body: effects, ownership, `try` and obligations are checked as for a method (11.3, 7.9, 10.2), and every `return` gives the target type, which is the declaring type for `convert from`. `self` (or `s`) is a read loan of the source unless the head writes `owned self` / `owned s`; then the conversion consumes the value and the use site writes `move x as T`: a bare ownership-bearing place is `E-OWN-001`, and `copy x as T` converts a copy. A member is visible as a method is: `export convert …` resolves wherever the type is visible, and a member without `export` resolves only inside its own module, so the pair has no conversion elsewhere (`E-TYP-180`).

```fortis
// accept
class Celsius {
  degrees: Float

  export convert to Fahrenheit {
    return Fahrenheit(degrees: self.degrees * 9.0 / 5.0 + 32.0)
  }
  export convert from Fahrenheit(f) {
    return Celsius(degrees: (f.degrees - 32.0) * 5.0 / 9.0)
  }
}

class Fahrenheit {
  degrees: Float
}

class Buffer {
  bytes: Bytes

  export try convert to Text(owned self) {
    return Text(body: self.bytes as String or fail)
  }
}

class Text {
  body: String
}

class Score {
  points: Int

  export try convert to Int8 {
    return self.points as Int8 or fail       // fallible: conversion.out_of_range beyond the type
  }
}

try func showAll(c: Celsius, f: Fahrenheit, points: Int) String {
  let hot = c as Fahrenheit                  // total: the member on Celsius; `c` is loaned for it
  let cold = f as Celsius                    // total: the member `convert from Fahrenheit` on Celsius
  let text = Buffer(bytes: "hi" as Bytes) as Text or fail   // consuming: the temporary is moved in
  let small = Score(points: points) as Int8 or fail         // fallible: handled on the line
  return "${hot.degrees}/${cold.degrees}/${text.body}/${small as String}"
}
```

**Declared conversions from text (X-676, D-421).** A member `convert from String(s)` also supplies the pair from `StringView`, including a string literal; `convert from StringView(s)` also supplies the pair from `String`. These are two exact source pairs of the one member, as for an enum's text derivation, never a search through a third type. A read parameter borrows the text for the call without allocating. If the parameter is `owned String`, a view or literal is copied into a new owned `String` before the call; that copy allocates, contributes `alloc` and leaves the source view usable. An existing `String` still needs `move` or `copy` when the member takes ownership. A `StringView` parameter remains a view of the source, under the ordinary loan and escape rules (7.6). The two text names are their built-in identities: a program's class named `String` gets no extra pair. Declaring members for both text sources duplicates both pairs and is `E-TYP-182`; combining a member with the enum derivation is rejected for the same reason.

**Retired spellings and explicit derivation (X-552).** `From[S]`, `T.from(x)` through that interface, `to()`, `derive From[S]`, `String.from(view)` and `T.validate(x)` remain accepted in v0.1. Their documented replacements are `x as T`, `view as String` and `derive convert from S`. A legacy `From[S]` implementation supplies the same conversion pair as a declared total borrowed `convert from S`; it participates in the same coherence checks. `fortis fmt` resolves each rewritten declaration and call by identity, leaves an unrelated associated function named `from` or `validate` alone, and preserves grouping and evaluation order. Where `to()` has no written expected target it is kept with a note; an inferred generic type argument does not supply a written target. A retired `validate` call still returns an outcome even when its argument is proved; a directly enclosing failure handler is removed only when the formatter proves that this call always succeeds, preserving operand evaluation and comments (X-677, D-509). In an outcome-valued position, when the newtype conversion is total, its rewrite is `Outcome.success(x as T)`, preserving a stored outcome, a match or an explicit handler (X-553). A refinement already proved needs no conversion, so its corresponding rewrite is `Outcome.success(x)`. `String.from(s)` where `s` is already an owned `String` copies through a view loan; its rewrite is `copy s` for a place, since `s as String` would be an identity, or the owned temporary itself. When a copied operand is an arbitrary borrowed expression, the formatter may bind it through a fresh typed inline function, evaluating it once before copying the borrowed place (X-553).

`class Target derive convert from Source` opts into a total borrowed field-wise conversion. Every target field must have a visible source field of the same name, with an equal type or a declared or built-in total borrowed conversion to the target field type, and the source field must be `Copyable`. The fields are copied and converted in target declaration order. A missing or private field, a non-`Copyable` field, a fallible or consuming field conversion, or a non-class source or target makes this field-wise derivation `E-TYP-090`. The enum text derivation below is the sole exception. A fallible field conversion needs an explicit `try convert from` body that handles its outcome. This is the narrowest total reading of the retired `derive From[S]` rule, whose result is `Self`, never an outcome. The generated conversion has the target type's visibility and participates in the one-pair rule; a second declaration of the pair is `E-TYP-182`. No field-wise conversion exists without an explicit derivation or member. Generic classes retain their retired `From[S]` implementations and `derive From[S]` declarations in v0.1; `derive convert from S` has the same allowance (X-555). The written target arguments substitute into the declared source and field types before the pair is matched. The derivation is checked for all its declared arguments, using its ordinary bounds; it does not add a generic explicit `convert` member.

**Enums from text (X-630, X-631).** A non-generic enum with no payload in any variant may declare `derive convert from String`. It generates two fallible borrowed pairs, (`String`, the enum) and (`StringView`, the enum), each returning `Outcome[Enum]`. These are exact pairs, not a search through an intermediate view; they accept read loans of their source and a string literal uses the `StringView` pair. A view returned by `trim()` works like any other view. The conversion matches the whole text against a variant's name, ignoring ASCII case (`A` to `Z` against `a` to `z`) and comparing every other scalar exactly. It does not trim. Failure is `conversion.parse`, retaining its `text` field and adding `variants`, owned text listing the declared variant names in declaration order, separated by `, `. Existing numeric and Boolean parse failures keep their existing payload. The payload owns its text and names, so the outcome keeps no source loan. Two names equal under this ASCII comparison, a payload variant, a generic enum, or any other source type makes the derivation `E-TYP-090`. A class still uses the total field-wise rule and cannot derive this text conversion. Both generated pairs have the enum's visibility and obey the one-pair rule: a hand-written member for either pair is `E-TYP-182`. No reverse conversion is generated; `Displayable` still supplies interpolation. The formatter preserves the explicit derivation.

**One conversion per pair, declared by an owner.** Two conversions declared for one pair — a `convert to T` on the source and a `convert from S` on the target, or two members for one pair — are rejected where they are declared and at an `as` that would have to choose between them (`E-TYP-182`). A member for a pair the built-in table already decides — a row of it, two names of one range, or the identity — duplicates the table and is rejected (`E-TYP-183`): the pair converts without a declaration, or, for the identity, does not convert at all. A pair is keyed by the whole type, as `implement` coherence keys its pairs (9.5): `Box[Int]` and `Box[String]` are two pairs, and two modules' types of one name are two types. Coherence is the member's placement: a conversion lives in the body of the pair's source (`convert to`) or target (`convert from`), so the module that declares it owns one side of the pair, and a pair of two foreign types has no body to hold a member and cannot be declared. A generic class or enum declares no `convert` member (`E-TYP-184`): a pair is a pair of whole types, and an instantiation's member would need the type argument at run time, as an `implement` block for one would (X-180). A newtype declares none either — it has no body to hold one, X-180's exclusion stands, and its conversions are the built-in table's; the other type a member names is a nominal type, never a refinement, since a refinement target stays the table's `validate` row (`E-TYP-184`).

```fortis
// reject: E-TYP-182, E-TYP-183, E-TYP-184 (at the marked lines)
class Celsius {
  degrees: Int

  export convert to Fahrenheit {
    return Fahrenheit(degrees: self.degrees)
  }
  export convert to Celsius {                // reject: E-TYP-183 — the pair is the identity: the table already decides it
    return Celsius(degrees: 0)
  }
}

class Fahrenheit {
  degrees: Int

  export convert from Celsius(c) {           // reject: E-TYP-182 — (Celsius, Fahrenheit) is declared twice
    return Fahrenheit(degrees: c.degrees)
  }
}

class Pair[T] {
  first: T
  second: T

  export convert to Text {                   // reject: E-TYP-184 — a generic class declares no convert member
    return Text(body: "")
  }
}

class Text {
  body: String
}
```

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-06-01 | Nominal identity MUST survive calls, storage, serialization and FFI. (old TYP-001) | Wrong-id compile-fail and decoder tests. |
| LANG-06-02 | Refinement subtyping MUST be structural as in 6.3; the interval domain MUST be implemented exactly as listed, with no additional inference. (old TYP-004) | Accept/reject interval corpus; definitional-interpreter agreement. |
| LANG-06-03 | Untrusted values MUST pass the checked `as` conversion (also spelled `validate` in v0.1) before holding a refined or nominal type. (old TYP-002) | Boundary corpus. |
| LANG-06-04 | Integer, `Decimal` and listed float operations MUST agree bit-exactly across VM and native; a checked operator MUST fail as its checked function fails, at the same operation, on every backend (X-345). (old TYP-003) | Differential numeric corpus; checked-operator corpus. |
| LANG-06-05 | Float operators MUST be total and strict IEEE; float refinements MUST be rejected. | Float corpus. |
| LANG-06-06 | `Map`/`Set` keys MUST implement Hashable and Equatable, and iteration MUST be deterministic per build. | Static checking and repeated-run tests. |
| LANG-06-07 | The trivial and copyable sets MUST be exactly those of 6.11. | Marker-required negative corpus per type. |
| LANG-06-08 | Optionality, `Bool` and `Outcome` MUST NOT convert into one another. (old TYP-006) | Three-outcome suite. |
| LANG-06-09 | Linear values MUST be consumed exactly once. | Drop/overwrite/discard negative corpus. |
| LANG-06-10 | Coherence: an implementation of an interface for a type MUST live in the package that defines one of them; overlaps MUST be rejected. | Orphan/overlap corpus. |
| LANG-06-11 | A call whose type arguments are fixed neither by its arguments nor by its expected type MUST be rejected (`E-TYP-160`), as MUST a decoder on a generic type that leaves its type arguments unwritten (D-1651, X-1314), and a generic type written without every type argument its declaration takes, wherever a type is written and at every depth (D-2062, X-1319). | Uninferred/inferred corpus; checker agreement. |
| LANG-06-12 | In Language 1.0, an associated call on a type parameter (`T.member(...)`) MUST be rejected (`E-TYP-170`), and a call of a method of `T`'s interface bound on a value of `T` MUST run on every backend (X-180). | Rejection corpus; generic-bound execution on three backends. |
| LANG-06-13 | In Language 1.0, an `implement` block's target MUST be a non-generic class or enum the program declares; a core type, a newtype, a generic class or enum or any other type MUST be rejected (`E-TYP-171`), and an accepted block MUST behave as its target listing the interface (X-180). | Rejection corpus; implement-block execution on three backends. |
| LANG-06-14 | `x as T` MUST resolve at compile time to exactly one conversion for the pair, a row of 6.13 or a declared one, else be rejected (`E-TYP-180`); an identity MUST be rejected (`E-TYP-181`); a built-in conversion MUST be total or fail exactly as 6.13 lists, alike on every backend; a newtype unwrap MUST retain its representation refinement and MUST be rejected outside its declaring module (`E-NAM-004`, X-475, X-552). | Conversion corpus; execute fixtures on every backend; checker agreement. |
| LANG-06-15 | A class or enum MUST declare or explicitly derive its conversions, one per pair, keyed by the whole type; the retired `From[S]` declaration remains accepted in v0.1 (X-552): a pair declared twice MUST be rejected (`E-TYP-182`), a member for a pair the built-in table decides MUST be rejected (`E-TYP-183`), and a generic class or enum and a newtype MUST have no `convert` member (`E-TYP-184`); the body MUST be checked as a method body whose return type is the target or the declaring type, a consuming member MUST take `move x as T`, and an accepted member MUST run alike on every backend (X-475, X-551). | Conversion-member corpus; execute fixtures on every backend; checker agreement. |
| LANG-06-16 | The functional methods of `List`, `ListView`, `Map`, `Set`, `T?` and `Outcome[T]` (6.7, 6.8, 10.2) MUST take the callback types their signatures state: a `pure fn` where the method only computes (`E-TYP-040` for a lambda that does not qualify), a `fn mut` for `each`, an outcome-returning function for the `try` methods; a method that returns elements MUST require `Copyable`; and a `pure` function MUST NOT call `each` or `tryEach` (`E-EFF-001`). Every backend MUST run them with the same results and the same order of visits. | Accept and reject fixtures per method; execute fixtures on the interpreter, the VM and native. |
| LANG-06-17 | A newtype MUST have arithmetic operators only when it derives `Arithmetic` (`E-TYP-040` otherwise), and only those of 6.9's table, each the representation's operation followed, where its result is the newtype, by the newtype's construction: proved (`E-REF-002`, `E-REF-001`) or, in a checked region, checked (`numeric.*`, `refinement.out_of_range`); the derivation MUST be refused on any representation that is not an integer type, a refinement of one, `Decimal`, `Float` or `Float32`, and a newtype's `derive` MUST name nothing but `Arithmetic` (`E-TYP-090`; X-1404). | Accept, reject and execute corpus on the interpreter, the VM and native code; both checkers give the same records. |

## 7. Ownership

### 7.1 The judgement

Every expression is checked under an environment Γ that records, for each binding: its type, whether it is mutable, whether it currently owns a value (or has been moved out), and the set of active loans on it. The judgement is

`Γ ⊢ e : τ ▷ L, E, O`

where `L` is the set of loans the expression creates, `E` its effect set (section 11) and `O` the linear obligations it leaves open (section 10). A statement transforms Γ to Γ′. The rules below define `L`; the remaining components are defined in their own sections. The checker is a finite dataflow analysis over the function's control-flow graph with the join rules stated in each section; it does not call a solver.

### 7.2 Places and owners

A **place** is a path that denotes storage:

| Place form | Example |
|---|---|
| a binding | `invoice` |
| a field path rooted in a binding or `self`, a tuple's element included, which a marker writes with brackets (D-1593) | `invoice.lines`, `self.status`, `pair.0` (`copy pair[0]`) |
| a `List`, `Array` or `FixedList` element with a literal index (X-711) | `grid[3]` |
| such an element at a variable index, whose index is a binding's name, where a marker is written on it or asked of it (X-1380; D-2545) | `alias ts[i]` |

A constant is an immutable place: a module's `name` (`boxes.name` through its module's alias), and a class's or an enum's `Type.name` (9.3). Each read of it is its own value (5.1), and a write through it, an `editable` receiver, argument or loan, and a transfer without a marker are `E-OWN-001`, as for a `let` binding. A marker takes a place rooted in a binding or `self`, so `copy h` and `copy boxes.h` are written but `copy Box.h` is not: an owned copy of an associated constant is made through a module constant naming it (`const h = Box.h`, then `copy h`), and its `E-OWN-001` record carries no correction (X-1333, for review). Nothing else is a place: call results, `a ?? b` and literals are values, and so is `list[i]` with an index that is not a binding's name or a literal (`ts[i + 1]`), whose marker needs the index bound first (`let j = i + 1`, then `alias ts[j]`). A marker (`copy`, `alias`, `move`, `editable`) is applied to a place. Partial moves are not supported: `move invoice.lines` out of a binding that still owns `invoice` is rejected (`E-OWN-040`); move the whole binding or restructure.

A binding **owns** the value it was initialised with until the value is moved out. A `let` binding that owns an ownership-bearing value drops it at block exit unless it has been moved. Parameters are bindings that cannot be reassigned; an `owned` parameter owns its argument, a plain or `editable` parameter holds a loan.

### 7.3 Loans

A **loan** is a read-only (`alias`) or exclusive (`editable`) reference to a place. Loans are lexical:

- A loan created by `let r = alias p` or `let r = editable p` is held by `r` and lasts until the end of the block that declares `r`.
- A loan activated for a synchronous call's argument or receiver ends when the call returns, unless the result carries it (5.7). A loan taken by a comparison, an interpolation or a `capture` ends with the statement; one taken by a `for` header lasts for the whole loop.
- A loan activated for an argument of an `async` call is **held by the future** the call returns, exactly like a `from` result: it lasts until that future completes or is discarded, which is what lets a launched task keep using a borrowed `net` after the launch statement has ended (12.3, 12.5).
- A loan returned from a call with a `from` clause is held by whatever binding receives the result and lasts as that binding's loan. So is a loan the result holds inside an optional, a tuple or a record (`xs.get(0)` is `(alias T from self)?`), whether the binding receives it by `let`, by assignment (then until the end of the assigned binding's block), by `move` of another binding that holds it, inside a tuple or record literal, or through a `??` whose present side lends; a loan of a trivial value is that value and holds nothing (D-348). The kept loan has the mode the result declares, so `editable cursor.next()` leaves a read loan of what the cursor lends, and the cursor may be advanced while the item lives.
- A loan captured by a closure lasts as long as the closure binding.

A consuming `match move p` transfers the loans held inside `p` to its arm bindings (X-802). The consumed
binding no longer holds them. Each arm holds its payload loans until the arm ends; a loan passed to another
binding or given as the match result keeps its origin and the receiving binding's region. Consuming the
scrutinee never ends a loan that another live binding holds. A value arm's `give` also ends that arm's
payload scope: each owned payload that was not handed onward is destroyed there, and a loan destroys nothing
(7.9, X-802).

There is no non-lexical lifetime shortening. To end a loan early, close the block: `{ let r = alias p … }`.

An expected optional, tuple or record type checks ownership at each corresponding constituent (X-754).
A constituent declared as a loan may receive a loan; this does not permit a loan in an owned constituent beside
it. Reassignment and return preserve every retained loan's origin and region, including through nested aggregates.
An existing ownership-bearing place supplied to an owned constituent still needs `move` or, when Copyable,
`copy` (7.5); constructing the aggregate does not transfer that place implicitly (`E-OWN-001`, X-754).
An aggregate's owned constituent cannot instead satisfy a declared loan constituent, including after the
aggregate has been bound or moved (`E-OWN-051`). Aggregate elements follow the same marker rule as a binding's
initialiser; a named function declaration still supplies a function value without owning a local place.

**Loans through loans.** A binding that holds a loan (an `editable` or plain parameter, or a `let r = alias p` / `let r = editable p`) is a *path* to the owner, and every loan is recorded against the owner, not the path. Accessing a place through a loan-holding binding creates a **child loan** of the same owner with these rules:

- A read child of a read parent is a read loan; a read child of an exclusive parent is a read loan that **freezes** the parent (the parent may be read but not written or exclusively re-loaned) until the child ends.
- An exclusive child requires an exclusive parent and **suspends** the parent (no access through the parent at all) until the child ends. A child held by a binding ends with that binding's block; a child created for a synchronous call ends when the call returns unless the result carries it (5.7); a child taken for an `async` call is carried by its future.
- A parent cannot be moved, reassigned or dropped while any child is live; a loan-holding binding cannot be reassigned at all. That is a binding this paragraph names, one that holds a loan whole and is a path to the owner: a parameter, `let r = alias p`, `let r = editable p`, or a binding that receives a `from` result that is itself a loan. A `let mut` binding that receives a loan inside an optional, a tuple or a record (`let mut t = xs.get(0)`) is not a path to the owner, and may be reassigned: the new value's loans replace the old ones at the assignment, and the old value is not destroyed (7.9). After `t = xs.get(1)` the list is lent to `t` until the end of `t`'s block; after `t = null`, `t` lends nothing. A `let mut` binding that holds a standard cursor (`let mut c = alias xs.iterate()`, 5.3) holds a loan-carrying value that the binding owns (7.7), not a path to the owner, and is likewise reassignable: the assignment destroys the old cursor and ends the loan it stored (7.9), while a loan drawn through the old cursor is the origin's and outlives it (7.6); the binding holds the new cursor's loan until the end of the binding's own block (D-401).
- At a control-flow join, a loan is live if it is live on any incoming path. A loop's exit is such a join: it joins the header with its condition false, reached before the body has run or after any iteration (a `continue` included), and every `break`, so a body that ends a loan (`t = null`) ends it on its own path only, and the loan is still live after a `while` or `for` that may run no times or leave by `break` (D-362). A `give` out of an `if` or `match` branch, and a `recover`, carry the loans their value holds to the expression's consumer, which holds them as it would the loans of a call bound directly; a `match` whose scrutinee is a temporary that lends (`match xs.get(0)`) lends to the arm's payload bindings for the arm (D-355).

```fortis
// reject: E-OWN-011 (at the marked line)
class Cell {
  export value: Int
}
func inspect(c: Cell) Int => c.value

func use(c: editable Cell) Void {
  discard inspect(c)         // accept: read child of the exclusive parent, ends when inspect returns
  let r = editable c         // exclusive child held by r: c is suspended until the block ends
  r.value = 1
  discard c.value            // reject: E-OWN-011 — c is suspended while r is live
}
```

**Aliasing invariant.** At any program point, an owner has either exactly one active exclusive loan or any number of active read loans, never both. An exclusive loan of any field path freezes the whole root owner. Read loans of disjoint field paths of one owner may coexist with each other. While any loan is active, the owner may not be moved, dropped, reassigned or (for a read loan) mutated. Violations are `E-OWN-010` (conflicting loan) and `E-OWN-011` (owner used while loaned).

```fortis
// reject: E-OWN-010 (at the marked line)
let mut invoice = Invoice.create(customer: CustomerId(7), currency: Currency.GBP, lines: move lines) or fail
let title = alias invoice.customer        // read loan on field path
let count = alias invoice.lines           // disjoint read loan: fine
editable invoice.issue(Timestamp.epoch()) // reject: E-OWN-010 — exclusive loan while read loans are active
```

```fortis
// accept
let mut invoice = Invoice.create(customer: CustomerId(7), currency: Currency.GBP, lines: move lines) or fail
{
  let items = alias invoice.lines
  discard items.count()
}                                          // loan ends here
editable invoice.issue(Timestamp.epoch())  // accept
```

### 7.4 Moves

`move p` transfers ownership out of the place `p`. After a move the place is uninitialised on that path: reading it, loaning it, moving it again or dropping it is an error (`E-OWN-020 use after move`). At a control-flow join, a place is initialised only if it is initialised on every incoming path. A `let mut` place may be re-initialised by assignment after a move. A condition follows the shape that evaluates it: an `if` condition, an if-expression and a `when` guard are evaluated once, so a `move` in them moves the place once (D-448); a `while` condition is evaluated on every iteration (5.3), and its body returns to it at its normal end or at a `continue`, so a `move` in it is a use after the move on the next evaluation (`E-OWN-020`) unless the body re-assigns the place on every path back. The backend may implement a move as a bit copy; the source rule is unaffected.

### 7.5 Markers and the positions that require them

The markers are place operators: they do not evaluate, they select how the place is used.

An owned-argument missing-marker diagnostic offers `copy` only when the place's type is Copyable (X-754). In particular,
a function value that is not Copyable is offered `move`, without an invalid `copy` alternative.

| Marker | Meaning | Requires |
|---|---|---|
| `copy p` | independent duplicate | `p: Copyable`, not `noalloc` if it allocates; `copy` of a place whose type is not copyable (6.11), including `Shared` and `Weak`, is rejected (`E-OWN-002`) |
| `alias p` | read loan | any place |
| `editable p` | exclusive loan (held by a binding, or for a call argument) | `p` rooted in a `let mut`, `editable` parameter or exclusive loan |
| `move p` | transfer ownership | `p` owns its value, no active loans |

Which positions need a marker and which take an implicit read loan:

| Position | Rule for an ownership-bearing place |
|---|---|
| `let x = p`, `x = p`, field initialiser `name: p`, `return p` | marker required: `copy`, `alias` (loan) or `move`; `return x` of a local `let` binding is a move without one (below) |
| argument to a plain parameter; receiver of a `self` method | implicit read loan; no marker |
| argument or receiver that the result borrows `from` | `alias p` (or `editable p`) required: the loan outlives the statement |
| receiver of an `editable self` method | `editable p.method(…)`; the marker may be left out on a root that shows it changes (below) |
| receiver of an `owned self` method | `move p.method(…)` required (or a fresh value) |
| call of a `fn mut` / `fn once` closure binding | `editable f(…)` / `move f(…)` required; the `editable` may be left out as for a receiver (below) |
| argument to an `editable` parameter | `editable p` required |
| argument to an `owned` parameter | `move p` or `copy p` required |
| closure capture list | marker required (section 8.3) |
| operands of `==` `!=` `<` … and of interpolation | implicit read loan |
| `match p { … }` | implicit read loan; payload bindings are read loans. `match move p` consumes and binds owned payloads, and `match copy p` binds a duplicate's (9.8) |
| `for x in p` | implicit read loan; `for x in move p` consumes |
| `capture field = p.path` (section 13) | implicit read loan, snapshot copied |

A fresh value (constructor call, function result, literal, arithmetic result) needs no marker anywhere. A trivial value needs no marker anywhere. The left operand of a `??` is read as the position the result goes to reads it: where the result is owned and goes to a position of the first row (`let p: Token? = some ?? move d`, an assignment, a `return`, a `give`, an `owned` argument or field), an existing ownership-bearing place there needs `move` or `copy`, since the result would otherwise be a second owner of its value (D-357); lent for a call, a comparison or an interpolation (`show(some ?? make())`, `"${name ?? "none"}"`), the bare place is the read loan the position takes. `move some ?? move d` moves `some` on every path.

**A list's element is a place** (D-2369, D-2545). An element of a `List`, `Array` or `FixedList` read with a literal
index or with a binding's name as its index, and a path through it (`ts[0]`, `ts[i]`, `grid[0][j]`, `ts[i].name`,
`self.items[2]`), is a place (7.2), so every row above asks of it what it asks of a field path or a tuple's element. Supplied without a marker where the table asks one (a binding,
an assignment, a `return` or `give`, an `owned` argument, an aggregate's owned constituent, a destructuring `let`, the
left operand of a `??` or `or fail` whose result is owned, the receiver of an `owned self` method), an
ownership-bearing element is `E-OWN-001`, and so is an element of any type given to an `editable` parameter without
`editable`. The list keeps its element, and `move ts[0]` is a partial move
(`E-OWN-040`), so the correction is `copy ts[0]` where the type is Copyable (for a receiver, `let c = copy ts[0]`, then
`move c.take()`), `alias ts[0]` where the position may keep a loan (a `let`), and otherwise `xs.get(0)`, which lends it
(`(alias T from self)?`), or taking the element out of the list (`pop`). An `editable self` call on an element,
which needs no `editable` where one could be written (`us[0].fill()` on `let mut us`), is refused on a root that
cannot change (a `let` binding, a read parameter), as on a field path (`E-OWN-001`). A marker before an element
that is a method's receiver marks the element, as it marks a field: `alias us[i].level()`, and `editable us[0].fill(6)`,
whose `editable` a list that can change may leave out (D-2549).

A variable index takes the same rule (the owner's decision of 9 December 2026; X-1380): write `alias ts[i]`, or
`copy ts[i]` for a Copyable type, and an unmarked ownership-bearing `ts[i]` in a position above is `E-OWN-001`, whose
correction adds the marker. The index of a marked place is judged as the index of the read `ts[i]` is, with today's
obligations: it is an integer with a lower bound of at least 0 and an upper bound below the length, from its type, a
test still in force (`0 <= i && i < ts.count()`) or a ranged `for` (6.3), else `E-REF-002`; the place is read once,
at the index the binding holds where the marker stands, so a later change to `i` does not move a loan already taken.
Its index is a binding's name or a literal, which the grammar's `place` takes (`"[" lowerIdent "]"`): `alias ts[i + 1]`
is not a sentence of the grammar (`E-SYN-000`), and an unmarked `ts[i + 1]` is `E-OWN-001` without a correction, naming
the remedy, `let j = i + 1` then `alias ts[j]`. A loan of `ts[i]` is a
loan of an element that may be any of them, so it conflicts with a loan of every element of `ts` (7.3). A variable
index is a place for a marker only: an assignment `ts[i] = v` is `E-TYP-040` (write `ts.set(i, v)`, which fails
`collection.index` outside the list), `move ts[i]` is a partial move (`E-OWN-040`), and a capture list takes a binding
or a field path, so `[copy ts[i]]` is `E-OWN-001` (bind the element first). One reading is narrow (X-1380, for
review): an element whose type is a function type, or an optional one, is asked no marker, since every backend holds
such an element bound without a marker as `alias` holds it, and its collection alone destroys it (7.9; D-2300).

```fortis
// reject: E-OWN-001 (at the marked line)
class Tag {
  export n: Int
}

func first(ts: List[Tag]) Int {
  if 0 < ts.count() {
    let t = alias ts[0]       // accept: a loan of the element
    let c = copy ts[0]        // accept: a value of its own
    let u = ts[0]             // reject: E-OWN-001 — the list keeps its element
    return Int.wrappingAdd(t.n, c.n)
  }
  return 0
}
```

```fortis
// reject: E-OWN-001, E-OWN-020 (at the marked lines)
let user = User(name: copy name, age: 30)
let mut independent = copy user
let seen = alias user
rename(editable independent, "Richard")
enqueue(move independent)
// reject: E-OWN-001 — assignment of an existing ownership-bearing place without a marker
let other = user
// reject: E-OWN-020 — independent was moved
let again = alias independent
```

**What the declaration already shows** (X-345). A marker is written where it tells the reader something the line does not. Two markers say what a declaration the reader can see already says, and may be left out; the checker then checks the unmarked form exactly as the marked one, with the same loans, moves, discarded facts and codes:

- **Receivers and `fn mut` calls.** The receiver of an `editable self` method, and a `fn mut` closure being called, need no `editable` wherever `editable` could be written (the table above): on a place rooted in a `let mut` binding, an `editable` parameter, an `editable` or `move` capture, a binding that holds an exclusive loan (`let r = editable p`, or an `editable … from` result) or, inside a method, its own `editable self`. `readings.push(40)` on `let mut readings` is `editable readings.push(40)`, and `self.order.push(w)` in an `editable self` method is `editable self.order.push(w)`. This holds whatever the receiver's type: a trivial value takes no marker, but its `editable self` call still takes the exclusive loan, so it conflicts with a live read loan (`E-OWN-010`) as the marked call does (D-303). On any other root the call is rejected, marked or not (`E-OWN-001`): a `let` binding, a read parameter, capture or loan, and the `self` of a read method.
- **Returning a local.** `return x`, where `x` is a local `let` or `let mut` binding of the function (or of the lambda whose body it is), moves `x` as `return move x` does: nothing in the function can use `x` afterwards. A local still loaned or already moved is rejected with the codes the marked form gives (`E-OWN-011`, `E-OWN-020`; `E-DEF-002` when a `defer` names it). Returning anything else keeps the table's rule: a parameter (an `owned` one included), a field, a capture, a pattern or `for` binding, any other expression.

```fortis
// accept
export class Tally {
  order: List[String]
  export func add(editable self, word: StringView) {
    self.order.push(String.from(word))       // the method's own editable self
  }
}
func fill(t: editable Tally) {
  t.add("a")                                 // an editable parameter
}
func build() Tally {
  let mut t = Tally(order: List.default())
  t.add("b")                                 // a let mut binding
  fill(editable t)                           // an argument keeps its marker
  return t                                   // a local: the return moves it
}
```

The written marker stays accepted in both positions, and `fortis fmt` removes it. Everything else in the table is unchanged, because each marker says something the line would not otherwise show: `copy` and `alias` in bindings and field initialisers, the markers of a capture list (8.3), `editable` and `move` on arguments, and `move` everywhere but the return of a local.

### 7.6 Parameters, receivers and returns

| Parameter form | Caller passes | Callee holds |
|---|---|---|
| `x: T` (ownership-bearing) | the place, implicitly | a read loan for the call |
| `x: editable T` | `editable p` | an exclusive loan for the call |
| `x: owned T` | `move p`, `copy p`, or a fresh value | ownership |
| `x: T` (trivial) | the value | a copy |

A value moved into a read parameter (`size(move p)` where `size(p: Pending)`) is given up by the caller and lent to the call: it is a temporary of the statement, destroyed at the statement's end in 7.9's order, so a linear one is `E-OBL-001` there, as any temporary is, and a non-linear one's cleanup runs before the next statement. Moved into a read parameter of a `dynamic` type it is converted, not lent, so every check of 9.5's conversion applies, linearity's `E-OBL-003` included (DQ4; X-889, X-894; D-1006).

An `owned self` receiver obeys the same rule as an `owned` parameter: a loan cannot give up the value it borrows, so calling an `owned self` method through a binding or expression that holds a loan of a class, bare or with `move`, is `E-OWN-001` in synchronous and `async` code alike; copy the value first (`let c = copy v`, then `move c.take()`). A loan of a trivial value is its value (X-1148, for review; D-1598, D-1842).

A local `let t = editable s` retains the exclusive permission of the loan, including when `s` is itself an editable parameter or local loan and its record fields are trivial (X-733). The local binding remains non-reassignable. An `alias` loan retains read permission only.

Parameters are never reassignable. `editable` grants permission to mutate the referent through the parameter, not to rebind the parameter. Methods declare their receiver as `self` (read loan), `editable self` (exclusive loan) or `owned self` (consumes). The call site mirrors the mode exactly as for arguments: `invoice.render()`, `editable invoice.issue(now)`, `move invoice.archive()`, except that the `editable` may be left out where the receiver's declaration already shows it may change (7.5, X-345): `invoice.issue(now)` on `let mut invoice`. A marker before a receiver applies to the receiver place, so `editable a.b.issue()` loans `a.b` exclusively.

A function that returns a loan names its origin with `from`:

```fortis
// accept
import acme.accounts { User }
export pure func displayName(user: User) StringView from user {
  return alias user.name
}
```

`from` names exactly one parameter, which must be a plain or `editable` parameter (never `owned`), and the caller's argument for it must be a place, not a temporary. A receiver where the result is `from self` must also be a place if the loan is kept beyond the statement (7.9, X-625) (`fresh().get(0)`, `fresh().first()`, a cursor of a temporary list: the temporary ends with the statement, so a loan drawn from it is `E-OWN-051`; a receiver that is itself a loan, a view or a cursor lends what it lends, which outlives the statement; D-392), written with a marker that follows the **mode of that parameter or receiver**: `alias p` for a read parameter, `editable p` for an exclusive one, even when an exclusive receiver returns only a read loan (`editable cursor.next()` yields `(alias T from self)?`). The marker shows at the call site that a loan is being kept: `let name = displayName(alias user)`, `let mut cursor = alias list.iterate()`, `let item = editable cursor.next()`. This applies whether the result *is* a loan (a loan type or a view) or *carries* one (an owned `[lifetime r]` value, 7.7). The kept loan has the result's declared mode, not the marker's: `editable cursor.next()` leaves `cursor` exclusively loaned only until the call returns, and `item` holds a read loan drawn from the cursor's stored loan. The caller's loan on that argument is then held by the binding that receives the result instead of ending at the statement. The mode of the returned loan is written in the signature: `StringView from user` is a read loan; `editable Cell from c` is an exclusive loan, permitted only when `c` is itself `editable`, and it suspends the caller's `c` as a child loan (7.3) for as long as the result binding lives. A function needing loans from two parameters in its result is rejected (`E-OWN-050`); return an owned value or split the function. A loan of a local or temporary cannot be returned (`E-OWN-051`). Nor can a value of the function's own where the result is declared `from` a parameter: it would be held by the caller as a loan of what ends with the call, and is `E-OWN-051` too (D-373). A `from` result is a loan, so the expression that produces it, by `return`, by an expression body or by a `give` into it, must lend: a place read through a loan (a parameter, `self`, a binding that holds a loan, a field or element path through one), `alias p`, a call whose result is declared a loan, a `??` both of whose sides lend, an `if` or `match` every one of whose results lends, an `or recover` or `catch` whose value side and every `recover` lend (`lookup(alias xs, want) or recover xs.get(0)`; `or fail`, and a handler that fails or returns, produce nothing), `present` of one, parentheses around one, and, where the result is a view, a string literal without interpolation, which is a view of static storage (`StringView from xs => "plain"`; 6.6). Anything else is a value of the function's own: `return move d`, a copy, a fresh value, an interpolated string (`"x${…}"` allocates a fresh `String`; 6.6), a literal where a `String` loan is declared (it converts by allocating), a tuple or record literal (`return (xs.get(0) ?? move d, 1)`, whatever its parts) and the whole of a binding one initialised (`let p = (…)` then `return p`; D-2979), a constructor, a lambda, a call whose result is owned, an arithmetic or string result, and a `??`, `if`, `match`, `or recover` or `catch` any of whose results is one of these (`return xs.get(0) ?? move d`, `null => move d`, `or recover move d`, `recover move d`), at any depth (D-377, D-381, D-385, D-386). A trivial value holds nothing and is exempt. A binding that owns a part of what it holds beside a loan (7.9: a `??` whose fallback is the function's own, a tuple or record built around one, an `if` or `match` one of whose branches gives one) is the function's own on that path, so returning it, bare, moved, inside `present` or given out of an arm, is `E-OWN-051` too (D-388, D-389). Whichever way the result is produced, a `return`, an expression body or a `give`, the loans it keeps are judged against the declared origin: a loan of a second parameter is `E-OWN-050` (D-395). The loans it keeps are those its calls carry and those held by the bindings it reads, each loan any path gave them, so `return v.trim()` keeps what `v` holds (7.3; D-3100). The same holds for a closure's `from` result, whose origin is a parameter of the closure or an `alias` or `editable` capture, loans the closure holds; a `move` or `copy` capture is the closure's own value, destroyed with the closure (7.9), so a result declared `from` one is `E-OWN-051` (D-379). Bind the loan and return an owned value from a function whose result is owned, `let v = xs.get(0)` then `return copy v ?? move d`, or lend on every path.

```fortis
// accept
class Cell { export value: Int }
func project(c: editable Cell) editable Cell from c {
  return editable c
}

func bump(cell: editable Cell) Void {
  let result = project(editable cell)  // cell is suspended while result lives
  result.value = 1                     // accept
}
```

Returning an existing owned local is `return local`, which moves it (7.5, X-345; `return move local` is the same); returning an `owned` parameter uses `return move param`; returning a field of a loaned object uses `return copy obj.field` or a `from` signature; returning a fresh expression needs no marker.

**A loan is not an owned value.** A loan stays a loan wherever it goes (X-95): a call's result that lends (`xs.get(0)` is `(alias T from self)?`, `m.get(k)` likewise), a binding that holds one (`let v = xs.get(0)`, narrowed by a null test or not), and an `a ?? b` whose result can be one: `a` lends, `b` lends (a nested lent `??`, at any depth), or either is a place read through a loan (a read or `editable` parameter, a binding that holds a loan, `self` in a method that borrows it). Where an owned value is expected (the `return` or expression body of a function whose result is not a loan, a binding or assignment of an owned type, an `owned` argument, a field initialiser, a variant's payload, a `recover` value), a loan of a trivial value is that value; a loan of any other value is made owned only by `copy`, and without it the position is `E-OWN-001` for a copyable value and `E-OWN-002` for one that is not Copyable, which has no owned copy at all (6.11; D-341). `copy v` of a binding that holds a loan copies the value it lends and has the owned type: `T?`, or `T` where a null test narrowed `v`. A call's result is bound first, `let v = xs.get(0)` then `return copy v`, or matched, `present(w) => copy w`; a place is copied where it is read, `return copy s ?? fallback`; a value that cannot be copied stays lent (a read parameter, a `from` result) or is taken out of its owner (`pop`, `move`).

A call whose result carries no loan ends the loans carried by its receiver and arguments (X-714). For example, `a.trim().scalarCount()` returns an `Int` without a loan of `a`; `a.trim()` still returns a view lent from `a`. A scalar expression result, such as the `Bool` from comparing trimmed views, likewise retains no operand loan. Loans of other, enclosing expression operands remain live.

### 7.7 Loan-carrying values; no stored loans

A loan lives in a local binding, a parameter or a returned value that names its origin with `from`; it is never stored in a field. A **loan type** is written `[alias | editable] Type from origin`, where `alias` is the default and the origin is a parameter, the receiver `self` or `static`. The standard library's views (`StringView`, `BytesView`, `ListView[T]`) and cursors (`ListCursor[T]` and the cursors exposed by standard collection declarations, 5.3 and 6.7; X-782) are **loan-carrying types**: compiler-known types whose values store a read loan. A loan-carrying value is **owned** by the binding that holds it (so it may be loaned `editable` like any owned value, and the child-loan rule does not treat its holder as a path to the origin), while the loan it stores keeps its own mode and region. A `let mut` binding of a standard cursor may be reassigned (7.3): the assignment destroys the old cursor and ends the loan it stored (7.9), and the binding holds the new value's loan for the rest of its block (D-401); a view bound by `let v = alias p` is a binding 7.3 names and keeps its rejection (X-496). A `let mut` view binding that holds no loan (`let mut v: StringView = ""`) may be assigned a view, again and again: from each assignment it holds the new value's loan for the rest of its own block, as a cursor binding does, so the owner can be neither moved nor changed while it does, a `return v` keeps the loan (7.6), and a loan whose owner is declared in a deeper block than the binding, and so ends first, is `E-OWN-011` at the assignment; declare the binding in the owner's block, or copy the text into a `String` (D-3070). Like any binding it holds every loan a path gave it (7.3): after an `if`, an `else if`, a `match` or a loop one of whose paths assigned it a view of a local or of a second parameter, `return v` is `E-OWN-051` or `E-OWN-050` though another path assigned it a view of the origin, and a view bound from such a branch, or drawn from a view (`v.trim()`), lends what that view holds (D-3100). It is used in exactly three ways: as the type of a local binding, whose region is that of the loan it was created from (`let label = alias user.name`); as a parameter type (`view: StringView`, a loan for the call); and as a return type with `from` (`StringView from user`). Values of a loan-carrying type may not outlive the owner they were created from and may not cross `launchParallel` or `launchBlocking` (cooperative `launch` within the owner's block is permitted, 12.5). Read loans are covariant in their region (a loan `within` a longer region may be used where a shorter region is expected); exclusive loans are invariant.

**Stored loans are not in Language 1.0** (X-137). A class or record may not declare a lifetime parameter, and no field may have a loan type or a loan-carrying type other than a loan `from static` (which borrows from no owner); both are rejected with `E-OWN-053`, naming the field or the parameter. A value that must live as long as something else is owned (`move`), copied (`copy`), held through an explicit `Shared[T]` (7.8), or passed to each call that needs it. A collection of user code that implements `Iterable` returns a standard cursor (`func iterate(self) ListCursor[T] from self => self.items.iterate()`), and a parser that would keep a view of its input keeps offsets into it instead.

A closure that captures `alias` or `editable` carries the origins of those captured places, including captures inferred under 8.3 (X-695; D-645). Substitution, an annotation, a generic call and a branch result preserve every captured origin. An optional, tuple, record or outcome holding that closure carries the same loans. Such a closure cannot be stored in a collection or class field (`E-OWN-053`), and neither it nor a value holding it may escape a captured owner's scope (`E-OWN-051`, or `E-OWN-050` for a different declared origin, as in 7.6). A local holder is permitted while all its owners live. An `owned` callback parameter names its region as 8.3 requires, including a callback inside an aggregate argument; the captured owners must match the argument supplied for that region. Capturing an owned value by `move` or `copy` introduces no loan; moving a closure that already carries a loan preserves that loan.

**Collection storage (X-605, D-580).** A loan-carrying type may not be an element, key or value type of an owned collection (`List`, `Array`, `Deque`, `Map`, `Set`, `SortedSet`, `OrderedMap`, `FixedList`, `FixedMap`, `VariantMap`), or an argument of another type that stores it (`Shared`, and user generic classes and enums included, even when no field uses the parameter). This is a stored loan even when the collection itself is local. The rule follows optional, tuple, record and outcome contents and newtype representations; wrapping a view does not make it owned. A loan explicitly `from static` is exempt, since it borrows from no owner. The source must prove that origin: a static literal or a value already typed `from static`; an annotation, assignment, argument or callable conversion cannot relabel a non-static loan as static (`E-OWN-053`, D-584). The check follows optional and aggregate contents, and every branch that supplies a static result must justify it. Returns retain the expression and region proofs of 7.6. A plain `StringView` is not that exception, even when its initial value is a literal. Where nothing else is expected a string literal is a `StringView` (6.6), inside a tuple or a record literal too, and a type parameter such a literal fixes is that type (6.10): `List.of("x")`, `List.of({ name: "x" })` and `[("x", 1)]` are a `List[StringView]`, a `List[{ name: StringView }]` and a `List[(StringView, Int)]`, each a stored loan, and the record's correction, where the initialiser is built of literals alone, annotates the binding with `String` in place of each view (`let rs: List[{ name: String }] = …`), to which the literals then convert (D-2530, for review).

The checker reports `E-OWN-053` on the enclosing declaration or annotation of a written storage type, or at the expression or generic call that instantiates an inferred storage type. Generic declarations may use `List[T]`; each instantiation must satisfy this rule, including storage in a generic body whose result does not expose `T`. A generic function used as a value must have its storage arguments fixed by the expected function type; otherwise its storage requirement would be lost. A generic function that only borrows its argument has no such requirement. Inference must not erase an owned argument's loan or a callback's loan result before this judgement. The existing conversion of a loan of a trivial value to that value (7.6), including an optional one, applies first. A generic adapter whose inferred result would carry a non-static loan without a declared origin is also `E-OWN-053`; forwarding it through another call cannot make it owned. An unfixed type argument remains `E-TYP-160` (6.10), so `List.default()` without an expected element type cannot defer inference to a later `push`.

Optionals, tuples, records and outcomes used as local bindings, parameters or `from` results retain the loan rules of 7.3; their contents become stored when placed in a field, collection or other storing type. Such a type with a loan-carrying part is a loan-carrying result: it names its origin, as a whole (`(StringView, StringView) from line`) or in each such part (`(StringView from line, Int)`), or the signature is `E-OWN-053`, as a bare `StringView` result is, since nothing would tie the loan to what it borrows (`func ends(line: StringView) (StringView, StringView)` or `Outcome[StringView]` without an origin; D-2978). A `from` result of such a type must lend as 7.6 says, as a place read through the origin or a call whose result is declared a loan: a tuple or record written in the function, or a binding one initialised, is a value of the function's own whatever its parts, so `return (line.trimStart(), line.trimEnd())`, or `let p = (line.trimStart(), line.trimEnd())` then `return p`, from a function declared `(StringView, StringView) from line` is `E-OWN-051`, though each part lends (D-2979); return each view from a function of its own. Native code does not yet pass a tuple or record that holds a loan to a parameter of tuple or record type, so it refuses such a call (`fortisc native`, `E-INT-001`; D-1596, D-360), where the interpreter and the VM run it. Function parameter and result types describe calls, not stored values. A closure that carries a non-static capture loan cannot be stored in a collection, whether the capture was written or inferred (8.3). A direct newtype of `ListView[T]`, including a refined representation (6.9), is a local loan wrapper too: declaring or using that nominal view does not store its loan, but placing it in a field or collection does. The standard views and cursors remain permitted as locals, parameters and `from` results, and `xs.get(i)` may still return `(alias T from self)?`. Futures and tasks retain their existing scoped loan rules (12.3, 12.5). Collections of owned values are unaffected; copy a borrowed value or convert text to `String` before inserting it.

```fortis
// reject: E-OWN-053
export class Line {                      // reject: E-OWN-053 — a field may not store a loan
  export number: Int
  export text: StringView
}
```

*Rationale.* Stored loans are the only place in the language where a reader would have to follow a region through a value's type, and nothing in the core library or the acceptance applications needs them: parameters, locals and `from` returns already express every loan the core uses, and the standard views and cursors are compiler-known. Adding stored loans in a later version breaks no program; removing them after a release would.

### 7.8 Shared ownership

`Shared[T]` is a reference-counted owner created by `Shared.create(move value)`. Its operations, all in `fortis.prelude`, are:

| Operation | Type | Meaning |
|---|---|---|
| `Shared.create(move value)` | `Shared[T]` | takes ownership of `value`; one strong handle |
| `s.retain()` | `Shared[T]` | another strong handle (atomic increment); the only way to duplicate a `Shared`, since `copy` of a `Shared` is rejected |
| `s.downgrade()` | `Weak[T]` | a non-owning handle; does not keep the value alive |
| `w.upgrade()` | `Shared[T]?` | a strong handle while at least one strong handle exists, `null` once the last strong handle has dropped; `w.upgrade() ?? fallback` is the ordinary spelling |
| `w.retain()` | `Weak[T]` | another weak handle; `copy` of a `Weak` is rejected like `Shared` |

Reading through a `Shared[T]` is a read loan of the value (`alias s.value` is written as a plain field path: `s.field`, `s.method()`); dropping the last strong handle drops the value. Effects: `retain` and `downgrade` have none, because the reference count is not a Fortis place and no Fortis operation can observe it, so a `pure` function may create and pass handles; `upgrade` carries `nondet`, because its result depends on whether another task has dropped the last strong handle, so a `pure` function cannot call it; dropping a handle has the cleanup effects of `T` when it is the last. `Shared[T]` gives read access only: mutation requires `Mutex[T]` (section 12.7) or an atomic. Neither `Shared` nor `Weak` is linear: dropping either is permitted. Cycles through `Shared` leak by construction and the checker does not detect them; owner/back-reference pairs use `Weak`. `Shared[T]` and `Weak[T]` are `Shareable` exactly when `T` is (12.7), and lower to `Arc<T>` and `Weak<T>` (Appendix C.1).

### 7.9 Destruction

A value is destroyed at exactly one of these events:

| Event | Order |
|---|---|
| block exit | the block's loans end, then defers LIFO, then locals in reverse initialisation order |
| assignment to a `let mut` owner | the new value is evaluated first, then the old value is dropped, then the store happens |
| temporaries | at the end of the full statement, in reverse creation order. Every value the statement makes and does not hand to an owner (a binding, an `owned` parameter, a field, an item, a `return`, a `give`, a consuming conversion, a pattern that takes it apart; a `_` or a bare `otherwise` takes nothing apart, 9.8) is one, whatever expression form makes or reads it: an operand, an interpolation hole, a borrowed `as`, a call argument or receiver, a guard, a condition. A linear temporary still unconsumed there is `E-OBL-001`, as a binding dropped unconsumed is (10.1; R28, X-862), reported once, where it is first lost (a read argument, an exit, the statement's end). The expression of a `capture` or `record` is a statement of its own for this rule: its temporaries are destroyed before the snapshot is taken, and their `cleanup` counts against its purity (13) |
| `break` / `continue` / `return` / `fail` | each exited block in turn, innermost first, using the block-exit order |
| a statement left before it ends (`return`, `break`, `continue`, `fail`, `or fail`, a cancelled `await`) | first what the statement made and has not handed to an owner (its temporaries, and the operands of a call, a constructor, a tuple or a record already evaluated), newest first in one creation order, then the block it sits in; a statement in a block nested in the expression (a `catch` handler, a match arm) is left before that block, and that block before the statement that holds it (X-843) |
| an expression body (`=> e` of a function, a method or a lambda) | it is `{ return e }`: the values `e` makes and does not return are that statement's temporaries, destroyed when the call returns, before the caller goes on (X-849) |
| failed construction (a `fail` inside an associated constructor function) | already-initialised locals in reverse order; the partially built object does not exist |
| class value destroyed | the class's own `cleanup` method if declared (section 12.2), then fields in declaration order |
| tuple or record value destroyed | its elements in index order, a record's fields in written order, except the loans it holds |
| closure value destroyed | the captures it owns, its `copy`, `move` and bare ones (8.3), in capture-list order, except those its body moved out; its `alias` and `editable` captures are loans, which end |
| a call that consumes a closure (`move f(…)`, 8.2; the work a task runs) | the closure, when the call returns, after the call's own locals and owned parameters; an `async` closure's call hands it to the future, which destroys it when the body has run or when the future itself is destroyed |
| `Mutex[T]` destroyed | its value (12.7); a guard the block holds ends in its own turn, before the mutex it locked (D-1683) |
| a call of a core operation that hands back a value it held (`List.pop`, `Map.remove`, `OrderedMap.remove`, `FixedList.pop`, `FixedMap.remove`, `MutexGuard.replace`) | the value is the caller's: a temporary of the calling statement unless the statement hands it to an owner, whatever position the call is in (a `match` scrutinee, a `discard`, an argument) (D-1671) |
| a `try` core operation that rejects an `owned` argument (`FixedList.push` when full, `List.set` and `FixedList.set` outside the list, a new key in a full `FixedMap`), or `Outcome.collect` that fails | in the call, before its failure reaches a handler: the value, then the key; `collect`'s elements other than the failure it returns in index order (D-1681, D-1682) |

Only an owner destroys (D-338). A binding that holds a loan is a path to the owner (7.3), and its end destroys nothing: the loan ends. That holds for a binding written `alias p` or `editable p`, one that receives a result declared `from` a parameter or the receiver (`xs.get(0)`, `m.get(k)`, a cursor's `next()`, `xs.first()`), a `??` whose present side is such a loan, a pattern binding of a borrowed `match` and the binding of a `for` over a borrowed collection, and for a plain or `editable` parameter and a closure's `alias` or `editable` capture. A field or element reached through a loan is lent too: `xs.get(0)?.inner` is `(alias Inner from xs)?`, and a `let mut` binding that holds a read loan may be rebound but never written through (`g.n = 9` on `let mut g = f ?? Inner(n: 0)` is `E-NAM-002`; D-356). A tuple or a record that holds a loan beside values of its own (`(xs.get(0), make())`) owns only those: its end, and the end of a binding of the loan taken out of it by a pattern, destroys nothing it borrows (D-349). Which of its parts are loans is decided as for a binding, by what each part was given: where a part's type is a loan, a `??` whose fallback was taken, an `if` that gave a value of its own or a binding moved in that owns one gives the tuple or record that value, and it is destroyed with the other parts (D-366). A closure's `move` capture is decided the same way: a binding moved in that holds a loan gives the closure that loan (D-374), and one that owns its value gives it that value, which the closure destroys with the captures it owns, when the consuming call ends or in index order inside a tuple the body moved it into (D-378). So is `match move o`: where `o` holds a loan (`let o = xs.get(0)`, or the `Outcome` of a `try` call whose result is a loan), the arm's bindings hold loans of the owner's parts, and the arm's end destroys nothing (D-394). Assigning to a `let mut` binding that holds a loan replaces the loan and destroys nothing; the binding then holds what it is given, a loan or a value of its own (D-350). A record's field is the same: assigning to it destroys the old value only where the record owned it, and the record then holds what it is given (D-376). A binding that owns such a part beside its loans (`let t = empty.get(0) ?? move d`, `let pair = (empty.get(0) ?? move d, 1)`) is the owner of that part, so a loan drawn from it (`keep = present(t)`, in an outer block) is a loan of that binding and may not outlive it (`E-OWN-011`; D-369). An unmarked read of such a binding or part (`let a = t`, `let a = pair.0`) is a loan of it, never a second owner (D-370). So a class value's `cleanup` runs exactly once, when its last owner destroys it, and never when a loan, an alias or a view of it ends. A value moved out takes the obligation with it: its new owner runs the `cleanup`, once. Where nothing takes it, the statement is its owner: a `move p` or `copy p` lent for a call, bare or as a `??` fallback (`show(empty.get(0) ?? move d)`), and the value a `catch` or `or recover` gives where the statement discards it, are temporaries, destroyed when the statement ends (D-375, D-413). So is a closure that owns a capture and that nothing takes: one a call returns, called at once (`makeCap(r)(3)`) or discarded, and a lambda whose capture list moves or copies in a value, called at once or lent for a call; an `async` lambda hands its captures to the future its call makes. So is a value whose type is a type parameter or a `dynamic` interface, which is destroyed by what it is at run time, its class announcing the destruction when it declares `cleanup` (X-865; D-950, D-959). A `for` that owns its items (over `move xs`, or over a list a call returns) holds the item its body has and the items not yet visited: an exit from the body that leaves the loop destroys that item, then the rest in their order, then the blocks it leaves (X-866; D-948). A temporary destroys only what it owns: an `or recover` or a `catch` lent for a call whose try side succeeds with a loan holds the loan, and the statement's end destroys nothing, as a binding's end does; only a replacement the failure moved in or made is destroyed there (D-451). The same rule holds when the whole expression is discarded: the branch actually taken determines whether the statement owns a value, even when the try side has a loan result type. A replacement moved in or made by `or recover` is destroyed exactly once at that statement's end (X-477; D-454). A loan-carrying value (7.7) is owned by its binding, so dropping a cursor or a guard ends that value, never the elements it lends.

An aspect target's body owns its owned parameters and destroys those it has not moved when the body
completes, before after hooks or failure handlers run (11.8; X-1055). If a before hook prevents entry
to the body, the outer activation destroys those parameters instead. Its observation frame remains open
through that destruction (13; X-1074).

Destruction of a linear value is never generated: the obligation rules make it unreachable.

A method borrowing a temporary receiver uses the same full-statement lifetime (X-594). A `??` or recovery
expression that selects a loan, including a static string literal, forwards that loan without creating an
intermediate owner. Where the selected branch creates an owned temporary, a chained call or interpolation may
borrow it until the statement ends; this does not let a stored view outlive that owner.

A view or other loan drawn from an expression that may own a temporary cannot be bound, assigned or returned
past that statement (`E-OWN-051`; X-625, D-562). This includes a fresh call, conversion, interpolation, a `??`
with an owned branch, an `if` or `match` with an owned arm, and an `or recover` or `catch` with an owned value.
The check follows every supplying branch, even when another branch lends and gives the expression a loan type.
Parentheses and further view-producing calls preserve the restriction. Reading the view within the same full
statement is permitted, as is keeping a view when every supplying branch selects static text or a named place
without moving or copying it. Bind the possible owner first: `let fallback = " temp " as String`, then
`let part = (empty.get(0) ?? alias fallback).trim()`. The owner is then `fallback`, which outlives `part`;
no temporary lifetime is extended.

### 7.10 The Rust-expressible subset

Recovery preserves the selected value's ownership through nesting (X-590). A binding or statement temporary
holds either the successful loan or the owned replacement described in 7.9; `catch` and `or recover` follow the
same rule. A `??` whose fallback cannot produce a value, because it leaves the function, preserves the present
loan itself and creates no replacement owner.

The ownership rules are chosen so that every accepted program has a documented lowering to safe Rust. Appendix C lists the lowering shape for each construct. An ownership situation that the frontend can describe but for which no shape exists (for example a loan returned `from` a receiver and stored in a `Shared`) is rejected with `E-OWN-090 unsupported shape` and a pointer to the nearest supported pattern. Widening the subset is a language change with a decision record, never an implementation shortcut. A `rustc` rejection of frontend-accepted code is a compiler defect only within the Rust-checked fragment of Appendix C; everything else is checked by the frontend alone.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-07-01 | Assigning, returning or capturing an existing ownership-bearing place MUST carry `copy`, `alias` or `move`, except that returning a local `let` binding moves it; `owned` and `editable` arguments MUST carry `move`/`copy` or `editable`; an unmarked `editable self` receiver or `fn mut` call MUST be checked exactly as the marked one, taking the same exclusive loan whatever the receiver's type, and rejected where the marker could not be written (X-345, D-303). (old OWN-001) | Marker corpus per position in 7.5. |
| LANG-07-02 | Parameter bindings MUST never be reassignable. (old OWN-002) | Negative tests. |
| LANG-07-03 | The checker MUST NOT insert clones, reference counts or hidden shared ownership to repair a rejected program. (old OWN-003) | Generated-IR audit. |
| LANG-07-04 | Use after move, conflicting loans, owner use while loaned and escaping loans MUST be rejected statically, including through closures, `defer`, `await` and `scope`. (old OWN-004) | Adversarial corpus; definitional-interpreter agreement. |
| LANG-07-05 | Loans MUST be lexical as in 7.3; the aliasing invariant MUST hold at every program point. | Loan-region corpus. |
| LANG-07-06 | Returned loans MUST name one origin region; two-origin signatures MUST be rejected; a lifetime parameter, loan-carrying field or storage type argument MUST be rejected (`E-OWN-053`, X-137, X-605), except a loan `from static`. (old OWN-005) | Region corpus, stored-loan rejections and Rust lowering fixtures. |
| LANG-07-07 | Destruction MUST follow 7.9 on every backend: the interpreter, the VM and native code. (old RES-001 part) | Drop-order execute tests. |
| LANG-07-08 | Shared ownership costs MUST be explicit (`retain`), and `copy` of `Shared` MUST be rejected. (old OWN-006) | Provenance and cost reports. |
| LANG-07-09 | Unsupported ownership shapes MUST be rejected with `E-OWN-090`, never lowered with `unsafe` or erasure. | Shape corpus; `forbid(unsafe_code)` on generated application crates. |

## 8. Functions and closures

### 8.1 Named functions

```fortis
// illustrative
[@aspect(args) …]
[export] [Contract …] [pure] [noalloc] [async] [try] [recovers] [coercion] func name[TypeParams](params) [ReturnType [editable|from …]] [fails ErrorName, …] [where …] { body }
[export] [Contract …] [pure] [noalloc] [async] [try] [recovers] [coercion] func name(params) [ReturnType] [fails ErrorName, …] => expression
```

Modifiers appear in exactly this order; any other order is a canonicalisation error that the formatter fixes. The single-word modifiers parse in any order; an order other than this one, or a word written twice, is `E-SYN-014` at the first word out of place, with a correction that writes them in this order (X-1218, for review; D-59.4). Named contracts (section 11.5) are modifiers and stand in the modifier position, before the single-word modifiers; aspects (section 11.8) are applied on the lines above the head. `recovers` states that the function discharges a failure without reporting it (10.4); like `try`, it must be written on an exported function whose summary has the effect, so a signature diff shows who swallowed a failure. `coercion` marks a function a parameter may name (8.5); it is written last, directly before `func`. Every parameter has a type, and may name a coercion after it (8.5). The success return type follows `)` immediately. A `Void` return type may be left out (X-345): a head that ends at `)`, or at its `where` clause, returns `Void`, exactly as the head with `Void` written, which stays accepted and which `fortis fmt` rewrites. This holds for every function and method head: free and associated functions, methods, expression bodies (`func log(e: Entry) => console.print(e.word)`), interface members, mixin members and requirements, `implement` blocks and `cleanup` (9.4). A function type is a type, written whole, so it keeps its result: `fn(Int) Void` (8.4). A record result is still written after `)`: in `func bounds(n: Int) { low: Int, high: Int } { … }` the first braces are the result type and the second the body. `try` states that the function may fail (its actual return type is `Outcome[ReturnType]`); `async` that it may suspend (callers receive `Future[ReturnType]` or `Future[Outcome[ReturnType]]`). `pure` and `noalloc` are checked claims (section 11). A named contract written in the modifier position expands to its modifiers and capability requirements.

A signature may write `fails A, B` after its result and before `where` (X-805). Each name resolves to an error
declaration, qualified when necessary. The list is an upper bound: every error identity that can escape the
function must belong to it (`E-EFF-060`); a larger list is permitted. The list does not grant permission to fail:
`try` and every outcome obligation still apply. Omission infers the escaping set. `fails` remains contextual,
so a function or binding named `fails` remains valid. The clause also belongs to method, interface, mixin,
lambda and function-type signatures. A function type writes it after its result and any closure `from` clause;
parenthesise a function-valued result to distinguish the inner and outer clauses. `fortis view`, `fortis doc`'s
summary cards (11.3; X-1411) and the generated library reference show inferred sets, and explicitly mark
an open set.

**The standard library's sets are closed** (D-58.10, X-1179; X-1401; the owner's decision of 9 December
2026). Each fallible operation of `fortis.prelude`, `fortis.host`, `fortis.time` and `fortis.money` writes the
failure kinds it raises (10.3) with `fails`, as a program's function may: `Int.add(a: Int, b: Int) Int fails
NumericOverflow`, `Int.div` `fails NumericDivideByZero, NumericOverflow`, `FileSystem.readText(self, path: Path) String
fails FsOutsideRoot, FsNotFound, FsNotAFile, FsInvalidText`, `Money.add` `fails CurrencyMismatch, NumericOverflow`.
The bound is exact: every backend fails only with the kinds it lists, which the conformance corpus holds, so a
function that calls the operation may state its own set (`fails NumericOverflow` over `Int.add(a, b) or fail`), and a
`match` over its failure may name every kind without a catch-all (10.5). A checked operator and a built-in conversion
have no signature: an operator's set is its checked operation's (6.4: `a / b or fail` on `Int` fails
`NumericDivideByZero` or `NumericOverflow`), a conversion's is its row's (6.13: `text as Int` fails `ConversionParse` or
`ConversionOutOfRange`), and the failure `Failures.aggregate` returns is a `FailureAggregate` (10.6), held once in
`reference/library/failure-kinds.json`, which both checkers read. Four kinds of operation stay open: a decoder
(`fromText`, `fromBytes`, `fromJson` and `Decodable.decode`), which runs the type's own `validate` and a hand-written
`decode`; a method that runs a `try` callback (`tryEach`, `tryMap`, `tryFold`) and `Outcome.collect`, whose set is their
callback's or their elements', which no signature can state; a kit's operation without a written bound; and a
conversion a type declares (6.13). Their kinds are declared all the same, so `is`, `expect … fails` and `failures:`
name them.

Expression-bodied functions (`=>`) have exactly one expression as their body. Block-bodied functions follow the exit rules of 5.4.

A named function used as an expression denotes a non-capturing `fn` with its declared parameter types, parameter modes, modifiers and result type; an unannotated `let` may infer that type (X-725). This holds for every import form, including a qualified module name. An associated function value substitutes the owner's written type arguments into every parameter and the result: `Array[Int, 2].filled` has parameter `Int` and result `Array[Int, 2]`. Taking the value does not call the function. Existing marked declaration references retain the same checked function signature. The function type retains the declared success result and the `try` and `async` modifiers. Calling the value applies each implied wrapper once, just as a direct call does: `try fn(String) Int` returns `Outcome[Int]`, `async fn() Int` returns `Future[Int]`, and `async try fn() Int` returns `Future[Outcome[Int]]`. The modifiers retain their effects (X-734).

A function value must have a complete signature. A complete expected function type may fix a generic function's parameters or an associated function's unwritten owner arguments (X-726). Where neither written arguments nor the expected function type fixes every parameter, the value is rejected with `E-TYP-040`; call it directly, or wrap that call in a lambda with typed parameters. A generic derived `default` requires written owner type arguments when used as a value. A function or owner with `where` bounds likewise remains a direct call, so the bounds are checked at the call. The Security kit's `Sessions.cookie` and `Authenticators.of` also require a direct call (`E-TYP-040`): Platform 8.2 checks the caller and adapter origin there (X-1003). An instance method, including a method forwarded by a newtype or reached through an interface or type parameter, or an extension method (9.9), is called on its receiver, never taken as a value, even with an ownership marker; use a lambda with the required captures instead. A class or newtype name alone is not its constructor function; wrap the constructor call. Enum variant constructors follow 9.7: a payload variant used without a call requires a complete expected function type, including the enum’s type arguments, otherwise it is `E-TYP-040` asking for that type or a lambda (X-727).

### 8.2 Lambdas and closure kinds

```fortis
// illustrative
[pure] [noalloc] [async] [try] [recovers] fn[captures](params) ReturnType { body }
fn(params) ReturnType => expression               // no captures: no brackets
fn(params) => expression                          // an expression body may leave out its return type
fn mut[captures](params) ReturnType { body }
fn once[captures](params) ReturnType { body }
```

The bracket group after `fn`, `fn mut` or `fn once` is the **capture list**; it is written only when it is non-empty. A lambda takes the same modifiers as a named function, in the same order, and must write `async`, `try` and `recovers` when its body has those effects (a `recovers fn` fits only a function type that is `recovers`, and calling one makes the caller `recovers`, 11.3; D-51.7); `pure` and `noalloc` may be written to assert them and are otherwise inferred; the formatter prints no inferred one back and keeps one the author wrote, because the function type the lambda is passed to states what it must be and the checker enforces it there (X-345). Lambdas are not generic. Parameter types may be omitted only where the lambda meets a known function type, in which case they are taken from it: an argument to a parameter of function type, an annotated `let`, a field set by a constructor argument, a function's result. That type may name the enclosing function's type parameters, and keeps their bounds, and so may a type written in the lambda: a parameter's, its result's or one in its body (D-1438, D-1610). Parameters nested in a dynamic interface, a type argument, an optional, a loan, a refinement, a tuple, a record or another function type count too; none may be out of scope (X-1111, for review). Otherwise an omitted parameter type is `E-TYP-040`: write its type. A later call of a stored closure supplies no type for its parameters (X-1095, the owner's decision). A block body may leave out its return type when it is `Void` (X-580); any other block result is written. As for a function head, parsing tries a written result type before a bare block, so `{ field: Type }` followed by a body remains a record result type (3.2, P3). An expression body (`=>`) may leave it out (X-345): the return type is then the result type of the function type the lambda is passed to or bound to (a parameter, an annotated `let`, a field), when that type names one, and the body is checked against it as against a written type; otherwise, where that result is a type parameter the call has not fixed or there is no expected function type, the return type is the body's type, widened as an unannotated `let` widens its initialiser (5.1): a computed integer interval or a literal's value gives the base type (`fn(x) => x + 1` over `Int<0..9>` returns `Int`).

A call fixes a type parameter from an argument at any depth, including the arguments of a dynamic interface and the base of a refinement. A concrete implementation supplies the interface arguments it declares. Substitution preserves the refinement and replaces parameters in its base before the expected function type is given to a lambda (X-1115, for review).

Written lambda claims remain checked and are preserved by the formatter, including named contracts; no rewrite may silently drop or weaken one (X-786, D-406).

The kind states how the closure may be invoked:

| Kind | Captures may be | Callable | Lowers to |
|---|---|---|---|
| `fn` | `copy`, `alias`, `move` (used read-only) | any number of times | `Fn` |
| `fn mut` | as `fn`, plus `editable` and `move` captures that are mutated | any number of times; the binding holding it must be `let mut` and a call is written `bump()` or `editable bump()` (7.5, X-345), taking an exclusive loan of it | `FnMut` |
| `fn once` | as `fn mut`, plus `move` captures that are moved out of in the body | exactly once; the call is written `move finish()` and consumes the closure | `FnOnce` |

A lambda whose body needs a stronger kind than declared is rejected (`E-FUN-010`), naming the capture and use. Declaring a stronger kind than needed is permitted but the formatter reports it at the strict lint level. A `move` capture does not by itself make a closure `fn once`; what matters is whether the body moves the captured value out.

A lambda literal written directly as an argument to a non-`owned` parameter of function type may omit both its capture list and kind (X-479, X-580). With neither a list nor `mut` or `once` written, the captures and kind are inferred as in 8.3 before the backend receives the lambda. Parentheses around the literal do not change this rule. A stored, field, returned or `owned` argument lambda, or one with an explicit list or kind, keeps the written-capture rule. The inferred kind must satisfy the parameter's function type (8.4); incompatible kinds are rejected as for a written kind. The formatter prints neither an inferred list nor an inferred kind and preserves every written list and kind.

### 8.3 Capture lists

Each entry names a visible local or parameter with a marker: `copy x`, `alias x`, `editable x`, `move x`; a trivial value may be listed bare (`[threshold]`), which copies it, consistent with trivial values never needing a marker. A name not in the written or inferred list is not accessible in the body (`E-FUN-011`). Capture expressions are evaluated left to right when the lambda expression is evaluated. Module-level `const`s, functions, types and module aliases are not captures: the body names them directly, and an entry that names one is rejected (`E-FUN-011`). Capturing a field path (`alias self.lines`) captures that path only, not the whole owner, and takes the corresponding loan on the root owner for the closure's lifetime. Two `editable` captures of field paths of one owner are rejected (`E-OWN-010`), as are an `editable` capture and any other capture of the same owner.

For the directly loaned literals of 8.2, each free place read in the body is captured `alias`, or bare (copied) when it names a trivial local or parameter. A field path takes a loan of its owner, as a written field-path capture does. A place written through, assigned or passed editable is captured `editable`, and the inferred kind is `fn mut`; otherwise it is `fn`. Repeated uses of one place make one capture, in order of first use, with editing taking precedence over reading. Distinct field paths remain distinct captures, so two editable captures of one owner, or an editable capture alongside another capture of that owner, are rejected by the same rule as written entries. Moving a captured value out is never inferred: write the capture list and `fn once` (`E-FUN-010`). Every loan, authority and region rule applies to an inferred capture exactly as to a written one (X-479, X-580).

A closure holding loans has the region of the shortest loan and cannot escape it. Passing it to a plain callback parameter (`f: fn(Line) Bool`) is an ordinary argument: the callee receives a read loan of the closure for the duration of the call, which is within the region, so `countWhere`, `map`, `filter` and every synchronous callback-taking function accept a loan-holding closure without saying so in their types. A closure is *owned* by exactly three positions: an `owned fn …` parameter, a field, and a return. A loan-holding closure may occupy such a position only when the position's type names its region (`owned f: fn(Line) Bool from threshold` as a parameter, `fn(Line) Bool from threshold` as a return type); it is never a field, because a field never stores a loan (7.7). Loaning it to a plain `fn` parameter for a call is not ownership and needs none of this. A closure holding only `copy` and `move` captures of `Shareable` values is itself `Shareable`.

A closure that captures a linear value by `move` is itself **linear** and must be declared `fn once` (a `fn` or `fn mut` could run zero or many times, so it may not own a linear value, `E-OBL-006`). A linear closure must be called exactly once on every path, or passed to an `owned fn once` parameter whose callee is bound by the same rule. Boxing as `dynamic fn once` preserves linearity.

```fortis
// reject: E-OWN-011 (at the marked lines)
let prefix = String.from("Hello")
let greet = fn[alias prefix](name: StringView) String {
  return "${prefix}, ${name}"
}
let mut counter = 0
let mut bump = fn mut[editable counter]() Void {
  counter = Int.saturatingAdd(counter, 1)
}
editable bump()             // calling a fn mut takes an exclusive loan of `bump`
// reject: E-OWN-011 — counter is loaned exclusively by `bump` until the block ends
let now = counter
```

### 8.4 Function types

A function type names the kind, parameter types (with `editable`/`owned` modes), the return type and modifiers. The value of a function with a coerced parameter takes the coercion's parameter type there, in the coercion's parameter mode (8.5):

```fortis
// illustrative
fn(Int) Bool
pure fn(StringView) Int
fn mut(editable Buffer) Void
try fn once(owned Job) Void
async fn(Request) Response
```

A callable value is assignable to a function type when its kind is at most as demanding (`fn` ≤ `fn mut` ≤ `fn once`), its parameter modes match exactly (`E-TYP-040` at the differing parameter), its modifiers are at least as strong (`pure` satisfies non-`pure`; non-`try` satisfies `try`), and, where the callable is owned by the receiving position (an `owned fn` parameter, a field, a return), its region is at least as long; a callback loaned for a call has no region requirement beyond the call itself (8.3). The callable and the receiving function type must agree on `async` (X-736): a non-async function value is not assignable to `async fn` or `async try fn`, including in bindings, arguments, returns, fields, generic arguments and qualified imports (`E-TYP-040`). Declare the function `async`, or wrap the call in an async lambda. An async value remains unassignable to a non-async type; the `try` rules are unchanged. A literal in that position may infer its captures and kind under 8.2; inference does not relax this assignability judgement (X-580). A lambda parameter with no written type inherits both its type and mode from the expected function type; a written parameter type has read mode unless `editable` or `owned` is written. The same mode comparison applies to named functions and function-typed values. Function types are nominal in their modifiers: an unconstrained callback cannot be passed where `pure fn` is required. A `from` written after a function type's result names the closure's region (`fn(Line) Bool from threshold`); when the result is itself a loan-carrying type, the `from` belongs to the result and the closure's region, if needed, is written on a parenthesised result (`fn() (StringView from s) from s`).

A callable's result is covariant in its refinement, and its parameters match exactly (X-1273, for review; D-1870):
a callable whose result's range or count lies within the function type's result is assignable to it, and one whose
result is wider, or has no refinement where the type has one, is not (`E-TYP-040`), in every position a function
value reaches (a binding, an assignment, an argument, a return, a field, a collection's element, a tuple, an optional,
a capture), since a call through a function value has the interval of its type's result (6.3). Each parameter's type,
its refinement included, must be the function type's (`E-TYP-040`). The judgement is structural: it reaches the
result's refinements through optionals, tuples, records and the type arguments of a generic type, at every depth, so
a callable returning `Box[Int<0..10>]` or `List[Int<0..10>]` is not a `fn() Box[Int<0..5>]` or a
`fn() List[Int<0..5>]`, and a function type that is itself a type argument (`List[fn() Int<0..5>]`) is judged by
this rule (X-1320, for review; D-2081). A collection's count and its element type are separate positions: a count
within the wanted one never hides an element outside it, so a callable returning `List[Int<0..10>]` is not a
`fn() List[Int<0..5>]<length: 0..10>`, and one returning `List[Int<0..10>]<length: 0..3>` is not a
`fn() List[Int<0..5>]` (X-1335, for review).

A callable's failure bound is covariant (X-805): a closed set satisfies an equal or larger written set;
an open set does not satisfy a closed bound. An unconstrained `try fn` is open. An interface implementation's
written or inferred set must satisfy its member's written bound; callers through that interface see the bound.
A module boundary without a written bound remains open, as does an unaudited foreign operation. The inferred
summary is still shown in the declaring module, without making an unwritten exported promise.

A callable stored in a tuple, optional, anonymous record, class or homogeneous collection keeps its function
signature, including its kind, parameter modes and `try` and `async` modifiers (X-790). Calling an anonymous record's function field,
`holder.work(args)`, invokes that field's value with the same argument evaluation order and outcome handling as
calling a local function value: it has the field's signature, effects, `try` outcome, `recovers` and result type, exactly
as `(holder.work)(args)` has, and a member that is not a field is `E-NAM-001` (D-932). The receiver is evaluated once. A field call does not invent an instance method. A class field retains its parenthesised call spelling,
`(holder.work)(args)`.
Different callable bodies returned by separate `return` statements of one function are permitted when each satisfies the
result signature; their representation is an inline choice of concrete environments, without implicit boxing
(X-791). Only the chosen environment is constructed, invoked and destroyed.

The backend represents each lambda as a concrete environment type; generic callers are monomorphised. Parameter
modes are preserved through a function value as through a named call (X-594): an `owned` parameter receives the
value, including a fresh argument, and an `editable` parameter receives an exclusive loan. A heterogeneous collection of closures needs the explicit type `dynamic fn(…) …`, which is a boxed, owned representation and allocates on creation, unless its element type is a declared `fn` type: a `List` or `Map` of a declared `fn(…) …` element type may hold different lambdas, given one `set` or `push` at a time or together, `List.of(f, g)` or `[f, g]` where that element type is expected (`let fs: List[fn(Int) Int] = [f, g]`), without a box (the owner's decision of 9 December 2026; D-2572); a binding annotated so and given one lambda takes a different one by `push` or `set` later. Another generic function's type parameter still takes one closure: `pair(f, g)` for `pair[T](a: T, b: T) List[T]` is `E-TYP-040` even where a `List[fn(Int) Int]` is expected. With no expected element type the first lambda still fixes it, and a second, different one is `E-TYP-040`. An element type that holds a function in an optional, a tuple or a record (`List[(fn(Int) Int)?]`, `List[(String, fn(Int) Int)]`) is not a declared `fn` element type. The conversion from a concrete callable to `dynamic fn` contributes `alloc` at the conversion site, whether in a binding, assignment, argument, return or aggregate constituent; moving an already boxed callable does not create another box (X-761). Universal boxing of closures is forbidden. A returned collection or generic holder of one closure type retains that concrete environment type; returning it does not introduce `dynamic fn` or boxing (X-698).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-08-01 | Every function MUST state parameter types and the success return type, which a function or method head MAY leave out when it is `Void` and a lambda as 8.2 allows (inferred parameter types; an expression body's inferred return type) (X-345); modifiers MUST follow the order in 8.1. A variadic parameter MUST NOT be declared outside the standard library (6.2; `E-TYP-187`, D-3027). (old SYN-001) | Grammar corpus; inferred-result fixtures. |
| LANG-08-02 | Every lambda MUST list its captures (no brackets when it has none) and declare its kind, except a directly loaned literal as defined in 8.2, whose captures and kind MUST be inferred under 8.3; a body needing a stronger written kind or an inferred kind incompatible with its parameter MUST be rejected (X-479, X-580). (old FUN-001, FUN-002) | Capture/kind corpus. |
| LANG-08-03 | Names not in the written or inferred capture list MUST be inaccessible in the body (X-580). | Negative corpus. |
| LANG-08-04 | Callable assignability MUST follow 8.4; the backend MUST NOT box closures unless `dynamic fn` is written. (old CMP-004 part) | Codegen inspection. |

### 8.5 Parameter coercions (X-1413)

A **coercion** is a function declared with the modifier `coercion`. A parameter that writes `coerced by` and the
coercion's name after its type is a **coerced parameter**: each argument passed to it is given to the coercion when
the function is entered, and the function sees the coercion's result, of the parameter's written type. A coercion
runs only where a parameter names it, and is an ordinary function that any code may also call. Nothing is coerced
by type: the parameter names the function, so a reader, and an editor's "go to definition", follows the name to the
code that runs. The words `coercion` and `coerced by`, a head that writes only the type the body sees, and coercions
of one argument are the owner's decisions of 9 December (X-1413, Q54 to Q56).

```fortis
// accept
import fortis.text { Text }

const maxArguments = 100_000

// A width as the padding helpers take it.
export coercion func clampWidth(n: Int) Int<0..1000> => Int.clamp(n, 0, 1000)

// A position on the command line; a longer command line is refused.
try coercion func argumentIndex(n: Int) Int<0..maxArguments> => n as Int<0..maxArguments> or fail

pure func rule(width: Int<0..1000> coerced by clampWidth) String => "${width}"

pure try func following(position: Int<0..maxArguments> coerced by argumentIndex) Int => position + 1   // proved

pure func key(name: String coerced by Text.lower) Int => name.scalarCount()
```

**Declaration.** A coercion is a free function or an associated function (9.3) with exactly one parameter and a
written result type. The parameter is not `editable`, has no default and is not itself coerced, so coercions never
chain. A coercion is `pure` (11.1): `coercion` implies it, and its body is checked as a `pure` body. It may also be
`noalloc` and `try`; it is never `async` or `recovers`, never generic (nor an associated function of a generic
type), never a method with a receiver, a lambda, a function type, a member of an interface or a mixin, or a `trusted`
signature outside the standard packages. Its result is any type but an `Outcome` (a coercion that can fail is
`try`), `Void` or `Never`, and a loan only `from` its parameter. Anything else is `E-TYP-185`. `coercion` is a
single-word modifier written last, directly before `func` (8.1); written elsewhere it is `E-SYN-014`.

**The coerced parameter.** `name: T coerced by c` names `c` as a call names its callee: a function of the module or
one it imports (`clampWidth`), a function of a module imported whole (`widths.clamp`), or an associated function
(`Text.lower`, `text.Text.lower`). A name that resolves to a function without `coercion`, to a method or to anything
but a function is `E-TYP-186`, and one that resolves to nothing `E-NAM-001`. The parameter's **accepted type** is
`c`'s parameter type and its **body type** is `T`; `c`'s result type must be assignable to `T` (`E-TYP-040`, or
`E-REF-001` for a refinement the result's interval is not within). A caller passes an argument of the accepted type
in `c`'s parameter mode, with the call-site markers that mode needs (7.5). A coerced parameter writes no mode of its
own: `owned` or `editable` on it is `E-TYP-186`, as is `coerced by` on the parameter of an interface or mixin member,
an aspect, a test or a property, on a variadic parameter, and on an endpoint's caller (`who`, whose type, written
or accepted, implements `Identity`): the caller is made by the authenticator's `identify:` before `scopes:` and
`auth:` judge it, and a coercion would run after them (Platform 4.1; X-1417); the entry `main`'s
parameters are the runtime's, and
one written with `coerced by` is not one of the forms of 4.6 (`E-NAM-005`). The grammar admits `coerced by` on
a declared function's or method's parameter only, so it is never written on `self`, a lambda's parameter or a
function type. An exported function's coercions, and those of an exported type's exported method, are exported
(`E-TYP-186`), so a reader of its API can follow each name.

**What runs.** A function with coerced parameters, entered, first binds each coerced parameter, in parameter order,
after every argument has been evaluated (5.7): `let name: T = c(argument)`, or `let name: T = c(argument) or fail`
when `c` is `try`, where `argument` is the value the call passed and has no name in the function. Then its aspects'
hooks (11.8) and its body run, and see the coerced values. A `try` coercion's failure is the function's failure: the
function must be `try` (`E-ERR-001`), its failure set includes the coercion's (10.1), and the failure does not reach
the function's own `on failure` handlers, which surround the hooks and the body. The coercion's effects join the
function's summary (11.3), so an allocating coercion is refused in `noalloc` code (`E-EFF-001`). The function owns
a result the coercion returns owned, as an `owned` parameter, and reads a trivial one (6.11) as a read parameter; a
result `from` the coercion's parameter is a loan of the caller's argument, as a read parameter is (7.6). A coercion always runs: nothing skips it because an argument already has the body type.
An `async` function's coercions run when its deferred call starts, as its aspects' hooks do (12.3).

**Everything else is a call.** A default (5.8) is an argument the caller did not write: it has the accepted type and
is coerced like any other. Named arguments and puns bind a coerced parameter by its name. A function value (8.1,
8.4) has the accepted types, and calling it runs the coercions, which belong to the function. A call of the function
in its own body is an ordinary call, and coerces its arguments again. An implementation of an interface (9.5)
matches the interface's parameter by its accepted type: the coercion and the body type are the implementation's own.

```fortis
// reject: E-TYP-185, E-TYP-186 (at the marked lines)
coercion func first(a: Int, b: Int) Int => a                // reject: E-TYP-185 — a coercion takes exactly one parameter

pure func half(n: Int) Int => n / 2

func shown(n: Int coerced by half) String => "${n}"         // reject: E-TYP-186 — `half` is not marked `coercion`
```

Name a coercion where it says something the body should not have to: at a boundary, where a wire model becomes a
domain value, or where several functions share it. A clamp or a default that one function needs stays in that
function's body.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-08-05 | A coercion MUST be a `pure` function of one non-`editable` parameter with the restrictions of 8.5 (`E-TYP-185`); a coerced parameter MUST name a coercion visible where the function is, in a position 8.5 allows (`E-TYP-186`), whose result is assignable to the written type (`E-TYP-040`, `E-REF-001`); callers MUST be checked against the accepted type; the coercions MUST run once per call, at entry, in parameter order, before the function's aspects' hooks and body, with their failures and effects the function's, alike on every backend (X-1413). | Accept, reject and execute corpus on the interpreter, the VM and native code; both checkers give the same records. |

## 9. Classes, interfaces, mixins and enums

### 9.1 Classes

```fortis
// illustrative
[export] [trivial] class Name[TypeParams] [derive I1, I2] [implements I3, I4] [with M1, M2] {
  [export] field: Type
  [export] field: Type = constantDefault
  [export] … func method([editable | owned] self, params) Ret { … }
  [export] … func associated(params) Ret { … }
  cleanup(editable self) [Void] { … }
}
```

A class is a nominal product type with fields and methods. There is no inheritance, no virtual dispatch between classes and no runtime member lookup. Fields are private unless exported (section 4.4). Field defaults are constant expressions. Fields, methods, associated functions and constants of one class share one namespace; a name declared twice is rejected (`E-TYP-070`).

### 9.2 Construction

Every class has a **generated constructor** `Name(field: value, …)` taking every field as a named argument (fields with defaults may be omitted); a field may be given by a pun, `Item(sku, wanted)` for `Item(sku: sku, wanted: wanted)` (5.8, X-345). A class that derives `Default` also has `Name.default()`, which takes no arguments (6.10, X-345). It is callable only where every field is visible. Field arguments that are existing ownership-bearing places need a marker exactly as in 7.5; the constructor takes ownership of every argument. All fields are initialised by the constructor; there is no partially constructed object visible to source.

A constructor call may take a **spread**, `...copy p` or `...move p`, where `p` is a place of a class or record type whose fields are visible at the call. It fills every field of the target that the source has with the same name and the same type (or a type with `From` of it), and nothing else; remaining fields are given explicitly after it, and a field given both ways is an error. A target field with no source counterpart, no explicit value and no default is `E-TYP-050`; defaults are applied last, after the spread and the explicit fields. The two forms differ in what happens to the source:

- `...copy p` copies the taken fields (each must be `Copyable`) and leaves `p` untouched.
- `...move p` consumes the whole of `p`: the taken fields move, the fields the target lacks are dropped, which is an error if any of them is linear (`E-OBL-007`), and `p` may not have a `cleanup`. There is no partial move.

Evaluation order is the spread first, then the explicit fields, left to right. This is how a value is projected into a narrower type (a response from a row) without naming each field.

```fortis
// accept
let response = CustomerResponse(...copy customer)
let summary = CustomerSummary(...copy customer, invoiceCount: count)
```

A class whose construction must validate or may fail provides an **associated function**: a function declared inside the class without a `self` parameter, called as `Name.function(…)`. Associated functions are the only path to a value whose fields are private, which is how a `type` newtype's or a class's invariants are enforced against every caller, including decoders and generated code.

**Factory-only classes (D-1182, D-2330, D-2961).** A class with a field that is not exported and an exported associated function that makes it is factory-only: its constructor is callable only in its own module (4.4), so every other module makes one through that function, which keeps the class's invariants. Constructing one elsewhere is `E-NAM-004`, as for any class whose fields are not all visible, and that one record is the construction's only finding: the fields it lacks and the shape of its arguments are not reported beside it, and its value is unknown, so nothing that follows from it is either. A spread (`...copy p`) takes only the fields visible at the construction. When the class has an exported associated function that returns it and takes the arguments given (`Ticket.issue`, `Shared.create`, `List.default()` for none and `List.of(1, 2)` for some), or exactly one exported associated function (`Sqlite.open`, which gives the `Database` it opens), the record names it, and when it takes the arguments given its correction writes it after the class's name and written type arguments, with the arguments as written (`List[Int].default()`) and, for a `try` function whose outcome the source does not handle, ` or fail` where that may stand (none where a field is given by name, or the construction takes a spread); for a type a literal writes, a construction with no arguments is corrected to that literal where the expected type takes it (`Int()` to `0`, `Bool()` to `false`; none for `Int<1..10>`). This is how the standard library declares the values a program only receives or makes through a factory: the kits' handles (`Sqlite`, `Client`, `Response`, `Tls`, `RunningServer`, `Application`, `Routes`, `PublicProblem`, `Authenticator`) and the core's (`Shared`, `Weak`, `Mutex`, `MutexGuard`, `AtomicInt`, `AtomicBool`, `Task`, `Future`, `Scope`, `Outcome`, `Builder`, `File`, `Path`, `Secret` and the rest), and the core value types and collections, which literals write or factories make (`Int`, `String`, `Bool`, `Decimal`, `Duration`, `List`, `Map`, `Set` and the rest), each with a private field of type `Void` where the runtime holds the value; any module may declare a class the same way, and an authority inside such a value (`Shared[Network]()`) is refused by the same rule.

```fortis
// accept
class Ticket {
  number: Int<1..999>
  export func issue(n: Int<1..999>) Ticket => Ticket(number: n)
}
```

In another module `Ticket(number: 5)` is `E-NAM-004`, and `Ticket()` is too, with the correction `Ticket.issue()`. Fortis 1.0 declared the library's handles without fields, so both checkers accepted `Sqlite()`, `Client()`, `File()`, `Shared[Int]()` and `Int()`, which never had one meaning: native code and the interpreter refused them, and only the VM built an empty value. Declaring them with a private field refuses those constructions, a soundness fix that 4.8 allows (the owner's decision of 10 December 2026, and the integrator's applying it to the core's handles).

### 9.3 Methods

A class may also declare associated constants (`const columns = …`), referenced as `Name.columns`, and so may an enum. An associated constant is a constant like a module's (5.1): its type is the one written, or else its initialiser's; inside a constant expression of its module it stands for its value; one built from itself is `E-TYP-040`; and it is private to its module unless marked `export` (4.4). It belongs to its type, not to a value, so it is read only as `Name.columns`: `value.columns` and `self.columns` are `E-NAM-001`, whose correction writes `Name.columns` where the receiver is a path of names and `Name` reaches the type, outside a mixin's body, whose text names no class it is applied to (X-1317, X-1318, for review). A constant read through a value where it is not visible (`b.secret` from another module) is `E-NAM-004`, as `Box.secret` there is, with no correction, since `Box.secret` would not fix it (X-1335, for review). `Name.columns` is an immutable place (7.2): `Name.items.push(3)` and `let mut a = Name.items` are `E-OWN-001` (X-1333). A method is a function declared inside a class whose first parameter is `self`. The receiver forms are `self` (read loan), `editable self` (exclusive loan) and `owned self` (consumes the value); the mode word precedes `self` just as it precedes a parameter type. Inside a method, fields are accessed as `self.field`. A method is invoked as `value.method(args)` for a read receiver, `editable place.method(args)` for an exclusive receiver and `move place.method(args)` for a consuming receiver (7.5); the `editable` may be left out wherever it could be written: a place rooted in a `let mut` binding, an `editable` parameter, an `editable` or `move` capture, an exclusive loan or the method's own `editable self` (7.5, X-345). A reviewer therefore sees at the call, or in the declaration of the place it names, whether the receiver can change. A method declared `pure` may write through `editable self` (that write is its footprint, section 11.3) but may not perform I/O, read nondeterministic sources, suspend, block or write to anything else. A module may add methods to a type it did not declare with an `extend` block (9.9); they are called like the type's own.

### 9.4 Cleanup

A class may declare `cleanup(editable self)` (with `Void` written or left out, 8.1), run when a value is destroyed (7.9), before its fields are dropped. `cleanup` cannot be `try` or `async`, cannot be called directly (`E-TYP-040`), and its effects are part of the effect summary of every function that may drop the type. A failing finalisation (`flush`, `commit`) must be an explicit method the caller invokes; `cleanup` can only release.

### 9.5 Interfaces

```fortis
// accept
export interface Renderable requires Displayable {
  pure func render(self) String
  func reset(editable self) Void
  func create(name: String) Self    // associated: no self
  const limit: Int                 // associated constant
}
```

`dynamic I` names a dynamic-eligible interface. A type parameter, class, enum, nominal alias or refinement
is not an interface, even if it implements one (`E-TYP-172`). This applies wherever a type is
written, including parameters, results, fields, variant payloads, aliases, type arguments, constructor type arguments, `implements` clauses, `where` constraints, lambda parameter types and `is` patterns. The check precedes substitution, including while declarations are loaded; the record names the type as written, preserving any refinement (X-1115, for review).

An interface declares method signatures (including modifiers and receiver modes), associated functions and associated constants. There are no associated types in v1; an interface that needs a type parameter takes it as a generic parameter (`Iterable[T, I]`).

An interface may carry a `where` clause constraining its type parameters before its body (`interface Iterable[T, I] where I implements Iterator[T] { … }`), checked at every implementation and use: `class C implements Source[Int]` with `interface Source[T] where T implements Tag` is rejected when `Int` does not implement `Tag` (`E-TYP-080`), and so is the type `dynamic Source[Int]` wherever it is written (`E-TYP-090`, the code an unmet bound has at a call, 6.10). An interface may **require** other interfaces: `interface Hashable requires Equatable { … }`. A type implementing `Hashable` must also implement `Equatable` (declared or derived), or the implementation is rejected naming the missing requirement (`E-TYP-080 incomplete implementation`, also the code for a missing member, an incompatible signature, an associated constant of a type that does not convert to the interface's (a class constant of a class that implements `I`, or of a `dynamic J` where `J` requires `I`, meets `const c: dynamic I` by the conversion rule and keeps its own type; DQ3, X-894, D-1009), and an unmet mixin requirement). A requirement is matched by identity and type arguments: the interface the requiring declaration's own module names, with the arguments the requirement states for the implementation's (`Svc requires Tagged[String]` is not met by an implementation of `Tagged[Int]`, nor by another module's `Tagged`, 4.4). An upcast is available only between dynamic-eligible interfaces (LANG-09-07): if `NamedShape` requires `Shape` and both are eligible, `dynamic NamedShape` is usable where `dynamic Shape` is expected. `Equatable` mentions `Self` beyond the receiver and is not dynamic-eligible, so `dynamic Hashable` to `dynamic Equatable` is not such an example (D-620). Interfaces carry no method bodies: default behaviour on top of an interface is a mixin that `requires` the interface's methods it uses (9.6). An interface with requirements and no members of its own is a **bundle** (`interface Codec requires Encodable, Decodable {}`) and is satisfied by every type that implements everything it requires, without being named, because it adds nothing that coherence would have to disambiguate. An interface with neither members nor requirements is a **marker** (`interface Authority {}`, `interface ServerContext {}`) and is implemented only by explicit declaration; automatic satisfaction never applies to it.

The standard data kit's `fortis.data.Connection` is a nominal marker even though it requires `Authority` (X-986). That prerequisite proves the authority of an existing connection; it does not make every authority a connection. Membership must be declared explicitly, as for `Db` and `Tx`. `Database`, `Console`, an integer and a generic parameter bounded only by `Authority` do not satisfy a `Connection` bound (`E-TYP-090`). This exception belongs to that resolved standard declaration, not an unrelated interface with the same name.

An explicit implementation of the core `Shareable` is checked at its declaration against the structural rule
of 12.7 (`E-TYP-080`). Naming it cannot hide a `Db`, `Tx`, mutable closure or other non-shareable field (D-1210).

Interfaces are nominal: a type implements one only by `implements`, by `derive`, or by an `implement I for T` block. Having methods with the right names is not an implementation, nor is having an extension method (9.9). The exceptions are exactly the memberless ones with requirements or structural rules: `Copyable` and `Shareable` (structural, 6.11 and 12.7) and bundles; markers are nominal. A requirement cycle (`A requires B`, `B requires A`) is rejected (`E-TYP-060`); deriving an interface a type also implements by hand is rejected (`E-MIX-001`); a `dynamic A` where `A requires B` converts to `dynamic B` without allocation. A class or enum implements an interface by listing it in `implements` and providing every member. An implementation may not strengthen a precondition (narrower parameter refinement) or weaken a guarantee (drop `pure` or `noalloc`, add `try` or `recovers`, change `async` (X-751), widen a return refinement, or drop a contract's clause; 11.2). A coerced parameter is matched by its accepted type (8.5): the coercion and the body type are the implementation's own, and an interface member writes none. Callers through the interface see the interface's contract only.

**Coherence.** A package may implement an interface for a type only if the package defines the interface or the type. Two implementations of one interface for one type are rejected. Both coherence violations, an implementation outside the defining packages and an overlap, are `E-TYP-100`. **Language 1.0 limit (X-180):** an `implement I for T` block's target must be a non-generic class or enum the program declares (however the block names it: an import alias names the declaration it resolves to), and is then exactly `T` listing `I` in `implements` with the block's methods, which are reached through the interface (a bound or a `dynamic I`); a block method `T` already has (its own or a mixin's), or that another block for `T` adds in any module of the package, is a member declared twice (`E-TYP-070`); a block for an interface `T` already implements or derives is the overlap `E-TYP-100` alone. A block for a core type (`implement Labelled for Int`), a newtype, an optional, a generic class or enum (`implement Labelled for Pair[Int]`) or any other type is `E-TYP-171`: core types and newtypes have no run-time identity of their own in Language 1.0's backends, so `==`, interpolation, the codec and dispatch through a type parameter could not honour the block, and a block for one instantiation of a generic type would need the backends to tell its instantiations apart; the full type-passing implementation lifts the limit in a later release. A generic implementation (`implement Displayable for Pair[T] where T implements Displayable`, for a `Pair` the package declares) is therefore not in Language 1.0; when a later release admits it, it is declared at module level with `implement Interface for Type { … }` and follows the same rule. Two blocks for one interface and one target type are an overlap whatever their modules; the target type is the declaration with its type arguments, so `Box[Int]` and `Box[String]` are two targets, and a block in one module of a package is seen by every module that imports its interface or its type (D-132).

**Dynamic dispatch.** An interface is not itself a type a value has: a field, variant payload, parameter or result declared with a bare interface name is rejected at its declaration (`E-TYP-040`), naming `dynamic I`, `Shared[dynamic I]` and a type parameter bounded by `I`. `dynamic Interface` is a type whose value is any implementation, dispatched at run time. It is written with an ownership form: `dynamic Interface` (owned, boxed; allocates on creation), `alias dynamic Interface` (loan), `Shared[dynamic Interface]`. An interface is dynamic-eligible only if it has no associated types, no generic methods and no method taking or returning `Self` beyond its receiver (a `Self` parameter, lent or owned, names a second value whose type a `dynamic` cannot know); `dynamic I` of any other interface is rejected wherever the type is written, a declared type, a lambda's or a `let` annotation (`E-TYP-172`), and an associated function or constant does not count, since a `dynamic` value does not reach it. A value converts to `dynamic I` only from a type that implements `I` with the written type arguments, from a type parameter whose bound grants `I` (directly or through an interface that requires it), or from a `dynamic J` where `J` is `I` or requires it; any other conversion is `E-TYP-040`: a tuple, record, function or optional value never becomes `dynamic` (D-1005). Nothing leaves `dynamic` either: a `dynamic I` value is never a class, refined, type-parameter, tuple, record or function value, at the top level or at any depth, and the one way out is a checked `is Class` pattern (9.8; DQ1, D-1004, X-894). A join is `dynamic I` whenever one of its operands is, in any order: an `if` or `match` whose branches give a class and a `dynamic I` value, or a `List.of` or other generic call whose arguments do, is `dynamic I`, each class operand converting where it is produced with every check below, and two `dynamic` operands join as the one the other requires (DQ2; X-889, X-894; D-1008). A `??` whose left side is `dynamic I?` converts its fallback; one whose left side is an optional class and whose fallback is `dynamic I` is not yet accepted (`E-TYP-040`, D-1016). A value whose destruction may block (its class's `cleanup`, or a field's drop, has `block`) cannot become a `dynamic` value, since destroying a `dynamic` value is charged as a foreign cleanup without `block` (11.3): converting one, as a return, binding, argument, field or collection element of a `dynamic` type, or through a generic instantiation whose body converts its type argument, is `E-EFF-020`. This is the owner's decision for v0.2 (X-875; D-970): destroy such a value in synchronous code, or keep the concrete type. A linear value (6.12) never becomes a `dynamic` value either, since a `dynamic I` is not linear and the obligation would be lost with it: `E-OBL-003`, as for `Shared` over a linear type (X-880). One rule judges every position a conversion reaches, at any depth: the value itself, the inside of an optional it is injected into without `present`, a tuple element and a record field each get the same checks (implementation, boxing's allocation, linearity, blocking destruction; D-970, X-880). A type argument is not such a position, nor is anything inside one: `List[C]` is not `List[dynamic I]`, `List[(C, Int)]` is not `List[(dynamic I, Int)]`, `List[C?]` is not `List[dynamic I?]` and `Shared[(C, Int)]` is not `Shared[(dynamic I, Int)]` (`E-TYP-040`; X-882), nor is `List[dynamic J]` a `List[dynamic I]` where `J` requires `I` (D-1005), so a collection's elements become `dynamic` one at a time, where each is made (`List.of(C(...))` where `List[dynamic I]` is expected, `push`). A generic body's own type parameters change none of this: inside `func make[A]`, `A` is a type like any other, so a `Hold[(C, A)]` is not a `Hold[(dynamic I, A)]` and `("s", move a)` is not an `(Int, A)` (`E-TYP-040`; D-1135), and a target whose parameters a call or a constructor binds is judged once its arguments have bound them. Nor is a callable's result, at any depth: a `fn() C` is not a `fn() dynamic I`, nor a `fn() (C, Int)` a `fn() (dynamic I, Int)` or a `fn() C?` a `fn() dynamic I?` (`E-TYP-040`), and a lambda whose result is inferred from the expected `dynamic I` converts where it returns. A loan converts nothing: a value lent to a read or `editable` parameter of a `dynamic` type makes no new value and drops nothing, so of these checks only the implementation check applies there (`E-TYP-040`, and the boxing's allocation); linearity, blocking destruction and a closure's blocking environment (X-881) are not judged, since the obligation and the destruction stay with the lender's own value (X-883). A loan converts only as a whole: a place lent to a `dynamic I` parameter, or injected into a `dynamic I?` one, is lent as the interface's value, but an element of a lent tuple or record, or the inside of a lent optional, keeps its own representation, so lending one where a `dynamic` element is expected is `E-TYP-040`; a fresh tuple, record or optional converts where it is made (DQ5; X-889, X-894; D-996). A value moved into such a parameter is not a loan (7.6). An `async` method called through `dynamic` allocates its future; such a call is rejected in `noalloc` code.

### 9.6 Mixins

A mixin contributes method implementations to classes that apply it with `with`. A mixin declares what it **requires** as method signatures, never as fields, and may not add fields, constructors or `cleanup`:

```fortis
// accept
export mixin Summarised {
  requires pure func title(self) String
  requires pure func lineCount(self) Int
  export pure func summary(self) String => "${self.title()} (${self.lineCount()} lines)"
}
```

A mixin requires methods only, never an interface (the owner's decision of 29 October 2026, Q6 of v0.1; X-526): `requires Displayable` is not a sentence of the grammar (`E-SYN-000`); a mixin that needs an interface's methods requires those methods. A requirement is a signature: the class's method of that name is compared with it as an implementation is with an interface member (receiver, modifiers and claims, parameters, result; 9.5), or the application is `E-TYP-080`, and a method the class has by derivation or through an interface it lists meets a requirement of that name. The method that meets a requirement is visible to the mixin's bodies whether or not the class exports it, since the requirement names it. This exception grants access only to the mixin declaring the requirement, not to another applied mixin or to an ordinary caller outside the class's module (X-478). A mixin's method may in turn satisfy a member of an interface the class lists. A method declared in the class takes precedence over a mixin method of the same name. Two applied mixins providing the same method name, with no class method of that name, is an error (`E-MIX-001`); the class resolves it by declaring the method itself. Mixin bodies are checked at each application site, as methods of the applying class, and see only the class's exported members (and the methods meeting its requirements), even when the mixin is declared in the same module; a mixin therefore never reads a private field (`E-NAM-004`), and a type error in a mixin body is reported at the body for each class that applies it. This includes an application from another module of the package (X-476): names written in the body resolve in the mixin's declaring module, including that module's private functions, constants and types; `self` denotes the applying class with the member visibility just described. The applying class's type parameters are not in scope in the body: no name written there denotes one, so with an applier `Box[Blue]` the body's bare `Blue` is still read as its declaring module reads it, and `fortis fmt` writes the body the same way whichever classes apply the mixin (the integrator's decision of 5 November 2026 from this section's own rule, recorded for the owner's review; D-960). A diagnostic names the mixin's source file and the line containing the offending body text, and identifies the applying class and its module. The interpreter and compiled backends use the same declaring-module scope when running the body (D-485, D-486).

### 9.7 Enums

```fortis
// accept
export enum InvoiceStatus derive Equatable {
  Draft
  Issued(at: Timestamp)
  Paid(at: Timestamp, reference: String)
}
```

Variants are UpperCamel, optionally with named payload fields. A variant is constructed as `InvoiceStatus.Draft` or `InvoiceStatus.Issued(at: now)`. The prefix is omitted inside a `match` over the enum type, and may be omitted in any position whose expected type is already that enum: a `return` in a function returning it, an argument to a parameter of that type, a field or payload initialiser, an annotated `let`, and either operand of `==` or `!=` whose other operand has that enum type or is that enum optional (X-781). In a comparison the other operand names the enum, so the bare form needs no import of it; in the other positions the enum must be in scope, declared by the module or imported (D-905, X-840). Ordered comparisons retain the existing right-operand context from their typed left operand (X-345). `return Found(customer: move customer)` in a function returning `GetCustomerResponse` is therefore complete, and so is `if severity == Error`. A bare name that also reaches a declaration in scope (a class, an error kind, another type, or a type parameter of the enclosing function or type) is ambiguous in such a position, and is `E-TYP-040` asking for the qualified form, so a name never silently changes meaning (X-345, D-922); where the module does not reach the enum by name, the correction also names the import it needs (D-928); a pattern has no qualified form, and there the scrutinee's variants are read first, as before. Where nothing expects the enum (an unannotated `let`, a generic argument no expected type fixes, a binding of another type, or a comparison with no typed operand) a bare variant would have no type, and is `E-TYP-040` asking for the qualified form (D-304). The formatter drops the prefix where the bare form resolves to the same enum and variant identity, including its type arguments, and no declaration or type parameter in scope has the variant's name (X-781, D-922). Enums are closed: every `match` must cover every variant. Enums may have methods and implement interfaces. Enum values are trivial when every payload is trivial. A variant name used where a function type is expected denotes its constructor, with the payload fields as positional parameters (`fallback: Unavailable` passes `fn(PublicProblem) GetCustomerResponse`).

Code generated from an external schema (the HTTP kit) produces a *transport* enum with an explicit `Unknown` variant and a fallible conversion to the closed domain enum; closed source enums are never silently extended.

### 9.8 Patterns and `match`

```fortis
// illustrative
match scrutinee {
  Pattern [when guard] => expression
  Pattern [when guard] => { … give value }
  Pattern | Pattern … => expression            // alternatives: no bindings, no guard
}
```

`match` evaluates the scrutinee once, tests arms top to bottom, takes the first matching arm and has no fallthrough. In expression position every arm yields a value of one unified type, using `give` in block arms. As a statement, arms are blocks or `Void` expressions. The patterns are:

| Pattern | Matches |
|---|---|
| `name` | anything; binds `name` |
| `_` | anything; binds nothing. In an owning `match` (of a fresh value, or `match move`) or a destructuring `let` it destroys what it matches, so it may match only a value or part that is not linear, or a `Failure`, which it discharges, as an `is` arm without `as` does, so the function has the `recovers` effect (10.4, 10.5; D-979); over a linear one it is `E-OBL-001`, at the top level or nested (`(_, n)`, `Has(o: _)`, `present(_)`), and a catch-all arm over a closed type stays `E-MAT-002` (X-869; D-976) |
| literal | equal value (`Equatable`); integers, strings, booleans |
| `a..b`, `a..<b`, `a..`, `..<b` | an integer scrutinee whose value lies in the interval: `..` includes the far bound, `..<` excludes it, a one-sided form runs to the scrutinee type's own limit; bounds fold as a refinement's (6.3); binds nothing; usable in payloads and alternatives |
| `Variant`, `Variant(field: name, …)`, `Variant(name, …)` | enum variant, binding payload fields by name or position. A payload field the pattern leaves out (every field, for a bare `Variant`) is matched by `_`, so in an owning `match` or a destructuring `let` it follows the `_` rule: a linear one is `E-OBL-001` and a `Failure` is discharged, adding `recovers` (X-876; D-986) |
| `present(name)`, `null` | optional |
| `success(name)`, `failure(name)` | outcome (section 10.4) |
| `is ErrorName`, `is ErrorName(field: name, …)`, either followed by `as name` | a `Failure` of a declared kind, optionally binding the whole failure (section 10.5) |
| `is ClassName`, `is ClassName as name`, `is ClassName(field: name, …)` | over a `dynamic I`, the value behind the interface when it is that class: the checked way out of `dynamic` (9.5; DQ1, X-889, X-894). The class is non-generic and implements `I`, or the pattern is `E-TYP-040`. `as name` binds the value as the class, lent in a `match` of a lent value and owned in a `match move`; field patterns destructure it as a class pattern does, so they need a moving match, name every field, bind a name or `_` each (test a field in the arm's `when`) and leave nothing for `as` (`E-MAT-002`). It covers no case of its own, so a `_` arm takes the rest |
| `Name(field: p, …)` | a class whose fields are all visible (otherwise `E-NAM-004`, as for its constructor; D-882); every field must be named (or `_` for non-linear fields); only with `match move` / `let … = move` (consuming destructure); rejected for classes with `cleanup` |
| `(p1, p2)` | tuple |
| `{ field: p, … }` | anonymous record; a field the pattern leaves out is matched by `_`, as for a variant (X-876; D-986) |
| `otherwise` | catch-all; permitted only when the scrutinee type is open (integers, strings, `Failure`), not for closed enums or optionals. A bare `otherwise` binds nothing and follows the `_` rule: in an owning `match` over a linear value other than a `Failure` it is `E-OBL-001` (X-869). A top-level `_` or bare binding pattern is likewise rejected as the last arm of a match over a closed enum (`E-MAT-002`), so adding a variant always surfaces every match that must handle it |

Patterns nest. An arm may list **alternatives**, `A | B | C => value`, which matches when any alternative does, tried left to right (X-345). `|` separates whole patterns of an arm, never parts of a payload or of another pattern. The form is narrow, so the arm body sees the same bindings, none, whichever alternative matched: an alternative binds no names (no bare name, no named or positional payload binding, no `as`), an alternative is not `otherwise`, and an arm with alternatives takes no `when` guard; each is `E-MAT-003`. Exhaustiveness counts each alternative as covering its case, as an arm of its own would: a variant of a closed enum that no alternative names is still reported (`E-MAT-001`), and a `_` alternative makes the arm a catch-all (`E-MAT-002` over a closed enum). There is no unreachable-arm check: as an arm repeating an earlier unguarded arm's case is accepted and never runs, so is an alternative that repeats a case. A **range pattern** (X-517) matches an integer scrutinee — `Int` or a sized integer type, refined or not — whose value lies in its interval: `a..b` includes `b`, `a..<b` excludes it, and the one-sided forms `a..` and `..<b` run to the limits of the scrutinee's own type. Each bound is a constant expression folding as a refinement's bound folds (6.3, X-512): an empty or inverted interval (`5..1`, `5..<5`), a bound that does not fold, or one outside the scrutinee type's own range MUST be rejected (`E-MAT-005`). A range pattern, and an integer literal pattern, also matches a scrutinee of an arithmetic newtype over an integer type (6.9), whose bounds are read as the newtype and fold and are judged against its representation's range, and over whose refined representation the range arms count for exhaustiveness as over that refinement (X-1404). A range pattern over a scrutinee of any other type is `E-TYP-040`: a newtype that does not derive `Arithmetic` (`type Score = Int<0..100>`) is not an integer scrutinee — match on the refined integer type itself, on a binding `validate` produced, or derive `Arithmetic` on the newtype. A range pattern binds no names, nests in payloads and alternatives like any pattern, and is refutable in a consuming destructure `let` as any pattern is (`E-MAT-004`, X-522). Over a refined integer scrutinee, exhaustiveness counts intervals (X-518): the unguarded arms whose intervals together cover the scrutinee's whole interval make the match exhaustive without `otherwise` (which remains permitted as the catch-all), the intervals left uncovered are named in the record (`E-MAT-001`), and guarded arms and literal arms do not count toward the coverage; an unrefined integer scrutinee keeps its catch-all requirement. The pattern establishes the scrutinee's interval before the `when` guard runs (X-713). An editable loan or write in the guard invalidates facts about the place and its owner by the ordinary rules (6.3); the body sees only the facts that survive the guard. A separate integer copy keeps its own facts. Inside an unguarded arm the scrutinee is narrowed to the arm's interval, as a `when` guard narrows (6.3), and a later unguarded arm sees the intervals the earlier unguarded arms covered removed from its scrutinee's known interval. Binding-with-subpattern (`x @ p`) is not in v1. A `when` guard is a `Bool` expression over the bindings; a guarded arm does not count toward exhaustiveness. Missing variants of a closed enum are reported individually (`E-MAT-001`).

A consuming destructure of a class is the way to take a linear field out of a linear class: `let Pending(result: r) = move p` or `match move p { Pending(result: r) => … }`; the whole value is consumed, every field is bound, and non-linear fields may be discarded with `_`. There is no partial move.

Ownership: `match p` takes a read loan of the place for the match, and payload bindings are read loans. `match move p` consumes the place, and payload bindings own their values. `match` of a fresh value (a call result) owns it, and so does `match copy p`, since `copy p` is a duplicate of its own, independent of `p` (7.5): its payload bindings own their values, as `match move c` of a copy `c` does (D-2571, D-2811, for review). Binding a linear payload (an `Outcome` inside an enum) requires the owning form and the arm must consume it.

`if let present(x) = e` and `while let` are one-arm forms of a `match` over an optional, with a `null` arm that runs the `else` block or leaves the loop (5.2, 5.3; X-1414).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-09-01 | Inheritance, runtime member lookup and reflection-based construction MUST be absent. (old OO-001) | Grammar and negative corpus. |
| LANG-09-02 | The generated constructor MUST be callable only where every field is visible; private fields MUST be settable only inside the module. | Visibility corpus. |
| LANG-09-03 | Implementations MUST NOT strengthen preconditions or weaken guarantees; coherence MUST hold. | Substitution corpus. |
| LANG-09-04 | Mixins MUST require methods only and MUST NOT add state; a requirement MUST be met by a method of a compatible signature, and a mixin body MUST be checked at its application against the class's exported members; conflicts MUST be rejected. | Mixin corpus. |
| LANG-09-05 | `match` on a closed type MUST be exhaustive without `otherwise`, with each missing variant named; the alternatives of an or-pattern MUST each count as covering their case, MUST bind no names and MUST NOT be `otherwise`, and an arm with alternatives MUST NOT take a guard (X-345). (old ERR-006) | Pattern corpus; or-pattern corpus. |
| LANG-09-06 | Pattern binding ownership MUST follow 9.8. | Owning/borrowing match corpus. |
| LANG-09-07 | `dynamic I` MUST name a dynamic-eligible interface (`E-TYP-172`), and a value MUST convert to `dynamic I` only from a type that implements `I`, a type parameter whose bound grants `I`, or a `dynamic J` where `J` requires `I` (`E-TYP-040`). | Eligibility and conversion corpus; checker agreement. |

### 9.9 Extensions

```fortis
// illustrative
extend Type {
  [export] [Contract …] [pure] [noalloc] [async] [try] [recovers] func name([editable | owned] self, params) Ret { … }
}
```

An **extension** adds methods to a type that a module did not declare, or to a refinement of one, without changing the type (X-1403). With `extend Int<1..9999> { export pure func isLeapYear(self) Bool { … } }` in `shop.calendar`, a module that writes `import shop.calendar { isLeapYear }` may call `year.isLeapYear()`. `extend` is a contextual word (Appendix A): it opens an extension only as the first word of a top-level declaration, and is an ordinary name everywhere else, so a program that names a function, a parameter or a binding `extend` keeps its meaning (4.8). The block has no `export` and no aspect of its own (`export extend` and an aspect line before `extend` are `E-SYN-000`): each member is exported or private as a class member is (4.4).

```fortis
// accept
extend Int<1..9999> {
  // Whether the year is a leap year.
  export pure func isLeapYear(self) Bool {
    if self % 400 == 0 {
      return true
    }
    if self % 100 == 0 {
      return false
    }
    return self % 4 == 0
  }
}

pure func leap(year: Int<1..9999>) Bool => year.isLeapYear()
```

**Targets.** The type after `extend` is the block's **target**. It is a type the module can name: a built-in type (6.2), a refinement of one in a form of 6.3 (`Int<0..>`, `List[Quote]<length: 1..>`), a class, an enum, a newtype, or a generic type whose every type argument is a concrete type, written whole (`ListView[Line]`, `Map[Size, Int]`, `List[dynamic Priced]`; 6.10). Any module may extend any type it can name: its own, a dependency's or a core type (the owner's decision of 9 December). A type parameter, an interface or `dynamic I`, an optional `T?`, `Outcome[T]`, `Future[T]`, `Task[T]`, a tuple, an anonymous record, a variant map, a function type, a type written with `alias` or `editable`, `Void`, `Never` and an `error` declaration are not targets (`E-TYP-190`); an ill-formed refinement is `E-TYP-020`, as anywhere (6.3). A type argument of a target is never a type parameter in Language 1.1: `extend List[T]` with no type `T` in scope is `E-NAM-001` (generic targets wait for a later release; the owner's decision of 9 December).

**Members.** Every member is a method: a method head whose first parameter is `self`, `editable self` or `owned self`, with a body, optionally followed by an `examples` block (14). A field, an associated function (a head with no `self`), a constant, a conversion, a `cleanup`, an `inject` or an aspect in an extension is `E-TYP-191`. A member's name is never a keyword (`E-SYN-002`), since no import could name it (4.3). A member's modifiers, named contracts, `fails` clause, `from` result, parameters and type parameters mean what they mean on any method (8.1, 11), and its effect summary is computed as a function's (11.3).

**Names.** An extension method does not enter the module's namespace of values and types (4.5): it is an **extension name** of its target. Two extension methods of one name **overlap** when one receiver could reach both (below): their targets are the same type once refinements are removed, or one is `StringView`, `BytesView` or `ListView[T]` and the other `String`, `Bytes` or `List[T]` with the same `T`. A member with the name of a member of its target (a method, a field, an associated function or constant, a method a collection newtype forwards (6.9), a core type's method), whatever that member's visibility, is `E-TYP-070`, as a method declared twice in a class is; for a view target so is the name of a member of the owning type that reaches it (`List[T]`'s `push` for an extension of `ListView[T]`), since that receiver would find its own member first; and so is a member that overlaps another extension method of the same module. Members of one name whose targets do not overlap (`label` on `AccountClass` and on `Problem`) are distinct.

**Scope.** A module's own extension methods are in scope throughout it. Another module brings them into scope only by naming them in a braced import (4.3): `import shop.text { slug }` brings every exported extension method named `slug` that `shop.text` declares, and the module's top-level declaration named `slug` if it has one. A plain import (`import shop.text`, which binds `text`) brings no extension method. An extension name brought into scope where another of that name already is, by the module or an import, and that overlaps it, is `E-NAM-001` at the import, as a name imported twice is; extension methods of one name that do not overlap may come from several modules. An imported extension name is unused-checked like any imported name (`E-NAM-007`); a call that resolves to it is its use. An extension method of a test-only module follows 4.3's restriction to test bodies (`E-TYP-120`).

**Calls.** A call `r.m(args)` or `r?.m(args)` (6.8) takes the members of `r`'s type first, as 9.3 and 6.9 give them. Only when the type has no member named `m` are the extension methods named `m` in scope considered; since a member's name and overlapping extensions are refused above, at most one applies, and nothing is ranked. The receiver `r` **reaches** an extension when `r`'s type, with its refinement removed, is the target with its refinement removed, type arguments compared invariantly (6.3), or, for a read (`self`) receiver only, when `r` is a `String`, `Bytes` or `List[T]` and the target is `StringView`, `BytesView` or `ListView[T]`, lent as a read argument is (7.6). A newtype reaches only its own extensions, never its representation's, and a representation never reaches a newtype's (6.9); a collection newtype forwards its representation's methods (6.9), not its representation's extensions. A call that reaches no member and no extension in scope is `E-NAM-001` (`Int has no method isLeapYear`). An extension method is called on its receiver and nowhere else: its name alone (`slug(x)`) names nothing (`E-NAM-001`).

**Receivers.** The receiver is passed as the method's first argument, in the receiver's mode and with the markers of 7.5 and 7.6: a read receiver takes none; an `editable self` receiver is written `editable p.m()`, the marker left out where the place's declaration already shows it may change (X-345); an `owned self` receiver is written `move p.m()`, and a trivial or fresh one takes no marker. A **refined target** is a precondition on the receiver, proved at the call by the rules of 6.3 as an argument of the target's type is: `3.times(f)` is proved, while `count.times(f)` for an `Int` that nothing has narrowed is `E-REF-001`, naming the receiver's interval and the target; a test narrows it, or `as` converts it (6.13). An `editable self` receiver is compared invariantly, as every `editable` loan is (6.9, X-712): its place's declared type is the target exactly, or the call is `E-TYP-040`. A length-refined target has no `editable self` member (`E-REF-003`, 6.3).

```fortis
// reject: E-REF-001 (at the marked line)
extend Int<0..> {
  // Calls body with 0, 1, … up to one less than this number; zero calls nothing.
  export func times(self, body: fn(Int<0..>) Void) {
    for i in 0..<self {
      body(i)
    }
  }
}

func ticks(count: Int, known: Int<0..10>) {
  known.times(fn(n) { })
  if count >= 0 {
    count.times(fn(n) { })
  }
  count.times(fn(n) { })         // reject: E-REF-001 — an Int is not proved within Int<0..>
}
```

**Bodies.** A member's body is checked as a method of its target written in the extension's module. `self` has the target's type, refinement included; it reaches the target's members that are visible in that module and no others (a field of another module's class that is not exported is `E-NAM-004`), and a newtype unwraps (`self as Int`) only in its own declaring module (6.9, X-552).

**What an extension is not.** An extension method implements nothing. It does not satisfy an interface's member, so a type with an extension named like an interface's method still does not implement the interface (`E-TYP-090` at a bound, `E-TYP-080` at `implements`); it does not meet a mixin's requirement (9.6), and in a mixin's body `self` reaches no extension; it is not reached through `dynamic I`; and a type parameter reaches none, even where the type it is instantiated at would (6.10, D-913). The operators, interpolation, the codecs and hashing never call one. Like every instance method it is called on its receiver and never taken as a value (8.1). 9.5's Language 1.0 limit (X-180) stands. The 1.1 standard library declares no extension (the owner's decision of 9 December).

**Authority.** An extension holds nothing: it has no fields, captures nothing and is not a value, so a member has authority only through a parameter, or through its receiver where the target is a capability type, written in its signature (11.6). Checked architecture (4.7) judges each member as a declaration of its module and each import as an import.

**Running.** An extension method is a function of its module whose first parameter is its receiver. The checker resolves every call to it, and every backend makes a direct call, with nothing at run time that the same function called plainly would not do: no table, no lookup by name, no allocation.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-09-08 | An `extend` block's target MUST be a type 9.9 admits (`E-TYP-190`) and its members MUST be methods (`E-TYP-191`); a member MUST NOT have the name of a member of its target or overlap another extension method of its module (`E-TYP-070`); an import MUST NOT bring an overlapping extension name into scope (`E-NAM-001`). | Accept and reject corpus; both checkers give the same records. |
| LANG-09-09 | A call MUST reach an extension method only when its type has no member of that name and the method is declared in the module or imported by name; a refined target MUST be proved of the receiver (`E-REF-001`); receiver modes and markers MUST be a method's; an extension MUST NOT implement an interface, meet a mixin requirement or be reached through a type parameter or `dynamic`; every backend MUST call it directly. | Accept, reject and execute corpus on the interpreter, the VM and native code; a package fixture with a dependency that exports an extension. |

## 10. Outcomes and failures

### 10.1 Fallible functions

`try func f(…) T` returns `Outcome[T]`: either `success(value)` or `failure(failure)`. These two words are pattern forms; a test or adapter that needs to build an outcome by hand uses `Outcome.success(v)` and `Outcome.failure(move f)`. Inside its body `return v` produces success and `fail f` produces failure. The operand of `fail` must have type `Failure` (`E-TYP-040` otherwise, X-806). A call to a `try` function needs no prefix; the result is an `Outcome[T]` value that is **linear** and must be consumed by one of the operations below before the end of the enclosing block. The success value is never accessible without consuming the outcome. Each `try` invocation adds exactly one outcome layer (X-793). If its success type is `Outcome[T]`, returning an inner failure produces `success(failure(f))`, not an outer failure; consuming the outer success leaves the inner outcome and its obligation intact. Only `fail` propagates a failure from that invocation. The same rule applies to expression bodies, closures and explicit `Outcome.success` construction. A `try` coercion of a coerced parameter (8.5) is one of the ways its function fails: the function is `try`, and the coercion's failures join the set `fails` bounds (X-1413).

```fortis
// reject: E-OBL-001, E-TYP-040 (at the marked lines)
import acme.accounts { CustomerId, loadAccount, save }
func a(id: CustomerId) Void {
  loadAccount(id)                        // reject: E-OBL-001 — outcome dropped at end of block
}

func b(id: CustomerId) Void {
  save(loadAccount(id))                  // reject: E-TYP-040 — save expects Account, got Outcome[Account]
}

try func c(id: CustomerId) Void {
  let account = loadAccount(id) or fail  // accept
  save(account)
}
```

### 10.2 Consuming operations

| Operation | Effect on the obligation | Available in |
|---|---|---|
| `e or fail` | propagates the failure from the enclosing `try` function | `try` functions |
| `e or recover v` | discharges the failure, yields `v` (lazily evaluated); adds the `recovers` effect | anywhere |
| `e catch name { … }` | binds the failure as `name` inside the block, which must end in `recover v`, `return`, `fail`, or a `Never` call; see 10.4 | anywhere |
| `match e { success(x) => …, failure(f) => … }` | the `failure` arm must consume `f` | anywhere |
| `report e` (where `e: Failure`) | consumes; `report e as receipt` also binds `Report`, an inert receipt | functions with the `io` effect |
| `move`/pass to an `owned Outcome[T]` or `owned Failure` parameter | transfers | anywhere |
| store into a linear container or field | transfers | anywhere |
| `fail e` (where `e: Failure`) | propagates | `try` functions |
| `expect e fails [ErrorName]` | consumes the outcome and checks its failure kind (14, X-771) | test code |

Bare `or value` does not exist: every discard of a failure is spelled `recover`. There is no `?`, no `try` at call sites and no `unwrap`.

**`map` on an outcome (X-479).** An `Outcome[T]` has one method, `map[U](owned self, f: pure fn(T) U) Outcome[U] where U: linear`, which consumes it: a success becomes the success of `f` applied to its value (read loan), and a failure passes through unchanged with `f` not called. The result is an outcome like any other and is handled on the line: `parse(text).map(fn(n) => n * 2) or recover -1`. The receiver of `map` is a `try` call's result or a place written `move result.map(f)`, since the method takes `owned self`. It is the only helper: `or fail`, `or recover`, `catch` and `match` are the ways to handle a failure and `annotate` is the way to add context (10.6), and a `map` over the failure, an `andThen` or an `unwrapOr` would each be a second spelling of one of them. The collection methods `tryEach`, `tryMap` and `tryFold` (6.7) are `try` functions of this kind: each returns an outcome that is handled on the line.

### 10.3 Failure values

`Failure` is the single failure type. It carries a stable `code` (`StringView from static`, dotted, declared by an `error` declaration), a typed payload, an origin (module, function, line) and an optional cause chain. The origin is where the failure first appears as the value of an expression written in the program: the constructor that made it, or the call, conversion or operator that received it from the runtime library or a library body; `annotate` keeps it (X-1218, for review; D-57.3). `Failure` is linear and not copyable. It has no constructor of its own: a failure is made by an `error` declaration's constructor, which gives it its kind and identity, and `Failure(…)` is `E-TYP-040`, as `Void()` is; where it is written `Failure(code: "a.b")`, the record's correction declares `error AB { code: "a.b" }` and calls `AB()` (D-2015; X-1306, for review). Each call is its own record, two on one line included, and the module declares a name once: where several calls take one name, the first in the module declares it and the others' corrections only call it, and a call whose code differs from that declaration's gets no correction (D-2053; X-1311, for review). A failure created by `fail ErrorName(…)` in a `pure` function is deterministic: it reads no clock and allocates no identifier. The bounded representation (payload up to 64 bytes inline) satisfies `noalloc`; a payload that cannot be bounded makes the failure allocate and the function non-`noalloc`.

```fortis
// accept
import fortis.money { Currency }
export error CurrencyMismatch {
  code: "billing.invoice.currency_mismatch"
  payload { expected: Currency, found: Currency }
  message: "Line currency ${found} does not match invoice currency ${expected}"
}
```

An `error` declaration defines a failure kind: a constructor `CurrencyMismatch(expected: …, found: …)` producing a `Failure`, a pattern `is CurrencyMismatch(…)`, and a display template. The `message` string is a template, not an interpolated expression: `${name}` in it may name only payload fields (any other name is `E-NAM-001`), and is rendered when the failure is displayed. The template is kept as written between its quotes, and rendering replaces each `${name}` with that payload field's text, as a record's `payload` shows it, on every backend (D-340). A failure record writes its payload wherever it is reported, so no payload field holds a `Secret[T]` or a `PasswordHash`, at any depth, a library class's private fields included (the mail kit's `SmtpLogin`, an `Authenticator`): such a field is `E-TYP-090` at the error (D-3067, D-3112). Codes are unique per package and stable across versions (below). Distinct packages may use the same public code: `is ErrorName` and a named failure expectation compare the resolved error identity, not the code alone (X-774, D-786). The payload fields are trivial or `String`/`Bytes` with a declared length bound, so that failures are bounded and serialisable without secrets. A record's text form lists the payload's fields in the order the `error` declares them, however a constructor call orders its arguments, on every runner; the JSON record sorts its keys (X-1227, for review; D-1755). The text form also writes each control character of the failure's code and place, a payload value, the message or a note as an escape, and each line or paragraph separator (U+2028, U+2029): the line feed, tab, carriage return and NUL as `\n`, `\t`, `\r` and `\0`, and any other (C0, DEL, C1, U+2028 or U+2029) as `\u{HEX}`, so a record's text never breaks a line, starts another record's line or drives the terminal (X-1228, X-1295, for review; D-1759, D-1961, D-1962). The JSON record keeps the characters themselves, and every backend writes it as the interpreter does: keys sorted, and each character outside printable ASCII as a `\uXXXX` escape, so a record is one line and its bytes are the same on every backend (X-1295, for review).

**The code is required and comes first** (X-1364, for review). It is the stable name that logs, HTTP answers and callers match on, so no rule makes one up for a declaration that leaves it out: that declaration is `E-SYN-000`, whose message says that the error needs a `code`, and whose correction writes a suggested one where an edit leaves a declaration that reads. The suggestion is the module's name, a dot and the error's name, each in snake case (an underscore before each capital that follows a lower-case letter or a digit, then lower case; D-2360): `orders.too_many` for `TooMany` in the module `orders`. A package keeps the errors it exports in a module named `errors` (`src/errors.ft`, and in a large package one in each folder; a convention, not a rule: the owner's decision of 9 December 2026, X-1401), so in a package's module whose name ends in `errors` that part is left out, and where nothing is left the package's name stands in its place: `shop.too_many` for `TooMany` in `src/errors.ft` of the package `shop`, `billing.too_many` in `src/billing/errors.ft`. A file outside every package is the module its file name gives; any run of characters in a module's name that a code does not use is one underscore, and nothing stands before the name's first letter (`02_orders.ft` gives `orders`). A code that the package already declares is not suggested: `_2`, `_3` and so on follow it.

**Two errors with one code, and an empty code, are warnings** (X-1364, for review). Uniqueness is judged in one package, its `tests/` modules included: where two of its errors have the same code, the second is `E-NAM-012`, which names the first, the modules taken in the order of their paths and each module's errors in the order it writes them. A dependency's error, or the standard library's, is another package's and never the first. An empty code, `code: ""`, is `E-NAM-013`, whose correction writes the suggested code. Both are warnings, at every lint level, because edition 1 accepts these programs (4.8): they change neither what a program does nor a command's exit status. A package's check judges its own errors, not its dependencies'; `run` and `build`, which read a package without its tests, give neither warning (D-2361).

**The standard library's failure kinds** (D-58.10, X-1179; X-1401; where they live, their names, their construction and the fields they bind are the owner's decisions of 9 December 2026). Every failure that an operation of the core modules raises has a declared kind, an `error` declaration of the module whose operations raise it: `fortis.prelude` for its types, operators and conversions, `fortis.host` for `Path` and the capabilities. Its name is its code in UpperCamel case without the dot (`numeric.overflow` is `NumericOverflow`, `fs.not_found` is `FsNotFound`), and the kits' errors keep theirs (`data.Busy`). A program names one as it names its own: `is NumericOverflow` in a pattern, `expect … fails FsNotFound`, a `failures:` key (Platform 4.1), a `fails` list; and it may construct one (`fail NumericOverflow()`), whose failure is the library's kind. The prelude's kinds are prelude names (4.3): a module that declares or imports the same name uses its own, and `prelude.NumericOverflow` still names the library's. A kind's declaration binds the payload fields that every operation raising it gives, each with one type; a failure keeps every field its operation has always given, in the order its record has always shown them, and a core kind has no message template, so its display and its records are unchanged. A kind of the standard package is matched by its code, which the package declares once; a program's error with the same code is another identity and matches neither way (X-774). A kit that raises a core code raises the core's kind (`network.unreachable` from the HTTP client).

| Code | Kind | Module | Binds |
|---|---|---|---|
| `numeric.overflow` | `NumericOverflow` | `fortis.prelude` | nothing (`operation` or `detail`, by operation) |
| `numeric.divide_by_zero` | `NumericDivideByZero` | `fortis.prelude` | nothing |
| `numeric.shift_range` | `NumericShiftRange` | `fortis.prelude` | nothing (`bits` may not fit `Int`) |
| `conversion.parse` | `ConversionParse` | `fortis.prelude` | `text: String` |
| `conversion.out_of_range` | `ConversionOutOfRange` | `fortis.prelude` | nothing (`value` is an integer or its text) |
| `conversion.not_integral` | `ConversionNotIntegral` | `fortis.prelude` | `value: String` |
| `conversion.not_exact` | `ConversionNotExact` | `fortis.prelude` | nothing (`value` may not fit `Int`) |
| `conversion.not_utf8` | `ConversionNotUtf8` | `fortis.prelude` | `position: Int` |
| `refinement.out_of_range` | `RefinementOutOfRange` | `fortis.prelude` | nothing |
| `collection.index` | `CollectionIndex` | `fortis.prelude` | `index: Int` |
| `collection.full` | `CollectionFull` | `fortis.prelude` | nothing |
| `collection.duplicate_key` | `CollectionDuplicateKey` | `fortis.prelude` | nothing |
| `text.index` | `TextIndex` | `fortis.prelude` | `index: Int` |
| `text.slice_bounds` | `TextSliceBounds` | `fortis.prelude` | `start: Int`, `end: Int` |
| `codec.invalid` | `CodecInvalid` | `fortis.prelude` | `detail: String` |
| `codec.unknown_field` | `CodecUnknownField` | `fortis.prelude` | `detail: String` |
| `concurrency.poisoned` | `ConcurrencyPoisoned` | `fortis.prelude` | nothing |
| `mutex.deadlock` | `MutexDeadlock` | `fortis.prelude` | nothing |
| `failure.aggregate` | `FailureAggregate` | `fortis.prelude` | `count: Int` |
| `path.invalid` | `PathInvalid` | `fortis.host` | nothing (`text` from `Path.parse` only) |
| `fs.outside_root` | `FsOutsideRoot` | `fortis.host` | `path: String` |
| `fs.not_found` | `FsNotFound` | `fortis.host` | `path: String` |
| `fs.not_a_file` | `FsNotAFile` | `fortis.host` | `path: String` |
| `fs.invalid_text` | `FsInvalidText` | `fortis.host` | `path: String` |
| `fs.closed` | `FsClosed` | `fortis.host` | nothing |
| `fs.wrong_mode` | `FsWrongMode` | `fortis.host` | nothing |
| `network.not_allowed` | `NetworkNotAllowed` | `fortis.host` | `host: String` |
| `network.unreachable` | `NetworkUnreachable` | `fortis.host` | `host: String` |
| `network.bad_host` | `NetworkBadHost` | `fortis.host` | `index: Int` |
| `clock.future` | `ClockFuture` | `fortis.host` | nothing |
| `process.denied` | `ProcessDenied` | `fortis.host` | `program: String` |
| `sql.unavailable` | `SqlUnavailable` | `fortis.host` | nothing |

```fortis
// execute: too large
import fortis.host { Console }

pure try func total(a: Int, b: Int) Int {
  return a + b or fail
}

recovers func main(console: Console) {
  let sum = total(9223372036854775807, 1) catch f {
    recover match move f {
      is NumericOverflow => {
        console.print("too large")
        give 0
      }
    }
  }
  discard sum
}
```

### 10.4 `catch` and `recover`

```fortis
// accept
let account = loadAccount(id) catch e {
  report e
  recover Account.guest()
}
```

The optional form `value or fail ErrorName(...)` (6.8, X-783) constructs its failure only on absence. It requires a `try` function just as `or fail` on an outcome does (`E-ERR-001`); a non-optional operand or a failure expression of another type is `E-TYP-040`. An outcome still uses plain `or fail` to propagate its existing failure.

`catch` binds the failure to an explicit name. The block runs only on failure. Inside it, `return` and `fail` leave the enclosing function, `recover v` ends the catch with `v` as the expression's value, and `give` is not permitted. If the block ends without having consumed `e` (by `report`, `fail`, `move` or `match`), `recover` consumes it and adds the `recovers` effect; if `e` was consumed earlier, `recover` adds nothing. A `fail`, `or fail` or `await` in the block while `e` is unconsumed is `E-OBL-005`, as for a match arm's failure binding (12.4): the caught failure would be lost, so the block reports it before failing anew, or fails with it (`fail annotate(move e, note)`) (D-904). Every path through the block must end in `recover`, `return`, `fail` or a `Never` call (`E-OBL-002`). A `catch` never covers an operation other than its left operand. Each execution of its handler initialises a fresh failure binding, including on successive loop iterations (X-794).

### 10.5 Matching on failures

A recovered value takes the ordinary optional injection (6.8) at the catch's result type: recovering `7`
where that result is `Int?` produces a present value. This also applies when `recover` takes a match
expression, including its value-block arms (v0.4 R10, D-1168).

```fortis
// accept
let maybe: Invoice? = match Invoice.create(customer: id, currency: gbp, lines: move lines) {
  success(invoice) => move invoice
  failure(f) => match move f {
    is EmptyInvoice => null                                  // discharged here: adds `recovers`
    is CurrencyMismatch(expected: want, found: got) as mismatch => {
      report mismatch                                             // consumed by the arm
      give null
    }
    otherwise(other) => {
      report other
      give null
    }
  }
}
```

A `match move f` over a `Failure` uses `is ErrorName(…)` patterns. An imported error may use `is alias.ErrorName(…)`; the resolved identity is matched (X-805). Payload fields are bound by copy (they are trivial or bounded strings). An `is` arm may bind the whole failure with `as name`; the arm must then consume `name`. An `is` arm without `as` discharges the failure when it matches, which adds the `recovers` effect to the function; so does every pattern that matches a `Failure` it owns with `_`: a bare `otherwise` arm of `match move f`, `failure(_)` over a fresh outcome, and a `Failure` payload field a variant pattern leaves out (9.8; D-979). A `Failure` whose origin supplies a closed failure set may instead name every identity in that set without a catch-all (X-805). Naming every identity does not change what an arm that discharges adds: such a match still adds `recovers`, which means that a failure was discarded without a report, however completely it was matched (X-1430). A guarded arm does not cover its error identity. A missing identity is `E-MAT-001`. A catch-all remains accepted for a closed failure set, so existing handlers remain valid. An open `Failure`, including an unconstrained parameter, needs `otherwise(name)`, which receives ownership of any other failure and must consume it. A handler's bound failure retains the operand's set; an `is` arm narrows it to the matched identity, and an `otherwise` arm keeps the unhandled identities. Matching never discards a linear obligation. Matching a failure through a read loan (`match f` without `move`) is permitted for inspection only: payloads are copied, no arm may consume, and `f` must still be consumed after the statement.

### 10.6 Reports, annotation and aggregation

`report f` is a statement: it consumes the failure and emits it to the task's failure reporter. `report f as receipt` additionally binds a `Report`, a trivial receipt that cannot be converted back to a `Failure`, for use in a public response. Reporting and then propagating the same failure is impossible because the value is gone. The diagnostic operations are ordinary functions in `fortis.prelude`: `annotate(f: owned Failure, note: StringView) Failure`, `Failures.aggregate(list: owned List[Failure]) Failure`, and `report` (a statement). `annotate(move f, note)` returns a new `Failure` with the same code and payload, the original as its cause and the given note; it is the only way to add context, and it keeps exactly one obligation alive. `Failures.aggregate(move list)` consumes a `List[Failure]` and yields one `Failure` with code `failure.aggregate` (a dotted code, as 10.3 requires) and the inputs as causes; it is the rule for parallel work and retry loops. Metrics, span status and debug logging take a read loan of a failure and consume nothing.

`report` has the `io` effect but is the one `io` operation that needs no capability value: it writes only to the diagnostic plane of the current task, which cannot feed anything back into the program (section 11.7). A `pure` function therefore cannot report; it propagates or recovers deterministically.

The canonical boundary pattern, in a server handler of the HTTP kit, is:

```fortis
// accept
import acme.customers { CustomerId, CustomerRepo, GetCustomerResponse }
import fortis.http.server { PublicProblem }
export func show(id: CustomerId, repo: CustomerRepo) GetCustomerResponse {
  return match repo.find(id) {
    success(present(customer)) => GetCustomerResponse.Found(customer: customer.to())
    success(null) => GetCustomerResponse.NotFound
    failure(f) => {
      report annotate(move f, "GetCustomer") as receipt
      give GetCustomerResponse.Unavailable(problem: PublicProblem.from(receipt))
    }
  }
}
```

The failure is reported once, the public response carries only the receipt's correlation identifier, and the internal failure cannot leak into the response because `PublicProblem.from` accepts a `Report`, not a `Failure`.

### 10.7 Linear containers and generic code

A collection of outcomes (`List[Outcome[T]]`) is linear. The standard library declares, in each operation's signature, what happens to linear elements: `push(move item)` transfers in; `pop()` returns `T?` transferring out; `consumeEach(owned self, fn mut(owned T) Void)` consumes the collection and calls the repeatable callback once per element, in order, running to completion (there is no early exit, so no element is left unvisited; an empty collection is consumed with no calls); `clear()` and dropping are rejected for linear element types; `count()` and `isEmpty()` take a read loan. **Replacing and removing (X-1181, for review).** An operation that replaces or removes an element drops what it replaces, removes or turns away, so it cannot be instantiated at a linear type for that value (`E-OBL-003`, LANG-10-02), on every collection alike: `set` on `Map`, `OrderedMap` and `FixedMap` for a linear key or value (a replacement drops the old value and keeps the stored key, dropping the new one), `replace` and `add` on `Map` and `OrderedMap` for a linear key (the key given is dropped when one is present), `add` on them for a linear value whose type has no rule for its failure (neither `Abandonable` nor an outcome of a value that is not linear; 6.7), `remove` on them for a linear key (the stored key is dropped; the value is returned), `add` and `remove` on `Set` for a linear member (an `add` of a present member drops it), `set` on `List`, `Array` and `FixedList` for a linear element (and a failed `set` or `push` drops its argument), and an index write overwriting a linear element (`E-OBL-001`). A generic type parameter declared `K: linear` counts, as does a structure whose linearity depends on one. Linear values go into a `List` with `push` and come out with `pop` or a consuming loop (D-1660), and go into a `Map`, an `OrderedMap` or a `Set` with `replace`, which hands back what it displaces, or into a map with `of`, from entries whose keys the checker can see, or with `add` under a key that must be new, and come out with `remove`, `Set.take` or a consuming loop (6.7; X-1160, D-1677; X-1400). `Outcome.collect(move List[Outcome[T]])` is `Outcome[List[T]]` and consumes all inputs. A generic function may only hold values of a type parameter `T` in linear positions if it declares `T: linear`, and must then consume them. An `editable` parameter whose type holds `T` by value (`editable List[T]`, `editable OrderedMap[K, V]`, a class with a field of `T`, `List[List[T]]`) holds `T` too, since the body may drop an element through it (`clear`, an index write, `set`, a discarded `pop`): calling such a function at a linear type for `T` without `T: linear` is `E-OBL-003` at the call, whatever the body does, while a call at a non-linear type such as `Int` stays legal (D-1890; X-1189, for review). A generic class's or enum's own `T` is judged the same way at each of its members, by the owner's `T: linear` (6.12; D-2010). A bare `editable T` or `editable T?` is not such a holder: a parameter is never reassigned, so the body changes the value only through its own methods. A user generic type follows the same declaration rule for a linear type argument (6.12): without `T: linear` its instantiation is `E-OBL-003`; with that bound its owned contents must be consumed, and dropping the linear instance is `E-OBL-001`. Inference cannot bypass either rule.

The consuming-loop rule of 5.3 and `consumeEach` also apply after unpacking a bounded generic class. An owned linear callback parameter carries the same obligation as a loop item; returning from the callback does not leave the traversal, but must consume that parameter. The repeatable, synchronous, non-failing `consumeEach` callback cannot propagate a failure or suspend the traversal.

The `List` methods `each`, `tryEach`, `map`, `tryMap`, `fold`, `tryFold`, `filter`, `find`, `any` and `all` take read `self`, including when the caller owns the list. Their callbacks borrow each item and leave its obligation in that list. A `move` marker does not change these signatures; a fresh linear receiver, or a fresh linear iterable used by reading iteration, would be dropped after the loan and is `E-OBL-001`. Bind it, then consume it after the borrowing operation. `filter` requires `Copyable` elements, so it cannot filter linear elements. The unbounded accumulator parameter of `fold` and `tryFold` rejects a linear accumulator (`E-OBL-003`). The by-value result of a generic function and the owned result it obtains from a callback require the same `T: linear` bound as an owned parameter (6.12); wrapping a call cannot remove this requirement. The result parameter `U` of `List.tryMap` and `ListView.tryMap` must be non-linear, since a later failure drops earlier results. Similarly, `Outcome.map` and `Outcome.collect` require non-linear payload `T`: they can drop a success payload without consuming it. These signature restrictions are `E-OBL-003`; handle every linear payload in a consuming loop instead. A non-failing `List.map` may produce linear results: the returned list owns them all (X-621).

### 10.8 Defects

A **defect** is a condition that the checker cannot represent as an `Outcome` because the program's assumptions are already broken. The taxonomy is closed:

| Defect | Source | Native behaviour | VM behaviour |
|---|---|---|---|
| contract violation in trusted code | a `trusted` adapter breaks its declared contract | process abort (`panic = abort`) | terminate the task with a `TaskDefect`, keep the process |
| stack exhaustion | unbounded recursion | abort | task terminated |
| out of memory | allocator failure | abort | task terminated |
| runtime invariant | VM or runtime bug | abort | task terminated |

Stack exhaustion has one bound, the same on every backend: 2,000 activations live at once in one task. Every backend counts them alike: `main`'s activation (or a test's body), and each activation of a function, method, closure, `convert` member, cleanup or library function that has a body. A class's derived conversion (`derive convert from S`, 6.13) is a generated `convert` member and counts, with its field conversions inside it; an enum's text derivation matches a variant's name, runs no body and does not count (X-1310, for review; D-2037). An aspect's hooks and the body they wrap run inside the one activation of the function (11.8), and an `async` function's activation counts in the task that runs it. A served request's handler runs as a task of its own, named `request` in a defect record, with its own 2,000 activations, never counted against the task that sent the request, whether a client of the program's own server sent it or another process did (Platform 2.3; X-1310, for review; D-2036). A call that would be the 2,001st live activation of its task is the stack exhaustion defect, whatever the shape of the code, and no backend stops a task sooner: before the program runs, each backend makes the stack it runs a task on big enough for 2,000 activations of the program's deepest code. The interpreter raises its host's recursion limit for the deepest nesting of the code it evaluates, the VM sizes each task's thread from the deepest nesting of the program's bodies, and a native build sizes the program's thread from the size of its functions' bodies and gives each thread of its blocking pool (12.5) the same stack, where `launchBlocking` work counts its own task's activations. One case remains in which native code may stop a task sooner, with the same defect, before its stack overflows: native code polls a launched task on the stack of the task that awaits it, so tasks nested inside each other that are each deep in recursion share one stack, and a native build's stack is sized for one task's 2,000 activations (X-1299, for review; D-1918, D-1976, D-1978). One program both checkers accept is not built natively: a `noalloc async` function that awaits itself, directly or through other `async` functions, needs a boxed future for that call, which `noalloc` forbids, so a native build refuses it with `E-INT-001`; the interpreter and the VM run it. Dropping `noalloc` from that function, or breaking the cycle, builds it (D-2041, a known limitation of v0.9).

Ordinary source cannot cause a defect: there is no `unwrap`, no unchecked index, no assertion that aborts; the conformance corpus injects each class through the reference toolchain's `injectDefect(kind)` hook, which is not part of the language. A defect is never a `Failure`, is never caught by `catch`, and produces no completion value; `TaskCompletion.Defect` (section 12.6) is observed only by the supervisor of the terminated task. Expected conditions (bounds, parsing, I/O, arithmetic) are always outcomes. Within a scope tree, the first
defect stops the tree immediately up to its supervisor, before another task resumes; it is not deferred
until an await or scope exit observes the defective child (12.5; X-1128, for review).

A program's exit status is its own, the same on every backend: 0 when `main` returns, 1 when a failure escapes
`main` (4.6), 2 when the implementation stops it at a dynamic check that the static layers should have excluded,
and 3 when a defect ends it, after its `defect` record (D-59.2; X-1217, for review). These are not the
toolchain's statuses (Delivery Programme 9.2).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-10-01 | Outcomes MUST remain wrapped until consumed by an operation in 10.2. (old ERR-001) | Nested-call and access corpus. |
| LANG-10-02 | Linear obligations MUST survive storage in collections, fields and closures; dropping one MUST be rejected. (old ERR-002) | Container/closure/drop corpus. |
| LANG-10-03 | A reported failure MUST be unreachable afterwards; `annotate` MUST keep exactly one obligation. (old ERR-003, ERR-004) | Lineage corpus. |
| LANG-10-04 | `noalloc try` functions MUST use the bounded failure representation on success and failure paths. (old ERR-005) | Allocator probes. |
| LANG-10-05 | `recover` without a prior `report` MUST add the `recovers` effect. | Effect summary tests. |
| LANG-10-06 | Defects MUST follow the taxonomy of 10.8 and MUST NOT be catchable. | Fault injection per backend. |
| LANG-10-07 | A failure MUST carry the code, payload, origin and cause chain of 10.3; its report MUST carry that failure as in 10.6. (X-1215, for review) | Failure-record corpus on every backend. |

## 11. Effects and contracts

### 11.1 The effect set

Every function has an **effect summary**: a subset of the closed set below, computed from its body and its callees. The set cannot be extended by packages or configuration. A body whose summary exceeds what the function's modifiers admit (`recovers` without the modifier, an allocation in `noalloc`, an effect in `pure`, a suspension without `async`) is rejected with `E-EFF-001`, naming the effect and the statement that introduces it.

| Effect | Present when the function may… |
|---|---|
| `alloc` | allocate heap memory (including inside callees, failures, cleanup and closures it creates) |
| `io` | perform input/output through a capability, including `report` |
| `mutate` | write to storage that is neither fresh in this activation nor reachable from one of the function's own `editable` parameters (see the write-footprint rule in 11.3) |
| `nondet` | read a non-deterministic source (clock, random, environment, address identity) |
| `suspend` | reach an `await` |
| `block` | block the calling thread (synchronous lock wait, blocking I/O); forbidden in `async` functions and in anything they call (`E-EFF-020`), because the cooperative executor has one thread. Blocking work goes to `launchBlocking`, whose callback is invoked by the pool, not by the async function, so its `block` is not imported (11.3) |
| `fail` | return a failure |
| `recovers` | discharge a failure that was not reported (10.4) |

Mutation of **fresh** storage is not `mutate`: storage is fresh in an activation if that activation (or a callee during it) created it and it has not yet been stored anywhere reachable from a parameter, capture or `self`. Building a list locally and returning it is therefore pure. Writes through a function's own `editable` parameters are recorded in its write footprint rather than as `mutate`; callers instantiate the footprint (11.3).

### 11.2 Modifiers as claims

| Modifier | Claim (checked) |
|---|---|
| `pure` | `io`, `mutate`, `nondet`, `suspend`, `block` are all absent |
| `noalloc` | `alloc` is absent |
| `async` | `suspend` may be present (and is permitted) |
| `try` | `fail` may be present (and is permitted) |
| `recovers` | `recovers` may be present (and is permitted) |

A function without `async` is rejected if its summary contains `suspend`; without `try`, if it contains `fail`; without `recovers`, if it contains `recovers`. `pure` and `noalloc` are independent: a `pure` function may allocate, a `noalloc` function may do I/O. `recovers` is written as a modifier on any function whose summary has the effect (8.1); a contract may forbid it. Modifiers on interface methods bind every implementation, whether written or carried by a contract (11.5): the implementation claims each modifier the member's claims expand to, rules out each effect its contracts forbid and excludes each capability they exclude, written or through a contract of its own, or the implementing type is rejected (`E-TYP-080`). Its body is then checked against those claims, so a caller through an interface or `dynamic` relies on the interface's claims, and sees only those.

There is no `nostate`. The toolchain offers an opt-in lint `no-local-mutation` for teams that want to forbid `let mut` in selected modules; it is not part of the language and has no effect on typing.
Both checker commands enable it with `check --lint no-local-mutation` (X-807). It reports `E-EFF-080` at each
`let mut` in the selected source modules, including nested bodies and tests. It does not report editable
parameters, field writes or mutation reached through calls. Selecting a package selects its own modules,
not its dependencies. The record is a warning and leaves a successful check successful.

An implementation and its interface or mixin member must agree on `async`, after expanding contracts (X-751).
Adding or dropping it is `E-TYP-080`: declare the implementation with the member's async status. Unlike `try`,
`async` changes when a call runs its body and what the call returns (12.3), so removing it is not a stronger claim.

### 11.3 Transitive analysis

A function's summary is computed by expression-level transfer rules, then closed under recursion by a least fixed point over the finite set:

- **Calls.** A call imports the callee's summary at the callee's actual type arguments and declared callback types, with two adjustments. `fail` is imported only if the call's outcome leaves the function unhandled: `or fail` and `fail f` keep it; `or recover`, `catch` (ending in `recover`) and a `match` that consumes the failure remove it, adding `recovers` where 10.4 says so. `mutate` is imported per the callee's **write footprint** (below).
- **Async calls.** Calling an `async` function constructs a future and imports only the effects of evaluating the arguments. The future's type carries the callee's summary; `await` imports it, as does `launch` into the awaiting scope. `launchParallel` and `launchBlocking` import the work's summary minus `block`, since the pool, not the async function, runs it. The carried facts survive a binding, an annotation, a branch join, a return and generic substitution (X-764). A future stored in a field of a class keeps the conservative permissions of an opaque future when it is read, moved, awaited or destroyed from there (X-821): native lowering represents such a field with its concrete environment inline, without allocating merely to store the future (12.3; X-1131; D-1527). A null branch contributes no future and does not erase the facts of a present branch. A future parameter carries a dependent operation for its poll and destruction, substituted from the actual future at a call. When a module body is available, its reached dependent operations cross the boundary: a helper that only forwards a future does not poll or destroy it. Its concrete effects still come from its public claims. Written claims are checked at that substitution. An async body also carries the prohibition on `block` through every dependent operation; an actual type that permits blocking is rejected at the instantiation with `E-EFF-020` (D-779). Destruction of a cold future destroys its owned arguments and receiver without running the body; those destruction effects are distinct from poll effects. The future carries authority for its own deferred work, without granting its awaiting function authority for unrelated operations.
- **Write footprints.** A function's summary records which of its `editable` parameters (and `editable self`) it writes through, directly or via callees: its write footprint. A write through an `editable` parameter is not `mutate` inside the function itself. At a call site, each footprint parameter is instantiated with the argument place: if that place is fresh in the caller, nothing is imported; if it is reachable from one of the caller's own `editable` parameters, it joins the caller's footprint; otherwise (a mutable capture, a `Mutex` guard, an atomic) the caller gets `mutate`.
- **Fresh storage.** A `let mut` local initialised from a constructor, a literal or an *owned* call result (a value, not a loan type) is fresh for the activation; writes to it, including through methods with `editable self` called on it, are footprint-free. A binding holding a loan result (`let mut r = project(editable c)`) is a path to the loan's owner, and writes through it are attributed to that owner. Returning fresh storage gives the result "fresh" provenance for the caller.

```fortis
// accept
pure try func increment(x: Int) Int => Int.add(x, 1) or fail

pure recovers func fallback(x: Int) Int => increment(x) or recover 0   // accept: fail removed, recovers added

class Cell {
  export value: Int
  pure func set(editable self, value: Int) Void { self.value = value }   // footprint: {self}
}

pure func build() Cell {
  let mut cell = Cell(value: 0)
  editable cell.set(1)          // accept: cell is fresh, so the footprint imports nothing
  return move cell
}
```

A `launchBlocking` whose work is a lambda literal retains the authority permissions of that literal's body and
owned environment, including destruction, instead of the opaque callback's permissions. This lets a
`PublicApi` handler launch client work while still rejecting a body or cleanup that may use `RawSql`.
It does not narrow the other effects permitted by the callback type, and an opaque callback retains its
ordinary conservative permissions (X-1127, for review).

`Hashable.hash(self, into: editable Hasher)` and `Displayable.display(self, into: editable text.Builder)` are `pure` with footprint `{into}` under the same rule. Callback parameters contribute the effects permitted by their function type, not those of any particular argument, and that holds for the standard library's operations as for a function of the program: a parameter that is not `pure` makes the call carry `io`, `mutate` and `nondet` as possible effects. Every callback type without `noalloc`, including `pure fn`, also contributes possible `alloc` (X-610). Thus `each` (6.7) and `consumeEach` (10.7) prevent a caller from claiming `pure`; `map`, `fold`, `any` and other operations with `pure fn` callbacks prevent a caller from claiming `noalloc`. Only a callback parameter declared `pure noalloc fn` excludes both sets. v0.1 has no effect polymorphism over callbacks: a particular argument with fewer effects does not narrow the signature. A `noalloc` caller rejected with `E-EFF-001` at the call writes a `for` loop, whose body has its own inferred effects. A lambda literal's own type carries `pure` when its inferred summary has none of the effects `pure` excludes, so it may be passed where a `pure fn` is required without writing the modifier. A call of a local binding imports the inferred summary of a lambda literal only when that literal is the binding's initialiser, parentheses aside. Any other function value contributes what its type permits, a closure a call returns included, even when a lambda literal is among that call's arguments or in one of the initialiser's branches (D-1509; X-1257, for review). `cleanup` methods contribute to every function that may drop their type, by one rule (R28, X-862): every statement temporary (7.9) is charged where the statement ends and at every exit that leaves the statement before it ends, whichever expression form made or read it (an interpolation hole, a borrowed `as`, a guard and a `defer` included: D-955; a `capture` or `record` expression's own temporaries where that expression ends, against its purity: 13), a `dynamic I` value's destruction is charged as a foreign cleanup (D-956), and an assignment charges the value it overwrites through any place, a field or element reached through an `editable` parameter included (5.1; D-957). So a function is charged when it owns a value of the type as an `owned` parameter or `owned self`, binds one it owns, destroys a temporary of it (an argument lent for a call, a temporary receiver of a read or `editable` method or of a record's function field, an operand of `==`, `!=` or an ordering, a moved aggregate, a fresh value that a destructuring `let`, a `match` or a `for` takes apart or walks, what its bindings own included, whole where it is taken apart: X-835; D-879, D-880; a fresh value a field is projected from, all of it but that field, or one that is indexed: D-936, D-937. A fresh value is one the statement owns: a call's owned result, a constructed value, or a field of a fresh value; a place, a loan and an element of a place are not: X-842) or discards one; a binding that holds a loan destroys nothing (7.9) and is charged nothing (D-393, D-400). An `owned` parameter or a binding of the function's own body that owns its value is charged only where the function may drop it (X-822): at an exit it may still own the value at (`return`, `give`, `recover`, `break`, `continue`, the end of a block or of the body), at an unwind (`fail`, `or fail`, `await`, which also destroys every fresh owned operand of a call, a constructor, a tuple or a record literal that is already evaluated and not yet handed on: D-881, D-934; a `return` out of an operand destroys them too, and a `break` or `continue` those inside its loop: D-935), and at any statement that may run other code while it may still own the value, or while a value it was moved into is still a temporary of an enclosing statement. Any call may reach `checkpoint()` and unwind (12.4), so a call, an operator, a member access, an interpolation, a conversion, a pattern, a loop, a lambda or an assignment counts, as do a cleanup that runs at an exit and the code of an aspect applied to the function. A binding moved out on every path before any of these (into a `return`, a `give`, another binding, `present(...)` or a constructor of a class whose construction runs nothing but the given values) is not charged; `owned self`, a lambda's, a deferred block's and a hook's bindings, temporaries and pattern bindings are charged where they are made, as before. The authority a `cleanup` acts under is one its class holds in a field (11.6), which an `owned` parameter of the class carries for the function as a receiver does (X-495). Trusted intrinsics in the `fortis` package are declared with the `trusted` modifier before the other modifiers (`trusted pure noalloc func …`), have no Fortis body (the backend supplies one), and carry their review record in the documentation comment above them. Only the packages of the published compatibility set (Platform 1.5: the standard library and its audited first-party adapters) may declare `trusted`; a program's own `trusted` function or method is rejected (`E-EFF-001`), so no declaration can bypass the effect analysis. A lambda has a body whose effects are proved and a function type names no operation, so `trusted` written on either in a program is rejected the same way, at the word, an interpolation hole included (D-1760, D-1768). A trusted operation's summary is its modifiers' effects (`fail`, `suspend`, `recovers`), `io` when it is a method of an `Authority` type or takes an `Authority` parameter (11.6), and the effects its signature cannot show (`alloc`, `block`, `io`, `mutate`, `nondet`), which its standard package declares as data shipped with it (`reference/library/effects/<package>.json`), reviewed with its trusted operations and read by every checker. Every trusted operation, a core module's and every kit's, has its row there: one with none of these effects has an empty row that gives its reason, so no operation is taken for `pure noalloc` for want of a row, and the gate's library check refuses a trusted operation without its row, or one whose row leaves out `alloc` though it returns a new heap value (text, a collection, a class holding one, or a kit's opaque handle; D-3140). A trusted claim is reported as `trusted` evidence, never as `proved`.

A function may declare a claim that its summary satisfies; it may not declare a weaker set of effects than it has. Every function must write `async`, `try` and `recovers` when its summary has the effect, because each changes the function's type. `pure` and `noalloc` are claims a function *may* make: a caller, generic bound or contract can rely on them only when they are written, so leaving one off never breaks a caller, it only withholds a guarantee. Private callers inside the module see the inferred summary; across a module boundary only the written claims count. Removing a written `pure`/`noalloc`, or adding `async`/`try`/`recovers`, on an exported function is a public API change, which `fortis check --api-baseline OLD` reports as the warning `E-EFF-040` at the declaration (a contract's modifiers count as written; X-130); the strict lint level reports an exported function whose inferred summary would support a claim it does not make.

Both `fortis check` and `fortisc check` compare API claims with `--api-baseline OLD`, resolving named contracts
in each version's own module and package (X-807). Exported functions and exported members of exported types
are compared by their module path and member name. New or removed declarations and other signature changes
are outside this warning. `--lint-level strict` reports `E-EFF-070` for each unwritten `pure` or `noalloc` claim
that an exported body proves. Contract-supplied claims count as written; a bodyless declaration has no inferred
proof, and a possible or unknown forbidden effect is not proof of its absence. A function taking authority
cannot be recommended as `pure`. Code that an `application` head generates (its class's `run` and `start`, Platform
2.3) is not in the source, so no lint is reported on it (D-2411). The baseline level emits no unwritten-claim warnings. These effect warnings,
including strict warnings, do not alter typing or the check command's successful exit status.

Both toolchains report the summaries with `effects TARGET` (v0.2 R30, X-855): one row per function and method
with a body, in source order, giving its location, the effects of its summary, the claims its head writes (its
contracts, then its modifiers) and the claims that would also hold. Lambdas, tests, `convert` members, cleanups
and a mixin's members, whose bodies are checked at each application, are not rows; a rejected module has none. A
claim would hold under the strict lint's rule: `pure` when the summary has none of the effects it excludes and the
signature takes no authority, `noalloc` when the summary has no `alloc` and the function carries no core `@observe`,
whose plan allocates (11.4, D-964), and neither for a body with a dependent operation. `fmt --claims` writes those
claims and nothing else (X-856): `pure` and `noalloc` only, in canonical order after any contract, only on a
function or method not written `export` unless `--claims=all`, and never on a method that implements an interface
member or a mixin's requirement. It keeps a claim only if the module then checks as before, with the same effects
in every row. A claim that a use of the function cannot take is left out and named (X-857): a mutable binding
initialised from the function and later given a function without the claim. Neither command alters typing.

**Summary cards (P15; X-1411).** `fortis doc`, `fortis view --card NAME` and the language server's hover
show a declaration's summary card: the authorities it takes and uses (11.6), its effects (11.1) with its written
claims, the failures that can leave it (8.1, 10.3; an inferred set is marked inferred, an open one open), and its
cost: the `alloc`, `block` and `suspend` effects, and a complexity its documentation states (the first `O(…)` of its
text outside code), marked as stated and never as proved (the owner's decision of 9 December). A card is the
declaration's guarantee facts in one version, the facts `fortis diff` compares between two, so a card and a review
never disagree. A card changes nothing a checker accepts.

Failure identities join by set union in the same dependency worklist (X-805). An open contribution keeps the
result open. Propagation imports the operand's set; handling removes that operand's escaping contribution,
while a handler's own propagation or replacement failures contribute normally. Constructors supply their
resolved error identity. Plain `Failure` and explicitly returned `Outcome` values without checked origin
information, foreign operations and unconstrained callbacks stay open. A stored outcome, a generic call,
`await` and a callback with a written bound retain checked information; no finite exhaustiveness claim follows
from an open set. The summary's existing `fail` effect and write-footprint analysis remain in place.
Editable failure data has no fixed origin set. A mutable callback binding without a type annotation also
keeps an open set, so replacing its initial function does not add an implicit signature bound; an annotated
callback keeps its written bound (X-805).

The fixed point starts with empty summaries for bodies in the current module and grows until effects, evidence,
write footprints, parametric terms and authority requirements no longer change (X-755). A fixed number of passes is not sufficient.
Recursive and mutually recursive calls use the same rule as any other call; declaration order cannot change a
verdict. An applied mixin body and the private helpers in its declaring module use that same fixed point;
helper declaration order and import cycles do not truncate the analysis (X-764). An interface member or a function from another module contributes only its expanded written claims and
its declared editable footprint, never a particular implementation's inferred purity (X-756). An unclaimed
synchronous callable can also block. A signature-only external declaration uses these same conservative permissions: an absent body is not an empty summary. Written claims still bound its concrete effects, and dependent cleanup or bound-operation obligations survive the boundary (X-812). This includes callback types without `pure`, even when they claim
`noalloc`; a particular non-blocking argument does not narrow that declared permission. Wrappers and
interface calls retain the possibility. An async callable cannot block, since its body must satisfy the async
rule. Only work actually passed to a pool loses `block`; evaluating the launch arguments retains their effects
(X-763).

Destruction includes owned fields, enum payloads and container elements, with generic arguments substituted
(X-757). A loan contributes no destruction. Cleanup uses the authority held by the destroyed value;
its effects and authority evidence remain in the enclosing summary, but destroying an aggregate does not grant
the enclosing function authority for other operations (X-757). The cleanup of a type parameter `T` is a parametric term in the
summary, meaning the cleanup effects of T. It is neither assumed pure nor assumed impure. A generic body's
written claims are checked with that term held aside; every instantiation substitutes the actual type's cleanup
effects and checks those claims there. An unbounded generic body is never rejected merely for dropping a T.
This rule covers calls, function values specialised to concrete types, implementations of generic interface
members and contract applications. A generic caller carries the substituted term: calling `consume[T]` with
`T = U` carries the cleanup effects of U. The same treatment applies to a type parameter's display, hash,
comparison and other interface operations reached through a bound. An instantiation whose actual type's effects
break a written claim is E-EFF-001 at that instantiation, naming the type argument and effect; the correction is
to drop the claim or use a type whose operation has no such effect. Dependent claim obligations cross module
boundaries even when an enclosing helper makes no claim of its own. Library signatures carry the terms derived
from their Fortis bodies; these terms are not replaced by an assertion of purity (X-757). Printed summaries include each dependent operation, sorted by type parameter and operation, and the effects excluded by its inherited claims (X-764). An unresolved term is not printed as an empty concrete effect set. This applies at normal and early exits and
to temporaries. A mutable capture, including an owned capture of a reusable closure,
is persistent storage, not fresh storage in each invocation (X-758, X-762). This includes a captured `self`, fields of an owned capture and writes through a callee's footprint. An owned capture of `fn once` is consumed with that one activation and follows an owned parameter's rule; an `editable` capture still writes outside the activation. A guard or atomic write is always `mutate`.
Ownership transfer into a parameter, capture or receiver ends the source activation's freshness; a surviving loan
retains the provenance of its owner, including through fields and returned loans.

Trusted intrinsic summaries also carry dependent operations (X-812): replacing or removing owned
storage includes the cleanup of the affected type arguments, and indexed lookup includes the key's
hash and equality operations. Generated field-wise operations include their fields' operations at the
actual type arguments. At an opaque generic interface or signature-only boundary, the operations
permitted by each written bound are conservative dependent terms. This includes a member's own type
parameters, substituted at its call before the receiver's concrete implementation is hidden. A known
body still contributes the operations it reaches. This may over-charge an opaque implementation that
does not use a bound; it never treats an unavailable implementation as proof of no effect.

A callable value carries the destruction effects of its owned captures separately from its invocation
claims (X-811). `pure` and `noalloc` on its function type describe invocation, not destruction of the
environment. Destroying the callable charges every owned capture, including its owned fields and elements;
loan captures contribute no destruction. These facts survive annotations, aggregation, returns and generic
substitution. An owned callable parameter contributes a dependent destruction term, checked against the
actual callable wherever the parameter is instantiated, just as an owned type parameter does. Consuming a
`fn once` also charges environment destruction. An opaque callable environment permits allocation, I/O,
mutation, nondeterminism and blocking, and may use any captured authority; absence of a body is not
evidence of effect-free destruction. A foreign cleanup whose body summary is unavailable has the same
authority permission upper bound (X-812). Destroying a `dynamic I` value is charged as such a foreign cleanup
without `block` (X-862), so an `async` function may own one; that is sound because a value whose destruction may
block never becomes a `dynamic` value, at any position (9.5; the owner's decision, X-875; D-970). A `dynamic fn` is
charged the same way, without `block`, by the same rule (X-881): a closure whose environment's destruction may block
cannot become a `dynamic fn` (`E-EFF-020` where it is boxed; an owned callable parameter boxed in a body is judged
where the function is instantiated), so a class holding a `dynamic fn` field may become `dynamic I`. Capability exclusions on a dependent operation travel with its
term and are checked at instantiation, including through generic callers (X-812).
The same rule covers normal and early exits, discarded temporaries and overwritten values. Authority held
by a capture permits its cleanup, without granting authority for unrelated operations.

A plain parameter of kind `fn mut` receives an exclusive loan for the duration of the call (X-759, D-550), and its
body may invoke it. It does not consume the closure or permit overlapping access to its captures. This is the
callable kind's requirement, with no effect polymorphism: its declared modifiers still bound every invocation.

The core `File` handle performs I/O when it reads, writes or closes; destruction closes its owned
handle and carries the close effects (X-812). A loan of the handle performs no destruction.
The handle retains the authority of the operation that created it; this does not grant its caller
an unrelated capability. Prelude and module exports of the same runtime operation have the same
effect charges, including failure-path allocation in duration and timestamp arithmetic.

A directly constructed class with no cleanup may retain proof that a stored, non-dynamic callable
literal has no captures (X-811). Any write or escape into an unknown editable call discards that
local proof and charges the declared field destruction permissions. Captures, branch joins and generic
boundaries also discard the proof. A persistent closure that mutates an owned capture
uses the capture's declared destruction permissions. Explicit `present` preserves its payload's
value facts. These refinements do not narrow an opaque parameter or returned field. An inline record stores each
static callable environment as its concrete representation parameter; its generated record shape does
not depend on a checker-only callable identity (X-811).

### 11.4 `noalloc` and plans

`noalloc` is a property of a function **under a target plan and a telemetry plan**. A library function declared `noalloc` claims: no allocation given the bounded instrumentation plan it was checked with. The build checks the claim again against the application's actual plan; if the application's telemetry policy attaches an allocating record to the function, the build is rejected at the policy application site (`E-EFF-030`), not by silently removing the instrumentation or by failing the library. For an `async` function, `noalloc` covers four phases: future construction, each poll, completion and destruction. The checker decides allocation by matching lowering patterns against the whitelist in Appendix C, not by inspecting optimiser output; a pattern not on the list is an allocation.

The current native observation plan builds a heap-backed frame and serialises its completion record, even when the schema is empty or all its fields are trivial (X-761). Attaching core `@observe` to a `noalloc` function or method is therefore `E-EFF-030` at that application. A schema bound, sampling rule or disabled destination does not make that lowering allocation-free. The application checks dependency modules as well as its own modules against this plan; a library check is not a substitute for that application check. A user aspect with the same spelling is resolved by declaration identity and is not the core observation policy.

The VM may allocate its own objects to execute logically `noalloc` code; that overhead is labelled separately and does not invalidate the native claim.

### 11.5 Contracts

On a named function, method or lambda, a contract expands to the same modifiers as if they were written beside
it (X-752, X-760). In particular, a contract containing `async` makes the call return a future whose body runs
only when awaited or launched; one containing `try` gives the call an outcome. These modifiers belong to the
checked signature, including a named function used as a value, an imported function and a generic
instantiation. Contract names are resolved in the declaration's module; declaration order does not change
their meaning. This holds when several contracts supply the modifiers. Writing the expanded modifiers beside
the contract has the same behaviour.

```fortis
// accept
export contract FastCalculation {
  pure
  noalloc
}

export FastCalculation func square(value: Int<-1000000..1000000>) Int => value * value
```

A contract is a named conjunction of modifiers, forbidden effects (`forbids recovers`, over the eight effects only), required authorities (`requires capability Clock`, `requires capability TaskContext`: the function must take a parameter of that `Authority` type, capability or per-activation) and excluded authorities (`excludes capability Network`: the function may not receive that authority type and may not call, directly or through callees, a function that requires it; summaries carry the set of authority types a function requires, so the check is transitive and closes over wrappers and callbacks). The word `capability` in both clauses names any `Authority` type. Nothing else may appear in a contract. A contract *subtracts*: applying it never changes what a function does, it only makes the checker reject a body that does something the claims rule out. Because a contract is a set of modifiers, it is applied where modifiers are written: `export FastCalculation func …`, `FastCalculation fn(…) …`; several names may be listed and compose by conjunction. The toolchain shows the expansion of a contract name on request; the formatter never rewrites the name, because an aspect may `needs` it by name, and prints the single-word modifiers it expands to after it (`export FastCalculation pure noalloc func square`, X-130). A contract never takes arguments and is never written with `@`; behaviour around a function is an aspect (11.8). Contracts compose by conjunction; contradictory contracts are rejected (`E-EFF-050`, X-526): a `pure` function may not take a capability parameter at all, so `pure` with `requires capability` is a contradiction, and so is a modifier that permits an effect beside `forbids` of that effect (`async` with `forbids suspend`, `try` with `forbids fail`, `recovers` with `forbids recovers`), and one authority both required and excluded. A contradiction within one contract is reported at the contract; one between a function's written modifiers and a contract it carries, or between two contracts it carries, at the function, with the side the function then breaks (`E-EFF-001`). The type a `capability` clause names must be an Authority type (11.6), or the clause is `E-TYP-040`: a type in scope by its declaration, a name not in scope by being one of the capabilities 11.6 lists, as the type of an authority parameter is judged, so `excludes capability Network` needs no import and `excludes capability Netwrok` is refused. The origin of every obligation (modifier, contract, interface, mixin, aspect) is recorded for diagnostics. Project configuration never attaches or selects contracts: a contract applies to a function only by appearing in its head. Configuration chooses destinations, sampling, retention and provider implementations within what the source declares.

A lambda's exclusions are judged against its own parameters and its body's transitive authority summary,
including closures it calls. Authorities in the enclosing function's signature or other work do not
by themselves violate the lambda's contract; they remain in scope for the authority-use rule of 11.6
(D-1553).

An opaque callable or implementation may use authorities held by its environment or receiver (X-812).
When its boundary permits `io`, its summary therefore permits every authority except those that its
written contracts exclude. These permissions travel through calls, wrappers and interface calls;
joining paths keeps only exclusions proved on every path. A `pure` boundary permits none. This is
an upper bound used to check exclusions, not authority granted to the enclosing function: the
signature and provenance rules of 11.6 still check each actual authority use. A known local body
retains its precise authority summary, and diagnostic-plane I/O alone requires no authority.

### 11.6 Capabilities

An `io` effect requires an **authority value** in the signature: a nominal, non-copyable, non-serialisable value that implements the marker interface `Authority` (9.5), passed as a parameter. Authorities come in two closed sets. **Capabilities** (`FileSystem`, `Network`, `Clock`, `Random`, `Environment`, `Process`, `Supervisor`, `Console`, `SecretAccess`, `RawSql`) are process-wide and are created for the entry `main` or, in test builds, for a test's declared capability parameters (14, X-817): by the runtime, for its capability parameters (4.6), or by its one call of `Host.capabilities()`. **Per-activation authorities** are minted by an adapter from a capability for one unit of work and handed to it as a parameter: a server adapter mints `RequestContext`, with the request's `Logger` as its field `log` (a per-activation authority that writes only to the diagnostic plane, every record carrying the request's ID and route; X-902), `Identity` per request from `Network`; the data kit's `Sqlite.open(files, path)` mints a `Database` from `FileSystem`, and `Postgres.open(network, url:)` mints one from `Network` (X-1407); `database.connect()` mints a `Db`, and `db.transaction()` mints a `Tx` (X-964). `Database` is `Shareable`, while `Db` and `Tx` are not: each connection belongs to one activation. For the signature rule, the source authority also authorises the data authorities minted from it: `FileSystem` and `Network` each authorise `Database`, `Db` and `Tx` (X-1407), `Database` authorises `Db` and `Tx`, and `Db` authorises `Tx` (X-972). This is the closed chain of those kit declarations, not a rule for unrelated same-named classes. The Runtime host's job adapter mints a `TaskContext` for each run of a job, and a `Queue[T]` for each request or run that takes one, both from the `Clock` the application's `run` or `start` is given (Platform 5.5; X-1410). A mailer (`fortis.mail`'s `Mailer`, Platform 4.7) is not an authority: like a client, it keeps the authority of the `Network` and the `Clock` it is made from (X-1419). Both sets are listed in section 15; a kit adds a per-activation authority by declaring a type that implements `Authority` and naming the capability it is minted from. The runtime creates the capabilities once, before the entry `main` runs, and passes the ones `main` declares as parameters (4.6). A `main` that declares no capability parameter may create them itself with `Host.capabilities()` in `fortis.host`, which is called once, directly in the entry `main`'s own body: not inside a loop (its condition included), a lambda or an aspect's hook, which could run it again, and never taken as a function value. A `main` that declares a capability parameter may not call it, since its capabilities already exist. A function named `main` in any other module or package is an ordinary function, and Fortis code never refers to the entry `main`, which only the runtime calls. A backend that is nevertheless asked for a second creation stops the run with the runtime-invariant defect (10.8): the checker's guarantee is broken. Capabilities are attenuated by methods (`fs.subtree(path)`) and passed explicitly. A `Shared[A]` of an authority `A` carries `A`'s authority: a parameter of that type satisfies the rule below exactly as an `A` parameter does, which is how several owners hold one capability (`let console = Shared.create(move c)`, then `console.retain()` per owner), since no field stores a loan (7.7, X-137). A per-activation authority is created only by its adapter's minting function, which itself requires the capability it derives from, so every authority traces back to `main` or to the test activation that received it (14, X-817). The capability types are defined by the core (section 15) and re-exported by `fortis.host`; the Runtime host kit adds attenuation helpers and adapters. `report` (section 10.6) and the `log` statements (section 13) are the `io` operations exempt from this rule: they write only to the diagnostic plane (11.7). A function with the `io` effect therefore names, in its signature, the authority it uses. A method's receiver is one of its parameters: a method may also use an authority that its receiver's class holds in a field whose type is that authority or a `Shared` of it, which is how an owner holding a `Shared[Console]` prints from its methods and its `cleanup` (X-137). A field of any other type names none (a `Capabilities` record names none, as a `Capabilities` parameter names none), and an associated function names its authority by a parameter, like any function. The static rule is only that the capability type must be in scope by type; which directory or host it reaches is determined by the value and enforced by the runtime adapter. Reading a clock is `nondet` and requires `Clock`; a `pure` function receives time as an ordinary parameter.

A parameter of type `C` supplies authority in a generic body only when that body's declared bounds prove that
`C` implements the core `Authority`, directly or through an interface's `requires` chain (X-982). In particular,
`C implements Connection` supplies the data connection's authority. The converse does not hold: the standard
`Connection` is nominal, so `C implements Authority` alone cannot be passed to a generated data member (9.5; X-986).
An unbounded type parameter, an unrelated
bound, or a user interface also named `Authority` supplies none. `Shared[C]` follows the same rule. This does not
grant a concrete capability unrelated to the bound, and a read or editable loan leaves the authority with its
caller. A direct receiver field of type `C` or `Shared[C]` follows the same bound rule; each type
parameter retains its own identity, and nesting it in an ordinary aggregate grants no authority (X-982; D-1206).

A function other than the entry `main` whose summary reaches `io` through a capability without taking an `Authority` value, any use of `Host.capabilities` other than that one direct call (a call elsewhere, a second call, a call inside a loop, lambda or hook, a call in a `main` that takes a capability parameter, the function taken as a value), and any reference to the entry `main` are rejected (`E-EFF-010`). Capabilities, effects and **target feature sets** are three different things: a target feature set (`core`, `alloc`, `host`, `async`, `web`, `browser`) decides which standard modules exist for a compilation target; an effect is a fact about a function; a capability is a run-time authority value.

**Authority provenance (X-803).** A capability has no source constructor, including through an alias or a
newtype. Only the runtime entry parameters, test capability parameters (14, X-817), `Host.capabilities` and the declared attenuation operations create
one. A source adapter may mint its own authority class only in its declaring module. The class names its source
capability by a private, non-defaulted field of that capability type or `Shared` of it; constructing the class
requires that capability in the minting function's signature. An authority declaration without such a field may
be named and loaned, but has no source minting operation. This uses existing fields and signatures, with no new
syntax. Authority classes cannot be trivial or implement or derive `Copyable`, `Encodable`, `Decodable`, `Codec`
or `Default`. Authority enums and newtypes are not minting forms. These violations are `E-EFF-010`; an attempted
copy remains `E-OWN-002`. Structural wrappers retain the restrictions of every authority they contain.

Each capability used by an operation must be named by its own nominal identity in the enclosing signature
(X-804). A different authority parameter does not authorise it. A receiver's direct authority fields and
`Shared` fields count as in the rule above, as do the source fields of a nominal authority parameter; an ordinary
aggregate parameter does not. Cleanup uses the authority
inside the value it destroys, without granting the enclosing function permission for unrelated operations.
Diagnostic-plane `report` and `log` remain exempt.

### 11.7 Observation plane

Instrumentation that the compiler generates for `capture`, `record` and completion events observes a `pure` function without changing its effect summary: capture expressions are themselves pure and infallible, and the emitted records go to a diagnostic plane that cannot feed values back into the program. The diagnostic plane is also where `report` (10.6) and the `log` statements (13) write: its records go to the task reporter (15), never to the program's standard output, and nothing written there can be read back by the program. Two equivalences are distinguished: **application equivalence** (same results and same application effects) and **trace equivalence** (also the same required observation records). Optimisation must preserve application equivalence always and trace equivalence for records declared required in an observation schema; non-required instrumentation may be elided or merged.

### 11.8 Aspects

An **aspect** is declared behaviour applied around a function. Where a contract subtracts, an aspect adds: code that runs before the body, code that runs after a successful body, a mapping for failures the body leaves unhandled, and metadata that a library reads. Aspects are how kits attach routes, authorisation, limits and schemas to ordinary functions, and how a team writes its own reusable conventions (`@transactional`, `@audited`). They are declared in ordinary modules, user packages included, and are typed, checked and lowered like any other code; there is no reflection and no runtime registry.

```fortis
// accept
import fortis.http.server { HttpMethod, HttpStatus, HttpLimits, PublicProblem, Forbidden }
import fortis.security { Authorisation, Identity }
export aspect http[R](
  method: HttpMethod,
  path: StringView,
  responses: VariantMap[R, HttpStatus],
  auth: dynamic Authorisation[Identity]? = null,
  fallback: (fn(PublicProblem) R)? = null,
  limits: HttpLimits = HttpLimits.default(),
) {
  needs who: Identity                               // minted per request by the server adapter; never a request field
  before {
    if auth != null && !auth.grantedTo(who) {
      fail Forbidden()
    }
  }
  on failure(f: Failure) R {
    if fallback == null {
      fail move f                                     // no mapping: propagate
    }
    report annotate(move f, path) as receipt          // mapping: report once, then respond
    return fallback(PublicProblem.from(receipt))
  }
  metadata
}

export aspect get[R](path: StringView, ...rest) = http[R](method: GET, path: path, ...rest)
```

**Declaration.** `aspect name[R](params) { parts }`. The name is lowercase (it does something). `R` is an optional type parameter bound at each application to the target function's success type. Parameters are ordinary named parameters with defaults; their types may be anonymous record types, so an application can carry nested properties (`limits: { bodyBytes: 65536, timeout: 5s }`). For the HTTP kit, nested record literals initialise the visible fields of `HttpLimits` and `Rate`, with omitted fields taking their declared defaults (Platform 4.1; X-1050). Grouping and named constants preserve those values; route metadata that cannot be evaluated at compile time is refused with `E-HTTP-005`, never lowered as an absent limit (X-1069). **Argument types (X-1182, for review).** An argument has its parameter's type, with `R` taken as the target's success type, whatever that type is: an optional, a function, a `dynamic` interface, a generic class or a `VariantMap[E, V]`, whose literal is judged as any variant map's (6.9), entries included. An argument not of its parameter's type is the aspect rule's `E-TYP-150` (LANG-11-09; D-57.9), and a variant-keyed literal where no `VariantMap` is expected is `E-TYP-040` there as everywhere, as is a variant map's value that is not its `V` (D-1661). A declaration name passed as an argument is typed as every value is (X-1313, for review; D-1678): a bare variant where the parameter is that enum (9.7), and a payload variant's constructor or a function's name where it is a function type, are values; a type name (an enum, a class, a newtype, an interface, an observation) is none, so `@weigh(weight: Colour)` is `E-TYP-040` whatever the parameter's type, even the type it names. Only a parameter of type `ObservationSchema` (13) and the HTTP kit's own forms below name a declaration. The HTTP kit's own `http` aspect, by declaration (and its specialisations `get` to `delete`), is the one exception: its `failures:`, `lenient:`, `fallback:` and `auth:` arguments have the forms Platform 4.1 gives them, which the kit checks, and its `responses:` map is a `VariantMap[R, HttpStatus]` whose keys are judged as any variant map's and whose values are status numbers, each an integer literal from 100 to 599 (`E-TYP-150` otherwise, as for `failures:`; D-1646). A parameter name cannot be a keyword, like any parameter. The parts are a closed set:

| Part | Meaning |
|---|---|
| `needs name: Type` | the target must have exactly one parameter of this type (two is an error naming both); the hooks use it by this name with the mode the target declared (`needs db: editable Db` requires an `editable` parameter) |
| `needs Contract` | the target must carry this contract in its modifier position |
| `before { … }` | runs before the body, with the aspect's arguments and `needs` parameters in scope; its locals end when it ends |
| `after(result: R) { … }` | runs after a successful body with a read loan of the success payload (exactly one outcome layer removed for a `try` target), leaving the target's returned value intact; may `fail` under the same rule as `before`, but only when `R` is not linear, since a failing `after` would leave the result with no consumer (`E-OBL-008`) |
| `on failure(f: Failure) R { … }` | receives any failure that `before`, the body or `after` leaves unhandled, owning its obligation; must `return` an `R` or `fail` (re-failing to map a low-level failure to a domain one is permitted) |
| `metadata` | marks the arguments as data readable by a library through the toolchain (a router, a schema generator) |

A `needs` binding is selected by resolved type, including type arguments and their nominal identities; outer
refinements do not distinguish candidates. The woven hook retains the selected parameter and its declared mode.
An aspect with an `after` or `on failure` hook cannot bind an owned target parameter through `needs`,
on either a function or a method (`E-TYP-150`; X-1100). The body destroys that parameter before these
hooks run (7.9). A before-only aspect may borrow it.
Its name denotes the same place as that parameter, including the receiver: lending both names in one call is
judged as lending that place twice (`E-OWN-012`; X-1066).

A specialisation `aspect name[R](params, ...rest) = other[R](fixed: value, ...rest)` declares one aspect as another with some arguments fixed; `...rest` forwards every remaining named argument unchanged. **Forwarded arguments (X-1320, for review; D-2082).** An argument has the type of the parameter it binds at every level of a specialisation: an application's argument for the specialisation's own parameter is judged against that parameter's type, and a parameter the specialisation passes on (`aspect wide(m: Int<0..100>) = lim(n: m)`) is an argument of the base's parameter like any other, judged by its written type, interval and count included, since that type is all the forwarded value is known to hold. So with `aspect lim(n: Int<0..5>)`, `wide`'s `m` is `E-REF-001`, as the literal in `@lim(n: 50)` is, an `m: String` would be `E-TYP-150`, and `@wide(m: "fifty")` with `wide(m: Int)` is `E-TYP-150` at the application. At every level the aspect's own type parameter `R` stands for the target's success type before any argument is judged, in the level's parameters and so in the names it passes on: with `aspect wide[R](m: R) = lim(n: m)`, `@wide(m: 9)` on a function returning `Int` passes an `Int` into `Int<0..5>` (`E-REF-001` at `m`), and `@wide(m: "hello")` on one returning `String` passes a `String` into `lim(n: Int)` (`E-TYP-150`). A specialisation's callback parameter is judged at every level too, against the application's function or the name a level above passes on, so `aspect via(g: fn() Int) = call(f: g)` refuses `@via(g: word)` for `func word() String` (`E-TYP-150`, the base's `callback ... has type` record) (X-1334, for review). A specialisation is judged where it is applied, as its fixed arguments are. There is no `around` hook and no access to the body: an aspect can never change what a line inside the function means, and cannot re-run the body (a retry is a library function taking a `fn once`, not an aspect).

For an async target, its before hooks, body, after hooks and failure handlers belong to the same deferred call: none runs at future construction or cold destruction, and polling runs them in the ordinary aspect order (X-764).

**Application.** `@name(args)`, or `@name` alone for an aspect whose parameters all have defaults or that has none, on the lines directly above a function head (after any documentation comment, before `export`), a method's included. Written above any other declaration or class member (a class, an enum, a constant, a type, a model or another declaration head, a field, a test...), an application applies to nothing and is refused (`E-TYP-150`) at its `@`, whatever aspect it names: apply the aspect to the functions or methods it is meant for (D-3028). An aspect applies to a method exactly as to a function (v0.5 R9). The current grammar accepts applications in class and enum bodies; mixin and `implement` method applications remain unavailable (D-1337). Its hooks see the target's parameters through `needs`, by the names it gives them, and `self` with the receiver mode the method declares (9.3); the ordinary ownership rules apply to their use. A hook naming `self` requires a receiver (`E-TYP-150`). Other names in a hook resolve in the aspect's declaring module (4.4), including that module's imports and private helpers, so a name its target does not bind through `needs` names nothing of the target (`E-NAM-001`). A name that the module declares and a target's parameter also has is the module's, on a function and on a method alike: what a hook means never depends on the names its targets give their parameters. Fortis 1.0's VM and native code read a method's parameter there, and its interpreter the constant (D-2368). The current weave refuses hooks on functions or methods that consume target parameters (`E-TYP-150`; X-1055, X-1067). It also refuses method hooks with owned linear inputs, and `after` or `on failure` hooks on a method with an owned input (`E-TYP-150`; D-1335). A non-linear `owned self` may have before hooks that borrow it, followed by the consuming body. Consumption is judged by the ordinary ownership analysis, including grouped expressions, calls, closure captures and owning matches, rather than the spelling of a move (`E-TYP-150`; X-1067). Arguments are compile-time constant expressions: literals, record and variant-map literals of them, enum values, `fn` literals without captures, and names of declarations such as observation schemas, functions or enum variants (a variant name used where a function type is expected denotes its constructor, 9.7). The first declared parameter may be passed positionally; all others are named. An application whose arguments do not match the declaration, an unknown aspect, an unmet or ambiguous `needs`, or `...rest` outside an aspect's parameter list is rejected (`E-TYP-150`).

**Elaboration.** `@a(args) @b(args) func f(params) R { body }` elaborates, before ownership and effect checking, to:

1. an inner function `f.body(params) R` holding the original body, marked `try` if the original is or if any applied hook can fail;
2. an outer `f(params) R` with the same signature that runs the `before` hooks in application order (first line first), then calls `f.body`, then the `after` hooks in reverse application order;
3. around all of that, the `on failure` hooks, **innermost first**: a failure from any step goes to the last-applied aspect's handler; if it re-fails, to the next outer one; a handler that returns a value completes the function with it. The first line is therefore the outermost wrapper both for `before` (runs first) and for failure handling (sees a failure last).

The activation owns a successful body result while the after hooks borrow it. If an after hook fails,
the abandoned owned result is destroyed exactly once when the handler chain returns a replacement or
lets the failure escape, before the activation completes its observation frame (X-1074, X-1101; D-1450).
A borrowed result is not destroyed. If a hook or handler ends in a defect, no further destruction runs
(10.8); a defect in the abandoned result's cleanup likewise prevents any later cleanup.

Failure sets follow that handler chain (X-805, X-806): the failures of all before hooks, the body and all
after hooks join as the input to the innermost handler. Each handler replaces that set with its propagated
or replacement identities before the next outer handler sees it. A handler with no possible failure input
adds no escaping identity. If a failure can escape all handlers, the target must be `try`, as for an
undecorated function (`E-EFF-001`; D-838). The aspect's result parameter is bound to each target's success
type, including a handler's returned value and callback parameters (X-806; D-839).

Constant callable aspect arguments retain the claims of their resolved declarations or checked capture-free literals when substituted into a hook; they must first be assignable to the aspect parameter type (X-763). An unclaimed declaration still permits blocking. This is the constant substitution of elaboration, not a narrower effect for a runtime callback parameter.

The elaborated outer function is checked as a whole: a `before` that fails with a linear `owned` parameter still unconsumed is `E-OBL-001` like any other path (a non-linear owned parameter is simply dropped on that path); a hook that moves a `needs` parameter the target holds by loan, allocates under `noalloc`, reports under `pure`, or calls `Host.capabilities()` is rejected by the ordinary rules. A `before` may `fail` on a non-`try` target only when an `on failure` of the same or an outer aspect maps every failure to a value; otherwise the target must be `try`. Cancellation unwinds through hooks like any blocks. A before hook that may reach `checkpoint()` is checked while the target owns its linear parameters; an after hook is checked while the target owns its successful result. A live non-`Abandonable` value in either position is `E-OBL-005`, including when a helper reaches the checkpoint (12.4; X-1136, for review). For observation purposes, "success" and "failure" describe the completion of the outer function, so a mapped failure is a success exit, and the frame belongs to that activation. The observation frame, its activation clock and its INTERNAL span cover the whole elaborated activation, including before hooks, after hooks and failure handlers (X-1074). Only its function or method body, outside any closure, may write `capture`; a hook or a closure uses `record` with an explicit schema (13; X-1072, X-1073). A failure raised in a hook names that hook's frame, including a `before` hook (X-1068). The hooks' effects join the function's summary. There is no aspect at run time. A function's coercions (8.5) run before its outer function's hooks: the hooks, `needs` and the body see the coerced values, and a coercion's failure is not handled by `on failure` hooks (X-1413).

**Core aspects.** The core declares two aspects. `observe(schema: Schema)` attaches an observation schema (section 13) to a function. `ignorable()`, applied as `@ignorable`, lets callers drop the function's non-linear result without `discard` (5.5; X-345); it has no hooks, only metadata the checker reads, and an application of it to a function whose result is linear is rejected (`E-TYP-150`). Everything else is a library.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-11-01 | The effect set MUST be exactly the eight effects of 11.1; summaries MUST be computed transitively with the fixed-point rule of 11.3. (old EFF-001) | Transitive positive/negative graph fixtures. |
| LANG-11-02 | Fresh-region mutation and writes through the function's own `editable` parameters MUST NOT count as `mutate` (the latter form the write footprint); mutation through captures, guards or atomics MUST. (old EFF-002) | Builder/caller-buffer test pair. |
| LANG-11-03 | `noalloc` MUST be checked against the pattern whitelist for the actual target and telemetry plan, covering failures, cleanup, closures and all async phases; a conflicting policy MUST be rejected at the policy site. (old EFF-004) | Allocation audit corpus. |
| LANG-11-04 | Trusted summaries MUST be labelled `trusted`, never `proved`, and only the packages of the published compatibility set MAY declare `trusted`. (old EFF-005) | Foreign-boundary reports; a program's `trusted` declarations rejected. |
| LANG-11-05 | `async`, `try` and `recovers` MUST be written wherever the summary has them; across a module boundary only written `pure`/`noalloc` claims MAY be relied on; weakening an exported function's written modifiers MUST be a reported API change. | Semantic-diff corpus. |
| LANG-11-06 | Contracts MUST be conjunctions of 11.5 elements that contradict neither one another nor the modifiers written beside them (`E-EFF-050`), and a `capability` clause MUST name an Authority type (`E-TYP-040`); configuration MUST NOT introduce predicates absent from source. (old EFF-006, CFG-003 part) | Contract-origin fixtures; contradiction and capability-clause rejection fixtures. |
| LANG-11-07 | `io` effects other than `report` and `log` MUST require an `Authority` value in the signature, except in the entry `main` (4.6), which receives the capabilities as parameters or creates them with one direct call of `Host.capabilities()` outside every loop, lambda and hook, and in an adapter's minting function, which requires the capability it derives from; every other use of `Host.capabilities` (including one in a `main` that takes a capability parameter), and every reference to the entry `main`, MUST be rejected. | Missing-authority corpus; capability-creation corpus (loops, conditions, lambdas, hooks, function values, other modules and packages, references to the entry `main`, a `main` with capability parameters); a second creation is the runtime-invariant defect on every backend. |
| LANG-11-08 | Contracts MUST be applied in the modifier position and MUST NOT take arguments; `@` MUST apply aspects only. | Grammar corpus. |
| LANG-11-09 | Aspects MUST have only the parts of 11.8, MUST elaborate as in 11.8 before checking (hooks in application order, failure handlers innermost first), and the elaborated function MUST pass every ordinary check. | Aspect corpus incl. unconsumed-owned-parameter, moved-needs, noalloc, pure and capability negatives; elaborated-source golden tests. |

## 12. Cleanup, async and concurrency

### 12.1 `defer`

```fortis
// illustrative
defer {
  statements
}
```

`defer` registers a block to run when the enclosing block exits by any route. Only the block form exists; there is no call form. Deferred blocks run in reverse order of registration, before the block's locals are dropped. A deferred block:

- is checked as if its body were written at every exit point of the block, after the loans held by the block's own bindings have ended and before the block's locals are dropped. The places it names, inside an interpolation hole as anywhere else (3.6), must therefore be initialised at every exit: moving one of them out between the `defer` and the exit is an error (`E-DEF-002`). Between registration and exit the rest of the block may use those places freely. Loans held by bindings of *enclosing* blocks still apply at the exit and conflict as usual. Because the block's own loans have ended by then, a deferred block may not use a binding of its block that holds a loan (a view, a loan returned `from` a parameter or a receiver, whole or inside an optional, a tuple or a record, as `let t = xs.get(0)` holds one; D-364): `E-OWN-052`. A binding of an enclosing block, and a loan of a trivial value, which holds nothing, may be used.
- may not contain `return`, `fail`, `give`, `break`, `continue` or `await` (`E-DEF-001`); it cannot alter the enclosing function's outcome.
- consumes every failure it produces itself, with `or recover`, `catch … recover` or `report`; `or fail` is unavailable because there is no outcome to propagate to. A failure reported from a deferred block reaches the task reporter like any other report, labelled as raised during cleanup. Recovering a cleanup failure silently is permitted and adds `recovers` to the function's summary.
- contributes its effects to the enclosing function's summary.

This is possible because `defer` lowers to explicit cleanup code at each exit (Appendix C), not to a closure or a destructor, so no loan has to be held across the block.

Ending the block's own loans for this judgement includes loans inside optionals, tuples and records (X-754).
It changes only the state used to check the deferred body: those loans still apply to statements before the exit,
and loans held by enclosing blocks remain live during the deferred body.

```fortis
// accept
import fortis.host { FileSystem, Path }
try func copyFile(fs: FileSystem, source: Path, target: Path) Void {
  let mut input = fs.open(source) or fail
  defer { editable input.close() }            // checked at each exit; input must still be owned there
  let mut output = fs.create(target) or fail
  defer { editable output.close() }
  let data = editable input.readAll() or fail  // the defer holds no loan, so this is fine
  editable output.writeAll(data) or fail
}
```

`defer await` is not in v1 (`E-DEF-001`, like any `await` inside a deferred block); asynchronous cleanup is performed by the owning `scope` (12.5) or by explicit `await` calls before the block ends. The Delivery Programme's spike SP-06 gates any future extension.

### 12.2 Destruction order

Section 7.9 defines when values are destroyed. In summary, at a block exit: deferred blocks in reverse registration order; then owned locals in reverse initialisation order; for each class value, its `cleanup` method, then its fields in declaration order. The order is the same on every backend and under every exit kind, including cancellation observed at an `await`. A local that holds a loan is not an owned local: its end runs no `cleanup`, which runs once per value, when the value's owner destroys it (7.9, D-338).

### 12.3 Async functions and futures

An `async func f(…) T` call produces a `Future[T]` (or `Future[Outcome[T]]` when also `try`) without running the body. Arguments are evaluated at the call; the body starts at the first `await` of the future or when a `scope` launches it. `Future[T]` is linear: it must be `await`ed, launched on a scope, or `discard`ed. `discard` of a never-polled future is the one exception to the rule that linear values cannot be discarded (5.5, 6.12): it is permitted only when the future's captured environment contains no linear value and no exclusive loan (its call is not marked `move` or `editable` and took no linear value `owned`, as an argument or as `owned self`, and the future comes straight from that direct call of an async function, method or async function value; otherwise discarding it, or dropping it as a statement temporary, is `E-OBL-001`: D-978. A future that a non-async function, a generic call or a lambda returns may own whatever its maker took, which the caller cannot see, so it is never dropped this way: X-877; D-987), and it emits a `not_started` lifecycle record through the task reporter of the current task. A future holds the loans of its arguments (7.3); it may not outlive them, and may not be stored in a type without a lifetime parameter unless it holds none. A temporary argument or receiver (a call's result, a constructed value, a `copy`, an interpolated string) ends with its statement (5.7), unless its future is launched directly (`s.launch(f(…))`, `s.launchParallel(f(…))`), in which case the task owns it until the task has run: the temporaries that are the call's arguments or receiver are destroyed, newest first, when its body has run, or when it is cancelled before it starts (7.9; X-933, D-150.3). A task cancelled before it starts destroys everything its call took or made in one order, newest first: its owned arguments and those temporaries together, in reverse parameter order with the receiver last, each through the owned-result consumer of 12.5 (X-1152, for review; D-1603, D-1605). Otherwise a future that borrows a temporary is awaited within that statement: a statement that binds, assigns, returns or gives such a future, or an expression body that returns it, is rejected (`E-OWN-051`, X-251). Bind the argument first, or take the parameter `owned`.

Returning a future or storing it in a class field preserves its originating function and its unpolled
state. These operations do not allocate merely to erase the future's concrete environment; a native class
holds that environment inline, as it holds a concrete closure (X-1131, for review; D-183, D-864).

`await e` suspends the current task until `e` completes and yields its value. It consumes `e`: a future (or a task) is awaited through a place that owns it, and once. One reached through a loan or a `Shared` belongs to another owner and cannot be awaited (`E-OWN-001`, as no field can be moved out of a loan), a field of an owned value would be a partial move (`E-OWN-040`), and a second `await` is a use after move (`E-OWN-020`). `await` is permitted only directly in an `async` function body (not inside a lambda that is not itself `async`, not inside `defer`). Loans held across an `await` remain active; an exclusive loan of a `Mutex` guard may not be held across an `await` (`E-ASY-002`), nor may a value that holds one, inside an optional, a tuple, a record, an outcome or a collection, nor a binding a pattern takes one out into (D-1157). A `Task` that leaves its scope block, by `return`, `give` or assignment to a binding declared outside it, is rejected (`E-ASY-001`).

### 12.4 Cancellation

Cancellation is a signal delivered to a task. It is observed only at a **cancellation point**: `await` on the cooperative executor, and `await` or an explicit `checkpoint()` call on the parallel and blocking pools. Cancellation is not a failure: it cannot be caught, recovered or matched. When a task observes it, the current function unwinds through every block to the task boundary, running deferred blocks on the way (12.2), and the task completes as cancelled. A future is never destroyed while suspended: a cancelled task resumes at its cancellation point, unwinds and finishes. Synchronous code runs to completion. A `checkpoint()` in a synchronous function is a cancellation point when that function runs as pool work, wherever it is called from; whether a backend lets other tasks run there is not part of the program's meaning (12.7; X-933, D-1010). Work that loops on `checkpoint()` still never holds the other tasks back: before it goes on, every other task that can run does, a task not yet started included, and a sleeping task wakes when its time comes as if the work were idle, so a loop on `checkpoint()` is always reached by a cancellation (X-1151, for review; D-1619). A `Duration` deadline attached to a scope delivers the same signal when it expires. For the linearity check, a synchronous call is a cancellation point whenever its callee summary may reach `checkpoint()`, transitively through calls; an unavailable target (a function value, a `dynamic` method or a type parameter's method) may reach it even when it is `pure` (X-1123, for review). When the caller knows a callback or dynamic argument's target, its summary decides that condition; a generic body's linearity obligation is retained and checked with the actual type arguments at the call site (X-1124, for review). A factory retains the obligations of the generic callables and futures it constructs, so storing the result cannot erase them; constructing a cold future still does not run its body or cancel its caller. A trusted signature promises no cancellation beyond the core `checkpoint` operation and the callbacks it invokes; as with its effects, the adapter must uphold that promise.

Native code carries cancellation through synchronous helpers as an internal cancellable state machine,
including calls through methods and function values. Its cancellation exit runs the same deferred blocks and
abandonment as an async frame; it does not turn the source call into a future or add a cooperative cancellation
point. A call proved unable to reach `checkpoint()` keeps its ordinary calling convention, with no additional
cancellation check or allocation (X-1134, for review; D-1513). Recursive synchronous helpers reachable
from pool work use boxed cancellable calls where a cycle needs indirection. A native build that would thereby
allocate inside a `noalloc` function is refused with `E-INT-001`, naming the function and the required boxing;
cooperative-only recursive helpers retain their allocation-free convention (X-1141, for review; D-1531).
A native implementation of a synchronous interface method that needs this cancellable convention is
currently refused with `E-INT-001`, naming the method; it cannot silently use the ordinary synchronous
trait call and lose cancellation. This native limitation is carried to v1.0 (X-1146, for review; D-1575).
Whether pool work can reach a helper is decided by following function values: through bindings, parameters
(of functions, methods and closures), captures and returns, so a closure the launched work captures, hands
on or receives from a wrapper is pool work, and so is everything it calls (X-1155, for review; D-1611). Where
pool work calls a function value that cannot be followed (one read from a field, an element or a payload),
every function value that escaped into such a place counts as pool work too; when one that reaches
`checkpoint()` may be the value called, the native build is refused with `E-INT-001`, naming the call and
that value. Native code never runs a checkpoint in pool work that cannot observe cancellation.

Native code runs most `launchBlocking` work on the blocking pool's OS threads (12.5). Such work observes a
cancellation at the checkpoint where the logical schedule delivers it. Work the scheduler released early, while it
waited for other blocking work, may already have passed that checkpoint, or have started, when the logical schedule
cancels it there or before it starts: that run is speculative. Its scope waits for it to end, which it does at its
next checkpoint or at its end, and drops what it wrote meanwhile (console output, records and trace events) and how
it ended (its value, a defect or a dynamic check). The task then ends as on the interpreter: cancelled at that
checkpoint, with no result for its scope to consume, or never started, with its `not_started` record (12.3). What a
speculative run of blocking work did outside the program through a host authority stays done: a request it sent or a
file it wrote; whether that happens depends on timing, as interleavings do (12.7). Pooled work holds no `Shared`,
`Weak` or `Mutex` handle (12.5), so no speculative run changes a shared value. Work whose captures hold a failure or a
value with a `cleanup`, or whose result holds a value with a `cleanup` or an `Abandonable` one, never starts before
its task's turn, so a task that never starts consumes them as on the interpreter, and no run the logical schedule
drops makes such a result (D-1809, D-3095); so does work that reaches an `@observe` function, whose frame, its record,
telemetry and span, then comes only from runs the logical schedule keeps (D-3161). Work never goes on past a
checkpoint before its task's turn unless the build proves it unwinds silently: that neither it nor any function it
calls, reached from any expression, registers a `defer`, is an `@observe` function, holds a failure, a value with a
`cleanup` or an `Abandonable` one, or a `dynamic` value, a type parameter's value or a function value, which may hold
one, or calls a function value or a function the build cannot follow (D-3160). A
cancellation delivered at a checkpoint therefore unwinds such work there, at its turn, running its `defer` blocks,
`cleanup`s and `abandon`s with their output, as on the interpreter (review findings of 11 December; D-3096). A
`checkpoint()` in synchronous code it reaches without the cancellable convention records the point and lets the work
run on. The interpreter and the VM release no work early (X-1253,
X-1321, for review; D-1526, D-2092, D-2093).

An `await` observes cancellation before it starts and when its operand finishes, including when one poll runs
synchronous blocking work to completion. If cancellation arrived during that work, the awaiting task unwinds
before the statement after the `await`. A completed value that cannot be delivered is consumed as an abandoned
task result, reporting any failure (12.5; X-1142, for review; D-1561). This also applies to the core
`Mutex.lock` and `Clock.sleep` futures, whether awaited directly or through a binding (D-1573).

Because unwinding runs no user code other than `defer` blocks and `Abandonable.abandon`, a linear value live at a cancellation point would have no consumer. The rule is therefore: **no linear value may be live across a cancellation point** (`E-OBL-005`) unless its type implements `Abandonable`: `interface Abandonable { func abandon(owned self) Void }`, whose `abandon` must be synchronous, non-failing and non-suspending. The order at each block during an unwind is the block-exit order of 5.1 with one addition: first the block's loans end and the tasks launched on a `scope` declared in the block are cancelled and joined (12.5), which also ends the loans those tasks carried; then the deferred blocks run; then `abandon` is invoked on every other live `Abandonable` local that owns its value, in reverse initialisation order (a local that holds a loan of one is not abandoned: its owner is, once; D-338); then the locals are dropped. Unwinding means leaving the function by cancellation **or by `fail`**, so an `Abandonable` local is also the one linear value that may be live at an `or fail`: the failure path abandons it, while a normal exit still has to consume it explicitly (`E-OBL-001` on falling off the end). Unwinding a statement first ends every loan that statement activated (the loan the suspended call holds on `tx`, for example), so `abandon` always runs on a local with no active loan, exactly as a block exit ends loans before dropping locals (5.1). `Task` implements it (its `abandon` is what the owning scope invokes when it cancels and joins, so a task handle is never abandoned after the block's `defer`s), and a library handle such as a database transaction implements it by marking itself abandoned for its pool to roll back, which is exactly the "failure rolls back, success must commit" rule a transaction wants. So `let b = tasks.launch(…)` or `let tx = db.transaction()` may be live while an `await` suspends, but an `Outcome`, a `Failure` or a `Future` may not. A linear operand of a call, a constructor, a tuple or a record literal that is evaluated and not yet handed on is live in the same way: an unwind before its value is made (`both(riskyA(x), riskyB(x) or fail)`) is `E-OBL-005` unless its type is `Abandonable`, and a `return`, or a `break` or `continue` inside its loop, that leaves it is `E-OBL-001`, as for a bound one (D-933, D-935; X-841). Consume such a value before the `await`, pass it into the awaited call, or restructure. The futures and tasks the function is awaiting are not "live across" their own `await`: an awaited child future is cancelled with its parent and the parent waits for its unwind to complete.

A deferred block that may reach `checkpoint()`, directly or through a helper, is checked at every exit that runs it, against the values live at that exit, not only those live at its registration. A value already evaluated for `return`, `give` or `recover` stays owned by the exiting activation until its deferred blocks finish. Such a linear value, or another live linear obligation, is `E-OBL-005` unless its type implements `Abandonable`. Before and after hooks obey the same rule for the target's owned parameters and successful result (11.8; X-1136, for review).

### 12.5 Structured scopes and `launch`

```fortis
// accept
import fortis.host { Network }
import acme.net { Url, Body, fetch }
async try func fetchBoth(net: Network, a: Url, b: Url) (Body, Body) {
  scope tasks {
    let first = tasks.launch(fetch(net, a))
    let second = tasks.launch(fetch(net, b))
    return (await first or fail, await second or fail)
  }
}
```

`scope name { … }` is a block that owns tasks. `name.launch(future)` consumes a future and returns a `Task[T]`, which is linear and must be `await`ed inside the scope or passed to `name.detach(move task, supervisor)`, which transfers the join obligation to a `Supervisor` capability (section 11.6) and removes the task from the scope. A detached task leaves the scope that bounded the loans its future holds and may outlive them, so a detached task's future holds no loan, as a pool launch's does not: detaching one that does is `E-ASY-003` at the task (D-1123); its future takes owned values, such as a `Shared` handle from `retain()`. What a future borrows is not part of its type, so `detach` takes a task where it is launched, for that to be seen: the launch written there (`tasks.detach(tasks.launch(f(…)), supervisor)`), or `move t` of an immutable `let t` that such a launch on the same scope initialised. A `launch` takes a call written there, of a declared function or method, that moves or copies in no value whose type can hold a loan it does not show (a future, a task, a closure, a `dynamic` value, a value of a type parameter, a loan or a view, or a value holding one of them) and takes no task launched inside it; a `launchBlocking` takes a lambda written there, whose captures the pool rule judges (12.7). Any other task (a parameter, a call's or a closure's result, a `let mut`, a binding a pattern made, a field or an element) and any future launched from a binding is `E-ASY-003` at `detach`, whatever it borrows (X-956, the integrator's decision for the owner's review). A loan of a capability is the one exception: only the entry `main` has a `Supervisor` to detach with (a test takes none, 14), and its activation joins its detached tasks before it ends, so its capabilities outlive every task that borrows them and a detached task may borrow its `Console` (X-955, for the owner's review). `await task` yields `T` (the body's result, which may be an `Outcome`): a child task cannot complete as cancelled or defective without the same event reaching the parent, because cancellation of a scope cancels every task in it and a defect in any task terminates the whole scope tree up to its supervisor (10.8). `TaskCompletion[T]` (12.6) is therefore observed only by supervisors of detached tasks.

An async call's future holds every loan its receiver and its arguments carry, whatever their shape, each traced to the place it borrows: a place lent unmarked, a tuple's element (`t.0`) or a field included; a temporary or a call's result; a loan held in a binding the value reads, one unpacked from a tuple, returned through another call, generic helpers included, or held by a helper's parameter; the loans inside a tuple, a record or an optional, written there, moved in (`move pair`) or made by `present(v)`; a closure's captured loans; and a chain on a bound loan (`v.lent().show()`). A `copy` is owned and holds none. This applies to every positional or labelled argument and to every receiver; an `owned self` receiver is never a loan (7.6). Launching that future keeps those loans on its task, including a task held in an immutable binding, so detaching either form is `E-ASY-003`, as a pool launch of it is. Passing a `Supervisor` to a helper does not permit that helper to detach a task borrowing another parameter. The capability exception above is unchanged (X-1147, X-1148, for review; D-1572, D-1591, D-1593, D-1594, D-1595, D-1598, D-1840).

A `fail` or a cancellation may leave the block while it still holds `Task` values; a `return`, a `break`, a `continue` or the block's end may not, and must first consume each one (`await`, `detach`, or `abandon()`; 12.4, `E-OBL-001`) (D-1579). When the block exits while tasks are still running, whether abandoned or still held, the scope cancels them and waits for every one to finish as part of ending the block's loans, before the block's deferred blocks run (12.4), so a `defer` in the scope block never sees a loan still carried by a task; the results of tasks that were never awaited are consumed by the scope (a failure inside such a result is reported, labelled as abandoned by the scope). `await first or fail` leaving the block therefore cancels `second`. A scope never leaks a task and never leaves a loan live after its owner's block, which is what allows cooperative `launch` of futures holding loans without a separately proved scoped scheduler: the tasks run on the parent's thread and are joined before the block ends.

A child defect takes precedence over an ordinary failure or cancellation already leaving the scope.
Joining cancelled children is part of that unwind and does not observe the parent's cancellation again.
The first defect raised by a child terminates its scope tree immediately, up to its supervisor; no other
task in that tree resumes and remaining joins and cleanups do not run. The defect boundary writes one
record naming the task that raised it, retaining that identity through enclosing scopes and `Task.abandon`
(X-1128, for review; D-1457, D-1459, D-1461). A `join` in a task being cancelled cancels both futures
and waits for them in operand order, unless one raises a defect: that first raised defect takes precedence
over cancellation immediately, irrespective of operand order (D-1455).

Variants of `launch`:

| Form | Executor | Requirements |
|---|---|---|
| `s.launch(f)` | same cooperative executor, same thread | the future may hold loans of any place that outlives the task: every binding declared in or before the scope block qualifies, because the scope joins its tasks before those bindings are dropped; a task that is detached holds none (D-1123) |
| `s.launchParallel(f)` | CPU worker pool: OS threads natively, as many as the cores; the scheduler's thread on the interpreter and the VM (D-1810) | the future's environment is `Shareable` and holds no loans; cancellation observed at `await` and at explicit `checkpoint()` calls |
| `s.launchBlocking(work)` | bounded blocking pool: OS threads natively, the scheduler's thread on the interpreter and the VM (D-1526) | `work` is a synchronous `fn once() T` (not a future) whose environment is `Shareable`; it is the only place the `block` effect is permitted inside async code; it observes cancellation only at `checkpoint()` |

Natively, `launchBlocking` work runs on a pool of at most 64 OS threads, so blocking calls in sibling tasks
overlap, when it is a lambda written at the launch whose captures are owned (bare, `copy` or `move`) and whose
captures and result hold plain data, which may cross threads (D-1809). Work whose captures hold a failure or a value
with a `cleanup`, which a task that never starts consumes, reporting or running them (12.3), runs on the pool from its
task's turn and never before it, so its scope consumes them as on the interpreter. Work that holds a `Shared`, `Weak`
or `Mutex` handle runs on the scheduler's thread: the handles are `Arc` natively and could cross, but pooled tasks run
at the same time as their siblings and ahead of their turns, so a shared value one of them changes, or a lock one of
them holds, would not be met in the interpreter's order (review findings of 11 December; D-3048, D-3049). Work that
holds a `dynamic` value, a function value or a per-request handle runs on the scheduler's thread too, and the checkers and the native build say so for each such launch with the warning `E-INT-004`
and the reason (4.1); work that a test case launches and work that finds every thread busy run there too, which no
check can foresee (X-1252, X-1321, X-1451, for review; D-1809, D-3046). Pooled work keeps the logical schedule: it runs from one
checkpoint to the next when the scheduler reaches its task, it waits at a checkpoint as work on the scheduler's
thread does, so a loop on `checkpoint()` never holds a sleeping task back (12.4; D-1831), and what it writes
(console output, records and trace events) is released at that point, where its records count against the run's
one bound (15), so the output and the trace are the interpreter's. While the scheduler waits for one piece of
blocking work, each piece launched after it that waits for its turn may run its next segment early, unless it waits
at a checkpoint the logical schedule holds it at until virtual time advances: that is where the calls overlap.
Such a segment is speculative: released at the task's turn when the logical schedule runs it there, and dropped,
with how the work ended, when it cancels the task at that turn or never starts it (12.4; X-1321, for review). Work
launched before the piece waited for keeps its turn, which the logical schedule reaches only after the later tasks
(X-1315, for review). A defect in pooled work ends the process when the scheduler reaches it, after the output that
precedes it (10.8); a defect in a dropped segment does not. A scope waits for its pooled
work before its block ends; a thread is never stopped. The interpreter and the VM run blocking work on the
scheduler's thread, one task at a time (X-1251, for review; D-1526).

Natively, `launchParallel` work runs on a CPU worker pool of as many OS threads as the cores the process may use (the
environment variable `FORTIS_PARALLEL_WORKERS` names another number, from 1 to 1024), when its future is a call
written at the launch of a declared `async` function whose arguments (its receiver included, before a `Shared`
handle's dereference) and result hold plain data, with no `Shared`, `Weak` or `Mutex` handle and no host authority
but a `Console` among them (a `FileSystem`, a `Network`, a `Clock`, a `Database`, an `Outbox` acts outside the
program, which tasks running at once would do out of the interpreter's order; D-3048), and whose body, with every
`async` function it awaits, suspends only at `checkpoint()` and at those awaits. The build pools work only when it
proves this; what it cannot follow stays on the scheduler's thread. Its future is made on a worker from the arguments
it owns, from its task's turn when they hold a failure or a value with a `cleanup`, and it runs as pooled blocking
work does: from one checkpoint to the next at its
task's turn, with what it writes released there, so the output and the trace are the interpreter's, and while the
scheduler waits for one piece of pooled work, the pooled work launched after it runs at the same time, speculatively
as 12.4 says, which is where sibling tasks run in parallel. Work that finds every worker busy runs on the scheduler's
thread. Parallel work whose future sleeps, awaits a lock, opens a `scope`, joins futures or awaits a future the build
cannot follow to its function, or whose arguments hold a function value, a `dynamic` value, a `Shared`, `Weak` or
`Mutex` handle or a host authority, runs on the scheduler's thread, labelled by its executor, and the checkers and the native build say so for each such launch with the warning
`E-INT-004` and the reason (4.1). The checkers follow the `async` functions of the launch's own module that the work
awaits; an awaited function of another module is followed by the native build alone (X-1451, for review; D-1810,
D-3045).

A pool launch checks the future's whole environment at its creation, including its receiver, and carries that proof through bindings, tuples, records and branch joins, and through calls: a function that returns a parameter's value, or a closure over its parameters' values, gives a result proved where its call binds those parameters to proved arguments. `launchBlocking` judges the value its argument gives as its work, not only a lambda written somewhere inside the argument: work that is not the lambda written at the launch and whose environment is not proved so is `E-ASY-003` (X-1149, for review; D-1612). The receiver is the value of the receiver expression: a loan returned `from` another call remains a loan when used as that receiver, even though method lookup uses its underlying type (D-1539). Where the environment cannot be proved, a value whose type can hide a loan as above cannot cross the pool boundary; moving a closure also moves the loans of its captures (X-1122, for review).

The v1 executor runs every cooperative task of one `scope` tree on one thread; `launch` never requires `Shareable`. Borrowed sibling concurrency without a scope uses `join(a, b)`, which consumes both futures, polls them inside the parent and returns `(A, B)` once both have completed; it accepts futures holding loans. `join` never returns early: if the parent is cancelled, both futures are cancelled and run to completion first (unless one ends with a defect, as above), and a failure value produced by one future is simply part of the returned tuple, so the caller consumes both outcomes. If cancellation prevents the tuple being returned, the join consumes
each completed result in operand order, reporting failures as abandoned and destroying owned values,
including results of nested joins (X-1128; D-1458, D-1460). All remaining operands finish cancellation
before any completed result is consumed (D-1535). A nested join retains its operand tree through
bindings, returns and fields: the outermost join drives its leaves and consumes completed results in
flattened operand order, including failures, after every remaining leaf has finished (X-1145, for review; D-1570). The consumer follows ownership through class and record
fields, enum payloads, tuples, optionals, collections, a closure's owned captures and an unpolled future's
owned arguments. Captures are consumed in capture-list order; unpolled arguments in reverse parameter
order, followed by any consumed closure. The future is not polled (X-1144, for review; D-1568, D-1569).
It reports each contained failure once, invokes
`abandon` on an `Abandonable` value, and otherwise destroys each owned value once, with a class's `cleanup`
before its fields in declaration order (12.2). A loan is not consumed. The same consumer handles completed
results left to a scope or `Task.abandon`, and to a host supervisor (12.6; D-1536). It also handles what a task
that never started owns, when it is abandoned, its scope is left or its deadline passes first: the owned arguments
of its call and the captures of its work are consumed, and a failure among them is reported, as abandoned, or by
the supervisor of a detached task (D-1603).

A task is named after the async function that made its future, even when the future is returned by another
function or stored in a field. An async closure's future uses `lambda`; blocking work uses `work`. The executor appends
`#` and its launch number to that name (X-1129, for review; D-183, D-184).
The core futures use `Clock.sleep` and `Mutex.lock`, including when bound, joined or launched. Like a declared
async function, the operation starts when polled; constructing a lock future does not acquire its mutex
(X-1135, for review; D-1517). A launched composite `join` uses `join` with the same launch-number suffix,
whether launched inline, from a binding or with nested operands; its operands keep their own names
(X-1140, for review; D-1538).

### 12.6 Task completion

A supervisor observing a detached task receives `TaskCompletion[T]`:

```fortis
// accept
enum TaskCompletion[T] {
  Completed(value: T)
  Cancelled(reason: Cancellation)
  Defect(info: TaskDefect)
}
```

`Completed` carries the body's result, which may itself be an `Outcome`. `Cancelled` and `Defect` are distinct from domain failures and are never seen as a `Failure`. `TaskCompletion[T]` is linear when `T` is linear; a supervisor consumes it with `match`.

The host `Supervisor` writes a `task-completion` record with the detached task's `task` name and `outcome`.
For `Completed` it then consumes the body's result by the owned-result consumer of 12.5. Each contained
failure produces one `runtime-failure` record with `reported_by: supervisor` and `task` naming that detached
task; it retains the failure's ordinary code, origin and payload. An owned success value is destroyed once.
A domain failure remains a `Completed` result, not a `Defect` (X-1139, for review; D-1537).

If consuming that completed result raises a defect, the supervisor writes one `defect` record after
`Completed`, naming the detached task, even if it completed before `detach`. It writes no second
`task-completion` record. On the interpreter and VM the defect ends that disposal, and the process
continues; a successful `main` still exits 0. Native code records the same defect and aborts the process
with its defect exit status, 3, as 10.8 requires (X-1143, X-1217, for review; D-1567).

### 12.7 Sharing data between tasks

A value crosses `launchParallel`/`launchBlocking` only if its type is **`Shareable`**, a structural property:

| Shareable |
|---|
| trivial types; `String`, `Bytes`, `BigInt` |
| `List`, `Array`, `Map`, `OrderedMap`, `Set`, `FixedList`, `FixedMap` of shareables |
| classes, enums, tuples and records whose fields are all shareable, a generic class, enum or newtype judged at its type arguments as 6.11 judges copyability, so a type parameter left in a field is the body's own and is shareable only under its `implements Shareable` bound (X-1381; D-2556) |
| `Shared[T]` and `Weak[T]` where `T: Shareable`; `Mutex[T]` where `T: Shareable`; `AtomicInt`, `AtomicBool` |
| `fn`/`fn once` closures whose captures are all `copy` or `move` of shareables |
| capability values; the data kit's `Database` (11.6, X-964) |
| `dynamic I` where `I` requires `Shareable`, itself or through an interface it requires: every implementation of such an interface is Shareable, checked where it implements it (9.5), so the class behind the value, unknown where it crosses, is too (DQ6; X-889, X-894) |

Not shareable: the data kit's `Db` and `Tx` (11.6, X-970), loans and views, `MutexGuard`, `fn mut` closures, `Future`, `Task`, resources that declare themselves thread-bound, and `dynamic I` of an interface that does not require `Shareable`. An authority class with fields obeys the same field rule as any other class: `Authority` cannot hide a non-shareable field (D-1180). A pool launch whose future's arguments or closure's captures include a loan or a value that is not `Shareable` is rejected (`E-ASY-003`).

Mutation shared between tasks goes through `Mutex[T]`. In async code `await m.lock()` suspends until the lock is free; in synchronous code (including `launchBlocking` bodies) `m.lockBlocking()` has the `block` effect. Both return `Outcome[MutexGuard[T]] from mutex`; the guard is an exclusive loan of `T`, is not `Shareable`, cannot cross an `await`, and unlocks when destroyed. The guard owns its lock, so a value read from a guard binding bare or with `alias` (`let again = g`, `recover g`, `give g`) is a loan of that binding, which ends with it, and returning it is `E-OWN-051`; `return g` and `move g` hand the guard itself on. A closure's body written while a guard is live does not end it: the guard still cannot cross a later `await` (D-1131, D-1132). A lock taken by a task that already holds that mutex is an expected condition, not a defect (10.8): it fails with `mutex.deadlock`, which the program handles like any other failure, and the guard the task holds keeps the lock (the integrator's decision of 5 November 2026 from this section and 10.8, recorded for the owner's review; X-917, D-1066). While another task of the same executor holds the lock, `await m.lock()` suspends until that task's guard unlocks it, so pool work that holds the lock across `checkpoint()` gives way, and a cancellation is observed there as at any await (X-1153, for review; D-1614). A lock fails `mutex.deadlock` when the task already holds the mutex, or when the task that holds it cannot run until this one gives way (a wait that could never end; the integrator's amendment of 6 November 2026, for the owner's review, X-917): `m.lockBlocking()` never suspends, so it fails whenever another task holds the lock, and `await m.lock()` fails when the holder is no task of its executor, such as another request's. Natively, pooled work (12.5) never holds a `Mutex`: work holding a `Shared`, `Weak` or `Mutex` handle runs on the scheduler's thread, so every lock is taken there, in the interpreter's order, and a cycle of `lockBlocking` waits fails `mutex.deadlock` as on the interpreter (review findings of 11 December; X-1451, for review; D-1809, D-3049). A mutex whose holder stopped on a defect is poisoned: the next lock fails `concurrency.poisoned` on the interpreter and the VM, and natively the defect has already ended the process (10.8; X-952). The value is read and written through it: `guard.get()` copies it (for a `Copyable` `T`), `guard.set(value)` replaces it, dropping the old value, and `guard.replace(value)` replaces it and returns the old one, so any `T` can be taken out, changed and put back; a write through a guard is `mutate` (11.1). `AtomicInt` offers `load(order: LoadOrder = SeqCst)`, `store(value: Int, order: StoreOrder = SeqCst)`, `fetchAdd(delta: Int, order: UpdateOrder = SeqCst)` (adding with wrapping and returning the previous value), and `compareExchange(expected: Int, new: Int, order: UpdateOrder = SeqCst) Bool`. `AtomicBool` has the same `load`, `store` and `compareExchange` operations over `Bool`. `compareExchange` returns `true` exactly when the current value equals `expected` and is replaced by `new`; otherwise it leaves the value unchanged and returns `false`. Stores and updates have the `mutate` effect (11.1). `LoadOrder` has `SeqCst` and `Acquire`, `StoreOrder` has `SeqCst` and `Release`, and `UpdateOrder` has all three; an ordering outside the parameter's enum is `E-TYP-040`. Omitting `order:` is sequentially consistent. The VM and native code use Rust's corresponding orderings; a failed compare-exchange reads with `SeqCst`, `Acquire` or `Relaxed` for a requested `SeqCst`, `Acquire` or `Release`, respectively. The interpreter executes every ordering sequentially consistently. No other orderings are exposed (X-1118, X-1119, X-1121, X-1130; v0.7 R6). Because an exclusive loan can never be shared and shared data is immutable unless behind a `Mutex` or atomic, Fortis programs are data-race free by construction; this is a property of the source rules and the VM and native backends both preserve it. An application's requests, each a task on a host thread, share its state on the same terms: the state is `Shareable` and every route reads it through `self` (Platform 2.3; R4, DQ7, X-933). No agreement between backends is claimed for the timing of interleavings. The interpreter and the VM run `launchParallel` and `launchBlocking` work on their scheduler's thread; native code runs pooled work of both on other threads, at the same time as its siblings, sharing no `Shared` value or lock with them, and the work it keeps on the scheduler's thread is named by the warning `E-INT-004` (12.5; X-1451; D-1526, D-1809, D-1810, D-3048).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-12-01 | `defer` bodies MUST be checked at every exit as in 12.1, MUST NOT alter the function's outcome, and the places they name MUST be initialised at every exit. | Defer corpus with every exit kind. |
| LANG-12-02 | Failures inside `defer` MUST be consumed in the body and MUST NOT replace the primary outcome; reports from cleanup MUST be labelled as such. (old RES-002) | Multiple-failure execute tests. |
| LANG-12-03 | `Future` and `Task` MUST be linear; a pending future MUST never be destroyed; cancellation MUST be observed only at the cancellation points of 12.4. (old ASY-001, ASY-003) | Cancellation corpus. |
| LANG-12-04 | A scope MUST join or cancel every task it launched before its block exits. (old ASY-004) | Scope corpus and leak tests. |
| LANG-12-05 | Only `Shareable` environments MAY cross `launchParallel`/`launchBlocking`; loans MUST NOT cross any launch except cooperative `launch` within the owner's block. (old ASY-002) | Borrowed-spawn rejection and native compile tests. |
| LANG-12-06 | A `MutexGuard` MUST NOT be live across `await`. | Guard corpus. |

## 13. Observation schemas and statements

The core defines the `observation` schema declaration and two statements that record facts about an activation; everything downstream (destinations, projections, export) is the Telemetry kit.

```fortis
// accept
import acme.orders { CustomerTier, Region, TransactionId }
observation OrderProcessing {
  version: 1                         // optional; 1 when omitted
  customerTier: CustomerTier         required: all
  region: Region                     required: all
  transactionId: TransactionId?      required: success
  encoding: bounded(512)
}
```

A schema names typed fields, each with `required: all | success | failure | none`, which may be left out and is then `all`, the strictest, so a schema whose events only `record` writes names its fields alone (`observation OrderPlaced { large: Bool }`, X-892), an optional `version` and an encoding bound. Every field type must be `Encodable`, checked recursively like any derivation (6.10); since `Secret[T]`, authorities, loans, resources, closures, futures and tasks are not `Encodable`, none of them can occur anywhere inside a captured value. A schema is attached to a function or method with the core aspect `@observe(OrderProcessing)` (11.8), or by a library aspect that takes a schema as a property.

```fortis
// accept
import acme.orders { Order, Payments, Receipt, OrderProcessing }
@observe(OrderProcessing)
async try func processOrder(order: Order, payments: Payments) Receipt {
  capture customerTier = order.customer.tier
  capture region = order.customer.address.region
  let receipt = await payments.charge(order) or fail
  capture transactionId = receipt.transactionId
  return move receipt
}
```

`capture field = expression` assigns a snapshot of `expression` to the named field of the **observation frame** of the current activation. The frame's fields and their types come from the observation schema attached to the function or method (`@observe(OrderProcessing)`). A `capture` is written only in the body of that function or method, outside any closure. In a lambda at any depth, including one in an observed body or an aspect hook (`before`, `after` or `on failure`), it is rejected with `E-OBS-012`: a lambda is its own activation (7, 11) and has no observation frame of its own to write. Bind the closure's result in the observed body, then `capture` that value there (X-1072). In an aspect hook it is also `E-OBS-012`, whatever schema the target carries; `record`, which names its schema, remains allowed in hooks and closures (X-1073). The expression must be `pure`, infallible, non-suspending and of the field's declared type, the destruction of the temporaries it makes included (a fresh value it reads for a call or compares, whose `cleanup` has an effect, makes it impure: `E-OBS-012`, 7.9); it takes a read loan for the statement and copies the value into the frame, so later mutation cannot affect it. A `String` field must declare a bound in the schema; values longer than the bound are truncated or omitted as the schema declares, and the frame records which happened.

The checker treats the frame as a set of definitely-assigned variables over the function's control-flow graph, including `fail`, `return`, `await` and cancellation edges:

- a field declared `required: all` must be assigned on every path before every exit;
- a field declared `required: success` (or `failure`) must be assigned before every exit of that class;
- a required field left unassigned on some applicable exit is rejected (`E-OBS-001`, naming the field and the exit);
- a second `capture` of the same field on one path is rejected (`E-OBS-010`);
- a `capture` inside a loop body is rejected (`E-OBS-011`); repeated measurements use `record`;
- a `capture` or `record` whose expression has an effect, or that names no field of the attached schema, is rejected (`E-OBS-012`).

A `return` leaves after its expression, so a field captured in every branch of a returned `match` or `if` is captured at it (D-1447). The branches of an `if` or `match` expression join as a statement's do, and a `give` that leaves a branch early leaves with the fields captured where it stands (D-1823). A deferred block's `capture` takes effect where the block runs: it counts at each exit that runs the block, and a field the path has already captured there is captured a second time (`E-OBS-010`; 12.1; D-1449). A hook's `return` and `fail` are exits of the activation, with the fields the body captured on every path that reaches the hook: none in a `before` hook, those of the body's success exits in an `after` hook, and in an `on failure` handler those of every failure it may handle, where a failing `before` hook has captured none and a failing `after` hook has the body's success exits' fields (11.8; D-1448). The interpreter, the VM and native code write the same frame on each of these paths (X-1258, for review).

`record Name(field: value, …)` emits an event of the named schema immediately, as many times as it executes; it has the same purity requirement for its arguments, and gives each field once, as a call binds each parameter once (`E-TYP-130`; 5.8, D-1137). A frame carries its schema and version, the observed function, the captured fields, the fields cut to their bound, and the activation's outcome class (`success`, `failure`, `cancelled`, `defect`), which the compiler generates and source cannot forge. Its outcome is the outer completion after all hooks and handlers: a mapped failure is success, any escaping failure is failure, and a failing before hook leaves no captured fields (11.8; X-1074). A defect raised while destroying an activation's owned parameters also completes its frame with outcome `defect`, including when a before hook prevented entry to the body (X-1101). No further cleanup runs (10.8). An activation that is cancelled before it starts produces a frame marked `not_started` without any captured fields. The frame's record carries `start`, the activation's start as Unix nanoseconds from the system clock, and `duration`, its elapsed nanoseconds from a monotonic clock, including cleanup (Platform 6.1; v0.5 R3, X-252). Both are non-negative integers; a `not_started` frame carries zero for both because no activation began. These host measurements do not require the function to receive a `Clock`.

**Counting.** A schema is *counted* when the program's `application` head lists it in `metrics:` (16; Platform 2.3; Q7, X-930), and only then: a schema no head lists writes its events and is counted nowhere, whatever its fields' types. Every field of a listed schema is a label whose type has a finite domain known at `check`, `Bool`, an enum whose variants carry no payload, or an integer type refined to at most 64 values (`Int<1..3>`), never optional; any other field is refused at the head's entry (`E-APP-004`), so a label never has an unbounded domain. Each execution of `record` on a counted schema also counts one event in the process's metric registry, the task reporter's (15): the counter is the schema's name in snake case followed by `_total`, and each field is a label, named in snake case, whose value is the field's text (`record OrderPlaced(large: true)` counts `order_placed_total{large="true"}`). Two listed schemas whose counters are spelt alike, two fields of one schema whose labels are, and a counter in the host's own `http_` families or named `telemetry_spans_dropped_total`, or `job_runs_total` in a head that lists jobs (X-1410), are refused at the head's entry (`E-APP-004`, D-1137). The host serves the registry at `/metrics` (Platform 6.6). `fortis metrics --definitions` lists each counted schema's counter with every value of each of its labels, and the program's other telemetry beside it, and `fortis metrics` shows a running service's counts of each (Platform 6.8; X-1412).

```fortis
// accept
import fortis.host { Console }
import fortis.http.server { PublicApi, get }
export enum Size derive Encodable {
  Small
  Large
}
observation OrderPlaced {
  size: Size
  express: Bool
}
export class Shop {
  placed: Int
  @get("/placed")
  export PublicApi func count(self) Int => self.placed
}
application Orders {
  state: Shop
  routes: [Shop.count]
  metrics: [OrderPlaced]
}
func main(console: Console) {
  record OrderPlaced(size: Size.Large, express: false)
  console.print("placed")
}
```

Diagnostic-plane logging, explicit `report` and `record` events also charge the target allocation needed to encode
and write their records (X-812). Being exempt from capability requirements does not make them
allocation-free.

**Logs.** `log.info(message)`, `log.warn(message)` and `log.error(message)` are observation statements: each execution writes one `log` record, carrying its level, its message and the function that wrote it, to the diagnostic plane (11.7). Logging is a platform-native concern (X-147), so it needs no capability and no configuration in the program (X-345): the task reporter (15) writes the record to standard error, rendered as text on a terminal (`warn: could not take 9 nuts`) and as one JSON line otherwise, where the platform's log collection picks it up. A log record never mixes into the program's standard output, which is its own product (`console.print`), and every backend writes the same records in the same order. `message` is a `StringView`, so a literal, an interpolated literal or a `String` may be passed; it is evaluated like any argument before the record is written. A log statement has the `io` effect, like `report`, so a `pure` function cannot log; with `report`, it is the `io` that needs no authority (11.6).

```fortis
// accept
import fortis.host { Console }
func main(console: Console) Void {
  log.info("starting")
  console.print("the result")
  log.warn("finished with a warning")
}
```

**Log fields.** After its message a log statement may name fields, `log.info("order placed", id: id, large: false)`, and the record carries them as its `fields`, in the order written (Q8, X-889). Each field is `name: expression`, evaluated left to right after the message; a name given twice is `E-TYP-040`. A field's type must be `Encodable` (6.10), checked recursively like an observation field, so a `Secret[T]`, an authority, a loan, a resource, a closure, a future or a task is never a log field, at any depth (`E-TYP-090`); a view is judged as the value it views, so a `StringView` field is a `String` one. A secret may still be interpolated into the message, which shows only its fingerprint (15). A field is written as its value's canonical text (6.10), and a string as its own text: on a terminal after the message (`info: order placed (id: 3, large: false)`), and in the JSON line as the record's `fields` object, whose values are those texts (`"fields": {"id": "3", "large": "false"}`); a statement without fields writes no `fields` (X-906). On a terminal, the message and each field's text escape their control characters and line separators as a failure's text does (10.3; X-1228, X-1295, for review). Every other runtime record's text escapes, in the same way, each text a program or a client supplies: an observation's field values, which it lists in the order the activation captured them or the `record` statement names them, a test result's name, case, expected and actual values and changed snapshot lines (14), a property's failing input, written as its JSON with each object's keys in the order the property declares its parameters and each type its fields, and a request's ID, method, route and failure code; every runner writes the same text (X-1285, X-1295, for review; D-1915, D-1917, D-1960). A request's `Logger` (`request.log`, Platform 4.1, X-902) takes the same arguments by the same rule: `request.log.info("order placed", id: id)` is one message and named fields, each `Encodable`, and anything else after the message is `E-TYP-040` naming `Logger.info` (X-907).

```fortis
// accept
import fortis.host { Console }
class Point derive Encodable {
  export x: Int
}
func main(console: Console) {
  let id = 3
  log.info("order placed", id: id, large: false, at: Point(x: 1))
  console.print("placed")
}
```

```fortis
// reject: E-TYP-090 (at the marked line)
import fortis.host { Secret }
func refuse(token: Secret[String]) {
  log.warn("refused with ${token}")
  log.warn("refused", token: token)      // reject: E-TYP-090 — a Secret is not Encodable
}
```

`log` is not a keyword. The statement is `log.` followed by `info`, `warn` or `error`, its message and any named fields, written as a statement where `log` names no binding or declaration in scope, so a program that already names something `log` keeps it. Anything else after the message (a second positional argument, a spread) is `E-TYP-040`. `log` used any other way is an ordinary name, unresolved unless the program declares it (`E-NAM-001`, which also names the three levels). A failure is recorded with `report e` alone; `log` is for what is not a failure (a fallback taken, progress, a summary), so a handled failure is reported, not logged as well.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-13-01 | `capture` MUST snapshot at the statement, copying the value; expressions MUST be pure and infallible. (old OBS-001) | Mutation-after-capture tests. |
| LANG-13-02 | Required fields MUST be definitely assigned on every applicable exit exactly once; loops and double assignment MUST be rejected. (old OBS-002) | Branch/failure/cancellation corpus. |
| LANG-13-03 | Frame contents MUST be bounded by the schema; truncation or omission MUST be recorded. (old OBS-006) | Oversize corpus. |
| LANG-13-04 | Each execution of `log.info`, `log.warn` or `log.error` MUST write exactly one `log` record to the diagnostic plane, never to standard output, the same on every backend; it MUST need no `Authority` and MUST have the `io` effect. Its named fields MUST each be `Encodable`, so never a `Secret` at any depth, and MUST be written as the record's fields. | Log execute fixtures on every backend, with fields; a `pure` function that logs is rejected; a secret, nested or not, is refused as a field. |

## 14. Test declarations

A test's or property's parameters are never coerced (`E-TYP-186`); a test calls a coercion, or a function through its coerced parameter, like any function (8.5).

**Testing the implementation (X-775, X-776; R21/R22 of v0.2).** The conformance generator constructs bounded,
deterministic programs from typing derivations under sections 6 to 14, then makes variants by breaking one named
premise. This is separate from generating values for a user's `property`. Both checkers judge every program,
including the variants; agreement alone is insufficient when both accept a broken premise. Every program either
checker accepts is attempted on the interpreter, VM and native backend. Compare output bytes, exit status and
failure records, retaining all fields except backend location metadata and distinguishing Boolean, integer and
floating-point payload values. A timeout, internal error or refusal of
an accepted program is a finding, even when all backends have the same problem. Malformed JSON records and
unrecognised standard-error output are findings too. A declared failure is ordinary
behaviour only when its output, status and failure record agree. Cleanup is observable through the same output
comparison. Save the derivation, broken premise, seed, source, toolchain revision, commands and observations;
reduction preserves the named premise and the finding, with its own deadline. The initial total campaign budgets
are at most five minutes in the quick tier and about thirty minutes at tags, including reduction. Prerequisite
unit tests have a separate finite deadline; their elapsed time is not charged to a generation campaign (X-778). These finite
campaigns are evidence, not a proof of soundness. Line coverage of the Python checker and interpreter and of each
Rust crate is published separately, with commands, revision and exclusions; percentages never decide acceptance.
An already recorded implementation defect may have an explicit expected finding, limited to its construction
production, broken premise, checker codes and backend result classes (X-777). It is still generated, checked,
executed and reported; a changed symptom is a new finding. This does not make an invalid program valid.
An expected finding is pinned to the affected checker sources and expires when they change or the defect is
recorded as fixed, so it cannot exempt a regression after that fix.

Tests are declarations and part of the core grammar, so every package can be tested without a kit. The runner, property generation, fuzzing, mutation and benchmarks are in the Delivery Programme: `fortis test` runs example tests, table rows, properties and (with `--fuzz`) every property as a coverage-guided fuzz target, and reports a failing property's minimal input with the seed that replays it (X-131).

**Capabilities in tests (R25, X-817, X-818; v0.3 R13, X-932).** A `test` may name capability parameters immediately after its
quoted title: `test "deadline" (clock: Clock) { … }`. The same optional parameter list precedes `cases` and is
available inside attached `examples`. Each parameter is an unmodified, non-defaulted, non-optional core
capability type, with each nominal type at most once. Names are distinct and do not shadow the table row
binding. Each parameter is a read loan of the capability the runner owns until the activation ends. The runner supports `Clock`, `Random`, `Console`,
`FileSystem`, `Environment` and `Network`. Other types, duplicate capabilities and unsupported capabilities are
`E-TST-002`, naming the refused type. `Process`, `RawSql`, `SecretAccess` and `Supervisor`
are unsupported, and properties have no capability parameter list. Their generated parameters still obey
LANG-14-05. The parameter bindings belong only to that test body; ordinary authority, ownership and escape
rules apply. `Host.capabilities()` remains `E-EFF-010` in a test, including one with no parameters.

The following narrow choices are integrator's decisions for the owner's review (X-817, X-818). Each test
activation, including each selected table row, receives fresh capabilities. `Clock` begins at `Timestamp.epoch()`
(the Unix epoch, zero nanoseconds); awaiting its `sleep` advances virtual time by the non-negative duration
immediately and never waits for wall time. A negative duration advances it by zero; an advance beyond the
signed 64-bit instant range is a `numeric.overflow` defect, reported as a test error. The advancing instant belongs to the supplied clock. `Clock.frozen` retains its existing constant-instant
semantics and allocation contract; sleeping on that derived clock does not change its instant.
`elapsedSince` returns `numeric.overflow` when the elapsed count does not fit a `Duration` (X-818, D-858),
as the checked duration arithmetic requires. `Random` uses the test's recorded seed and the core SplitMix64
sequence; `--seed S` repeats it. `Console` records each printed line without writing process stdout.
`console.printed()` returns a snapshot `List[String]` of its lines so far. Like `expect`, it is test code:
only a test or property body or a lambda written there may call it; otherwise
it is `E-TYP-120`. It grants no capability and retains the receiver's ordinary authority requirements. In an equality with a
core `List[T]` on the left, that concrete list type supplies the expected type of the right operand, so
`console.printed() == List.of("hello Ann")` constructs owned strings without changing evaluation order (X-818).
The members of the kit module `fortis.security.testing` (a test's own token issuer, Platform 8.2) are test code
too: a call of one is allowed in a test or property body, a lambda written there, or a function of a package's test
module, and is `E-TYP-120` anywhere else, so no program's build holds the kit's fixed test keys (X-1417).
`FileSystem` starts as a fresh empty temporary directory, confined to that subtree including through symlinks (a
link that does not resolve is outside it, wherever it points; X-1030, and a link swapped in during an operation is
refused, never followed; Platform 10.1, X-1238), and is removed after the activation on success or failure. Its parent is `TMPDIR` when set and non-empty,
otherwise the platform's temporary directory (`/tmp` on POSIX). It is created exclusively with mode 0700 on POSIX,
under `fortis-test-` followed by an unpredictable suffix, retrying occupied names. If it cannot be made there, no
other parent is tried: the supplied file system has no root and every operation fails `fs.outside_root` (D-1300).
`Environment.get` returns absence, and `Config.load` reads no variable, except for the variables the test command names with `--env NAME` (repeatable): every test's `Environment` reads those from the process environment, as secrets, and no other (X-1407).
`Network` is limited to loopback (X-932): its `resolve` gives `127.0.0.1` for `localhost` and fails
`network.unreachable` for every other host, and an application the test starts with it (`Orders.start(network,
port: 0, state: …)`, the call `main` makes with `run`; Platform 2.3) listens on `127.0.0.1` only, on the port
given, 0 being one the system chooses. The running server's `client()` sends real HTTP requests to it over
loopback, and the server stops when it is destroyed, at the latest when the activation ends.
Test-result records carry `capabilities` (type names in parameter order), `seed` (unsigned decimal text),
and `clock` (the initial signed nanosecond count as decimal text, when supplied);
failing records also retain the console's lines as `printed`. The default seed is the UTF-8 title's FNV-1a
64-bit hash, as for properties. Temporary paths are not replay inputs. Selection and
seed replay create fresh equivalent state, independently of earlier tests and table rows.

**Test coverage (X-819, X-820; R26).** The Delivery Programme, section 8.1, defines the optional line,
branch and written-failure-set coverage report for program code exercised by tests, properties and fuzz inputs.
Coverage does not change checking or execution semantics.

**Attached examples (X-770, R13).** An optional `examples { … }` immediately after a named module declaration
attaches to that declaration. Functions, constants, newtypes, classes, enums, errors, interfaces, mixins,
contracts, aspects and observations may carry it; tests, properties, implementation blocks and kit heads may not.
A method, associated function, constant or conversion in a class or enum may also carry examples. The block
contains named `test` and `property` declarations, including a test's `cases` table, and no other declarations or
bare statements. There is at most one block per declaration; whitespace and comments do not break attachment.
The words `examples`, `fails`, `matches` and `snapshot` are contextual, so existing declarations and bindings with those names remain valid (X-770, X-771, X-858).
Each test has the enclosing module's scope and ordinary visibility. A member's examples are beside its body,
outside its activation: they have no implicit call, `self`, arguments or type parameters. Setup constructs a
concrete receiver explicitly and names associated members through their type. Examples cannot declare names
visible to production code or other tests. They are checked with the module, compiled only for test builds and
run by the same runner as standalone tests. Their titles share the module's test-title namespace.
`fortis view --decls`, `fortis doc` and the generated library reference show them with their declaration (3.7; X-1411).

**Expected failures (X-771, R20).** `expect expression fails`, or `expect expression fails ErrorName`, consumes
one `Outcome[T]` and its failure obligation. The optional name resolves to an error declaration, including a
module-qualified name; it does not construct an error or compare a free-form string. The expression is evaluated
once. A failure passes, provided its kind is the named error when one is written. Success or a different error
fails the test, recording the actual outcome and expected failure kind. A non-outcome is `E-TYP-040`. The success type must also be non-linear (`E-TYP-040`): a test assertion cannot discard an unconsumed linear success; use `match` to dispose of that value explicitly.
An unexpected failure propagated by an implied `or fail` records the operation's line and column in the test
evidence; for a fallible conversion these are the position of its `as` token, and for a checked region the position
of the operator that failed (`+`, `*`, a unary `-`, for `Int` and `Decimal`), on every backend (X-754; D-1673).
Integer and Decimal arithmetic directly under the assertion forms a checked region (6.4), as the operand of `or` does; proved total arithmetic is still a non-outcome.
The assertion consumes the outer outcome before implied propagation; calls inside its arguments still have the
ordinary test rules. A stored outcome may be consumed in the same way. An unexpected fallible `as` conversion in
a test or property has the same implied `or fail` as a fallible call, including each intermediate conversion in
a chain (X-772). A conversion of a table field uses the rows' common literal source type, or the target's unique visible conversion source; each row must satisfy that type. An unresolved outcome is not accepted as a failure assertion. These rules do not extend implied propagation into lambdas or outside tests.
Old explicit handlers and `or fail` stay accepted. The formatter rewrites an old failure assertion only when
resolved identities and control flow prove the same behaviour, including failure on success, grouping, evaluation
order and any reports (X-773). A handler that merely reports, recovers a dummy value and asserts that dummy cannot
in general prove failure: it also passes when the original operation succeeds with the dummy value, so it stays
unchanged unless the surrounding assertion proves otherwise.

```fortis
// accept
import acme.accounts { isAdult, loadAccount, CustomerId, Account }
test "adult boundary" cases {
  "below": { age: 17, expected: false }
  "equal": { age: 18, expected: true }
} as row {
  expect isAdult(row.age) == row.expected
}

test "guest account on failure" {
  let account = loadAccount(CustomerId(999)) catch e {
    expect e.code == "accounts.not_found"
    recover Account.guest()
  }
  expect account.isGuest()
}

property "reversing twice is identity" forall (items: List[Int<0..100>]) {
  expect items.reversed().reversed() == items
}
```

A `test` body is a block whose implicit function is `try` (`or fail` is available and a failure fails the test). A test can only react to a failure it did not expect by failing, so in `test` and `property` bodies `or fail` is implied (X-345): a call of a fallible function there has its success type, and its failure fails the test with the failure's record, exactly as `or fail` would. `expect (f() or fail) == v` is written `expect f() == v`, and `let x = f()` binds the success value. The rule covers every call in the body whose callee is fallible (`try`), except a call that is the operand of `expect … fails`, the left operand of `or` or `catch` or the scrutinee of a `match`, which consume the outcome themselves; it does not reach into a lambda written in the body, whose body is its own function. A `let` that binds such a call keeps the outcome, as before, when the body later consumes that binding as an outcome (`let o = f()`, then `o catch`, `o or …`, `match o` or `expect o fails`) or when the binding is annotated `Outcome[…]`. Integer and Decimal arithmetic in the body is a checked region in the same way (6.4): an `Int` operator the checker cannot prove safe, or a binary `Decimal` arithmetic operator, is the checked operation, and its failure fails the test, so `expect (a * b or fail) == c` is written `expect a * b == c`; arithmetic that is the left operand of `or` or `catch` keeps its own region. Writing `or fail` stays accepted. Outside tests nothing changes: an unconsumed outcome is still `E-OBL-001` or `E-TYP-040`.

```fortis
// accept
export error Negative {
  code: "demo.negative"
}

try func half(n: Int) Int {
  if n < 0 {
    fail Negative()
  }
  return n / 2
}

test "half of an even number" {
  expect half(10) == 5
  let quarter = half(half(8))
  expect quarter == 2
}

test "a negative number fails" {
  let r = half(-2) catch e {
    expect e.code == "demo.negative"
    recover 0
  }
  expect r == 0
}
```

`cases { … } as name { … }` binds each row explicitly to `name`. The row record type is inferred from how the body uses the fields (bidirectionally, as for any literal), and every row literal is then checked against it at compile time, so `quantity: 1` in a row passed to an `Int<1..10000>` parameter is checked exactly like the literal `1` would be. `expect condition` is a statement that records a typed actual/expected pair and fails the test when `condition` is false; `expect` of a non-`Bool` is an error. `expect` is test code: it may appear only in a `test` or `property` body, the `cases` bodies inside them and a lambda written there, and anywhere else (a function body, a method, a deferred block, a lambda written outside a test) it is `E-TYP-120`, as `give` outside a match arm is (the owner's decision of 29 October 2026, Q9 of v0.1; X-526, D-414). Test-only modules hold separate black-box tests and their helpers (4.2, 4.3; X-815, X-816). They do not widen the places where `expect` is permitted. Expecting a failure consumes its obligation inside the test. Test declarations are compiled only in test builds and may import test-only modules.

**Snapshot assertions (R31; X-858 to X-861).** `expect expression matches snapshot "name"` compares the text of a
value with a file the test runner keeps, so a long or many-line output is reviewed as a file rather than written into
the test:

```fortis
// illustrative
test "summary report" (console: Console) {
  printSummary(…, console)
  expect console.printed() matches snapshot "summary"
}
// a package's tests/snapshots/report.summary.txt holds the expected text; `fortis test --update-snapshots` writes it
```

`matches` and `snapshot` are contextual words after an `expect` expression, as `fails` is, so declarations and
bindings with those names stay valid. The name is a plain string literal, without interpolation or escapes, of one or
more ASCII letters, digits, `-`, `_` and `.`, beginning with a letter or digit; a name appears at most once in a
module. The assertion is test code where `expect` is (LANG-14-04), except that it is refused in the body of a
`cases` table, in a `property` and in an attached `examples` block, where every row or generated input would compare
its text with one file and an example shows its values beside the declaration (`E-TST-003`, which also refuses an
invalid or repeated name). The value is evaluated once and read, not consumed. Its text is the `String` itself, the
lines of a `List[String]` joined by `\n`, or the display text of any other `Displayable` value, as interpolation
writes it; any other type is `E-TYP-040`.

```fortis
// reject: E-TST-003
test "rounding" cases {
  "down": { n: 1 }
  "up": { n: 2 }
} as row {
  expect "${row.n}" matches snapshot "rounding"     // reject: E-TST-003
}
```

A single file's snapshots are kept in `snapshots/` beside it, named `<file stem>.<name>.txt`. A package's are kept in
its `tests/snapshots/`, named `<module>.<name>.txt` with the module's dotted name under `src/`, so two modules may use
the same name. A file holds the text in UTF-8 with `\n` line ends and one final newline; when it is read, one final
newline is removed and the rest is compared exactly. The runner reads and writes the files; the test needs no
capability. A missing file fails the test, and its evidence names the flag that writes it (`--update-snapshots`); a
snapshot is never created implicitly. A different text fails the test, and its evidence lists the changed lines:
`-N: line` for line N of the snapshot that the value lacks and `+N: line` for line N of the value that the snapshot
lacks, from a longest-common-subsequence comparison that skips a common first and last run of lines and removes before
it adds, at most 50 lines and then `... K more`. The evidence also names the file (`snapshot`), and the failing
expression's line and column. `--update-snapshots` writes every compared value to its file, creating the folder when
needed, and the assertion passes. `fortis test`, `fortisc test` and the native test runner give the same verdicts,
evidence and files.

The following narrow choices are integrator's decisions for the owner's review. X-858: the name's characters, its
first character, and refusing the assertion in tables, properties and attached examples, where one file would hold
several values. X-859: what is compared, with `List[String]` before `Displayable` (a list's display text is
`[a, b]`), and a value read rather than consumed. X-860: the folders and file names above, a module's dotted name
separating two modules of a package, and the final newline removed on reading. X-861: the evidence, the diff and its
limit, and `--update-snapshots` writing every compared value. An assertion that runs more than once in one test (in a
loop or a lambda called twice) compares each value with the one file, and under `--update-snapshots` the last value is
the one kept.

**Generated domains (X-765, R10).** A property parameter is generated from its resolved type, including its
refinements and concrete type arguments. The generated constructor must be visible at the property's declaration:
class fields must all be visible there, and a newtype uses its declared representation's checked construction rule
(6.9). Generation never bypasses private fields or an associated validation function. Tuples, anonymous records,
classes, enum payloads, newtypes and their nested concrete generic instances are constructed recursively. Recursive
data needs a terminating constructor; generation bounds its size, without replacing any value by one of another
type. Authority, loans, live tasks, linear resources, abstract interfaces and function values have no automatic
generator. The intrinsic `BigInt` and `Instant` domains are also unsupported until they have a common constructive runtime representation. An unsupported domain, or one with no inhabitant within the generation bounds, is `E-TST-001` before
any test body runs. This is a bounded constructive search, not a proof that an arbitrary type has no inhabitants.
The bounds are nominal depth 8, length 4096 and total input size 8192 nodes (including each text scalar or byte).
The runner reports the bound when it cannot construct a value. A property needing a private construction path can
instead test values supplied explicitly in a `cases` table; no unchecked generator annotation is introduced.

**Generation, reduction and replay (X-766, X-767, R11, R12).** All runners implement the versioned protocol in
`reference/testing-protocol.md`, checked by the shared tables in `tests/cases/testing/`. The default is 100 cases.
A seed and case index identify the same typed inputs on the interpreter, development VM and native runner.
`--test`, `--case`, `--seed`, `--cases`, `--replay` and `--fuzz` have the same selection and replay meaning. A saved
failure contains its protocol version, property, parameter domains and inputs, and replays without a previous
build or corpus. Invalid, mismatched or unsupported replay data is rejected before invoking the property.

Shrinking tries deterministic structural reductions within the parameter domains, retaining the same failing
expectation site (line and column, including two expectations on one line) or failure code. It reports the original and reduced inputs, attempts, accepted reductions and
whether the budget ended. Candidates are constructed on demand, stopping when the budget ends or a candidate is retained. Only an exhausted search of the available reductions establishes a local minimum;
it does not claim a globally smallest counterexample. Each trial constructs fresh inputs, including mutable
containers, so one trial cannot change the saved input of another. Fuzzing uses the same typed domains, reductions
and replay format; any backend coverage measurements are labelled with the backend that supplied them.

**Execution budget (X-870).** Each test case (an example test, a table row, a property's generated case, a
shrinking or replay trial) runs under one budget, in one unit, counted the same way by the interpreter, the
development VM and the native runner. The unit is the *step*: one for each call of a function, method, closure or
cleanup written in the program, and one for each pass of a loop written in it (each test of a `while` condition,
so a `while` whose body runs n times takes n + 1, and each iteration of `for` and `loop`). The test's own body is
not a call, and code of the standard library takes no steps, so a library operation counts only the program's
closures it calls. A program's own `equals`, `hash` or `compare` reached implicitly, through an operator (`==`,
`!=`, `<` and the rest) or a library operation (a `Set` or `Map` lookup, a sort, a list's equality), takes no step,
nor does anything it runs: how often the library calls it is the library's business, and the runners' containers
probe differently, so counting it would split the verdicts; the budget does not see inside such a call. A call
written `a.equals(b)` takes its step like any call (X-871); natively, one made through a type parameter takes none
for now, a known difference. A case may take 5,000,000 steps; the next step ends it with the error `hang: execution
budget exhausted`, evidence expecting `the case completes within its budget`. Once a case has ended, its budget run
out or an expectation failed, the budget is disarmed: the cleanups its unwinding runs take no step of it (X-871).
Those cleanups include the deferred blocks registered in every block the unwinding leaves, wherever the step that
ran out was taken: a call, or a pass of a loop in the very body that registered the block, in an `async` function
as in any other (D-2981, D-3061). Ending a case is not a failure, so it abandons nothing: an `Abandonable` value the
case owns is destroyed, as at the end of its block, not abandoned (12.4; D-3061).
The regions the budget does not count are bounded on their own, the same way on every runner (X-873): the steps
inside one implicit `equals`, `hash` or `compare` (counted from the outermost such call, which runs the same code on
every runner) may number 5,000,000, and so may the steps of all the cleanups an ended case runs; each ceiling is a
numeric `FORTIS_TEST_STEPS` allowance when that is less. An implicit call that runs out while its case is live
ends the case with the same hang error; a region that runs out once the case has ended abandons the case's
remaining cleanups, each ending at its next step, and the case keeps the verdict it ended with. The first failure
stands: once a case has ended, a later failure of code its cleanups run (a closure's failed `expect`, an
abandonment) does not replace its verdict or evidence, on every runner (X-878). Nor does such a failure excuse the
other cleanups: every value the block still owes is destroyed (7.9), with every element, field, entry, payload
and capture of what holds it, its cleanup run and its records written, before the block is left by the case's
ending. A deferred block that ends the case leaves the block's remaining deferred blocks, but not its values. A
block already
leaving by `return`, `break`, `continue` or a failure when its cleanups are abandoned keeps leaving that way. Every
later test is still run and reported, on every runner, also when a cleanup calls a function that never ends while
its case unwinds natively (from a failed `expect` inside a closure or an exhausted budget): that call is left at
its next step and its cleanup ends there (X-874). A table row's own
expressions are evaluated before its case starts, outside any budget, on every runner: a row that never ends is not
reported as a hang, so keep rows to values (X-872). Under `--mutants`, the unchanged run
reports the steps it took, and each mutant's whole test run, all its cases together, may take twice that plus
10,000 steps, each case still at most 5,000,000. The unchanged run also reports the largest region the budget does
not count that it took, R (one outermost implicit call, or the cleanups of one ended case), and each such region of
a mutant's run has a ceiling of twice R plus 10,000, at most 5,000,000 (X-879): a mutant that never ends, or whose
steps far exceed the program's, counted or not, errors when they run out, on every runner alike and in bounded time,
and is killed by the count, never by the clock, while one that only does the program's own work is not. The runners
exchange these counts through environment variables, which a person never needs to set: `FORTIS_TEST_STEPS`
(`count`, which reports the steps taken and R, or a number, a whole-run allowance that also bounds the ceilings),
`FORTIS_TEST_ALLOWANCE` (a mutant's allowance, which bounds only the whole run) and `FORTIS_TEST_CEILING` (a
mutant's ceiling of the regions). Each is ASCII digits (or `count`); any other value is no number.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-14-01 | Table rows MUST be bound explicitly with `as`; no implicit names enter scope. | Grammar corpus. |
| LANG-14-02 | `expect condition` MUST take a `Bool`; `expect expression fails [ErrorName]` MUST take an `Outcome` and consume it. Both MUST record typed evidence (X-771). | Runner golden tests. |
| LANG-14-03 | In `test` and `property` bodies, a fallible call or `as` conversion that is not the operand of `expect … fails`, the left operand of `or` or `catch` or a `match` scrutinee (an `if let` or `while let` test is not one: it handles no failure, 5.2), nor bound by a `let` that the body consumes as an outcome or annotates `Outcome[…]`, MUST behave as that operation followed by `or fail` (X-772), and integer and Decimal arithmetic there outside such an operand, a compound assignment's included, MUST be a checked region followed by `or fail` (6.4; D-1665); outside them nothing changes. | Test fixtures with implied `or fail` on calls and on arithmetic, passing and failing, on every backend; the same call outside a test, and arithmetic in a test's lambda, rejected. |
| LANG-14-04 | `expect` and core `Console.printed()` MUST appear only in a `test` or `property` body, the `cases` bodies inside them and a lambda written there (`E-TYP-120`); a member of `fortis.security.testing` also in a function of a package's test module (X-1417). | Rejection corpus (a function body, a method, a deferred block, a lambda outside a test); acceptance corpus. |
| LANG-14-06 | Test capability parameters MUST be distinct supported nominal capabilities (`E-TST-002`); each activation MUST receive the deterministic isolated state specified above, a `Network` limited to loopback, and preserve authority provenance (X-817, X-818, X-932). | Shared checker and runner cases. |
| LANG-14-07 | `expect expression matches snapshot "name"` MUST compare a `String`, the lines of a `List[String]` joined by `\n` or a `Displayable` value's display text with the runner's snapshot file (`E-TYP-040` otherwise); the name MUST be a valid plain literal, unique in its module, and the assertion MUST NOT appear in a `cases` body, a `property` or an attached `examples` block (`E-TST-003`). A missing snapshot MUST fail, never be created implicitly; a mismatch MUST fail with a line diff; `--update-snapshots` MUST write every compared value (X-858 to X-861). | Shared checker and runner tables (`tests/cases/testing/snapshot*.json`); `t4_snapshot_*`, `exec_snapshot_*` and the package fixture `conformance/testing/acme.snapshots` on all three backends. |
| LANG-14-05 | Property generation MUST construct values of the resolved parameter domains, preserve refinements and constructor visibility, and diagnose unsupported or bounded-uninhabited domains before execution (`E-TST-001`). All runners MUST share the versioned generation, reduction and replay protocol (X-765 to X-767). | Shared testing case tables; own-type, recursive, negative and replay fixtures on all three backends. |

## 15. Core runtime inventory

The core is not only a compiler: a conforming implementation ships the runtime pieces below, so that a program that imports no kit can still run. Kits add adapters and policy on top; they never replace these.

| Component | Provided by the core | Kits add |
|---|---|---|
| Executor | one cooperative executor per process running the root task and every `scope`; the parallel and blocking pools; cancellation signalling and deadlines | the Tokio-backed adapter, I/O readiness, timers, channels (Runtime host) |
| Task reporter | the diagnostic-plane sink for `report`, `log` records (13), cleanup reports and `not_started` records, and the holder of completed `capture` frames; by default it writes reports and each frame's schema identity, outcome class and duration to standard error, and **never a captured field value**: field values leave the process only through the Telemetry kit's pipeline, after redaction (Platform 6.1, 6.3), and without that kit they are retained in memory for the debugger and REPL and then discarded; the toolchain's development plan `permit-all` (`FORTIS_TELEMETRY=permit-all`, which the conformance runners set) permits every field unchanged on the record stream, an explicit choice like any plan; the process's metric registry, which counts each `record` of a schema the `application` head lists in `metrics:` (13, X-930) and the host's request metrics, and which the development adapters write to the file `FORTIS_METRICS_FILE` names when the program ends (X-908) | exporters, archive, projections (Telemetry) |
| Authorities | the marker interface `Authority`; the capabilities `FileSystem`, `Network`, `Clock`, `Random`, `Environment`, `Process`, `Supervisor`, `Console`, `SecretAccess`, `RawSql`, created for the entry `main`'s parameters or by its one `Host.capabilities()` call in `fortis.host`, and for each test activation's declared capability parameters (14, X-817); the rule for per-activation authorities (`RequestContext`, `Identity`, `Db`, `Tx`, `TaskContext`, `Queue`, minted by the owning kit's adapter; `Queue` X-1410) | the adapters that mint per-activation authorities, attenuation helpers, sandbox integration |
| Observation schemas | the `observation` head (section 13) | schema registry and pipelines (Telemetry) |
| Entry | `main` in its four forms (4.6), its parameters supplied by type, one report and exit status 1 on failure | the `application` head and lifecycle (Runtime host) |
| Standard modules | `fortis.prelude`, `fortis.text`, `fortis.regex` (`Regex[C]` and `Found[C]`, the values of a `regex` block; 16.2), `fortis.collections`, `fortis.numeric`, `fortis.numeric.math` (6.5), `fortis.time`, `fortis.money` (`Decimal` plus a run-time `Currency`; `Money.of`, `Money.zero`, `Money.add`, `Money.subtract`, `Money.multiply(money, factor: Int)`, `Money.divide(money, divisor: Int<1..>)`, `Money.greaterThan`, the arithmetic fallible on currency mismatch), `fortis.time` (`Duration.days/hours/minutes/seconds/milliseconds`, total and saturating: a count past the signed 64-bit nanosecond range (`Duration.seconds(n)` above 9223372036, `Duration.days(n)` above 106751) gives the largest `Duration`, 2^63 − 1 nanoseconds (about 292 years), on every backend, which means "never" for a timeout, a retention or an expiry (the owner's decision of 10 December 2026, review Q8, in place of X-1187's defect; D-1684), `Duration.add(a, b)`, `Duration.sub(a, b)` and `Duration.multiply(d, factor)` fallible on overflow of the signed 64-bit nanosecond count, `d.nanoseconds()`, comparison operators on `Duration`, unary `-` on a `Duration`, total, whose negation of the minimum count (−2^63 ns) is the same defect on every backend (X-1280, for review; D-1687), a `Duration` displaying as its count in the largest unit that divides it exactly (`150s`, `1h`, `250ms`, `0s`), `Timestamp.epoch()`, `Timestamp.add(t, d)` fallible on overflow, `Timestamp.after(a, b)`, `Timestamp.before(a, b)`), `fortis.host` (which also defines `Path`, built from text by `try func parse(text: String) Path`, and gives each capability its core operations: `FileSystem` `readText`, `writeAll`, `readAll`, `open`, `create`, `subtree` and the `File` it opens; `Network.resolve`; `Clock.now`, `frozen`, `sleep`, `elapsedSince`; `Random.below(bound: Int<1..>)` and `seeded`; `Environment.get`; `Process.run`; `Console.print` and test-only `Console.printed` (14, X-817); `RawSql.execute` (development adapter, no database; with the Data kit, `RawSql` is the authority a raw block's run takes, 16.3); kits add the rest. The operations that wait on the outside block the calling thread and have the `block` effect (11.1): `FileSystem`'s `readText`, `writeAll`, `readAll`, `open` and `create`, `File`'s `readAll` and `writeAll`, `Network.resolve`, `Process.run`, `RawSql.execute` and `Config.load`, so `async` code reaches them through `launchBlocking`), `fortis.config` (`Config.load(environment, files, args)`, which loads a configuration class from its layers (Platform 10.1). Its type argument is the annotation of the binding the call initialises, the call standing alone or before `or fail` or `or recover`; a call anywhere else is `E-TYP-160`. The class must be a configuration class, each field `Bool`, an integer type, `String`, `Secret[String]`, an optional of these or a nested configuration class, else `E-TYP-040`; X-905) | everything else under `fortis.*` |
| Secrets | `Secret[T]` (no codec, no capture, never a log field (13), fingerprint display: `${secret}` shows `Secret(` and eight hexadecimal digits of a hash keyed once per process, never the value, on every backend: within one run a secret always shows the same digits; `Config.load` fills `Secret[String]` fields only from `.env` and the environment, X-905) and `reveal(secret, cap: SecretAccess)` in `fortis.host`, which hands back a copy of the value and so needs a copyable `T` (6.11, `E-TYP-090`; D-2984), because the core `Environment.get` returns `Secret[String]?` | `declassify`, `Sanitiser`, authentication adapters (Security) |

Console output, and the runtime's diagnostic, log and observation output on standard error, never block an executor thread (X-813). One process-wide ordered output channel writes both streams from outside the executor, preserving their order when the streams are combined. Every backend writes a console line and a runtime record when the program writes it, from `main`, from each task and from a server's handlers: the development VM's `fortis run --vm` too, which writes no line of the conformance harness's, and writes the record held at the reporter's bound when the run ends (X-1296, for review; D-1734, D-1959). The reporter holds at most 1,000 records (PROG-NFR-13): the 1,000th is held, and past it every record is dropped and counted by one `buffer-overflow` record, written when the run ends in the held record's place, except a defect's record and the report of a failure escaping `main` (4.6, 10.8), which are never dropped: past the bound each is written when it happens and is not counted (X-1274, for review; D-1871). The bound is the run's: every record counts, whichever task writes it, natively too, where blocking work on the pool's threads hands each record and observation event to the scheduler, which counts it when it releases it (12.5); and only a record's own `kind` makes it a defect's, never a field nested in it, such as a log's `kind: "defect"` (X-1322, for review; D-2090, D-2091). A run that a dynamic check stops writes `dynamic check failed: MESSAGE` after what the program wrote, a module with no `main` among them, on the interpreter and the VM; native code builds no executable for a module with no `main` (D-1958). Every exit, including failure and defect, drains the channel before setting the exit status. Synchronous code outside the executor may wait for its output, bounding its queued storage. Queued output owns its bytes; its allocation is charged under the selected target plan (X-812, X-814).


## 16. Reserved declaration heads for kits

Kits extend the language with **aspects** (11.8) and, where a declaration is not function-shaped, with **declaration heads**: fixed keywords that introduce declarations whose bodies are validated by a versioned schema and elaborated into ordinary core declarations before type checking. The core grammar reserves them so that no identifier collides with a head of any kit, and defines the elaboration contract: a head produces classes, functions, enums, contracts and observation schemas that obey every rule in this document, and nothing else. Packages cannot add heads, tokens or grammar rules.

| Head | Kit | Elaborates to |
|---|---|---|
| `application` | Runtime host | a class of the head's name whose `run` and `start` start the host with the state's value; `main` stays the entry and calls one (Platform 2.3, X-895) |
| `explore` | Developer tooling | an exploration declaration (Delivery Programme) |
| `context` (with `provide` inside its body) and the `inject` class member | Dependency injection | constructor parameters and a generated scope struct |
| `model` | Data | a nominal data class, schema, codecs, query metadata |
| `view` (standalone, from `fortis.web.ssr`) and `component` (with `state`, `action`, `view`, `resource` inside its body, from `fortis.web.components`) | Web UI | a render function; a class with an explicit state struct, action functions, render function |
| `observation` | core (section 13); consumed by Telemetry | a frame type and schema |

A head's elaboration happens before ownership and effect checking, so kit declarations have no ownership or effect rules of their own: the generated code is checked like any other.

The `application` head's body is one the core grammar gives (X-891): one entry per line, a lowercase key, `:` and a value, which is a constant expression (4.2) or a bracketed list of them (`state: OrderBook`, `routes: [OrderBook.getOrder, operations]`, `shutdownDeadline: 20s`). The head takes no prefix and no parameter list, a body that is not such entries is `E-SYN-000`, and the Runtime host kit validates which keys it accepts and what their values name, so both checkers read one parse tree. The kit's own words are ordinary names: `state` is not reserved (Appendix A, X-890), so `state:` is a key here and `run(state: …)` an ordinary named argument.

```fortis
// illustrative
application Orders {
  state: OrderBook
  routes: [OrderBook.getOrder, OrderBook.placeOrder, operations]
  readiness: [OrderBook.loaded]
  shutdownDeadline: 20s
}
```

The Runtime host kit's `application` head is installed from v0.3 (X-889, X-895). Its body names the state's type, lists the routes, the readiness checks and the observation schemas `/metrics` counts (`metrics:`, 13, X-930), the jobs and schedules it runs (`jobs:`, Platform 5.5; X-1410), and may set the shutdown deadline and name a folder of files to serve (`files:`, X-1366); it elaborates to a class of the head's name, exported when the head is, whose `run` and `start` take the capabilities (the `Clock` without a default when the head lists jobs, X-1410), the host's settings and the state's value as arguments, so `main` stays the entry (4.6) and starts the host with an ordinary call: `Orders.run(network, port: port, state: OrderBook.create())`. The schema, the elaboration and the head's codes (`E-APP-001` to `E-APP-005`) are Platform 2.3's, and the job kit's aspects `@job` and `@schedule` and their codes (`E-JOB-001`, `E-JOB-002`) Platform 5.5's; both checkers apply them, and a state that is not `Shareable` (12.7) is `E-ASY-003` at the head's `state:`.

The `model` head also has a core grammar body (Platform 5.1; X-967, X-970): `model` followed by an uppercase name and a brace-delimited body, with no prefix or parameter list. Each line is `table: STRING`, `key name: Type`, a column `name: Type` with an optional constant default (`= constExpr`, 4.2), or an ordinary method, optionally exported and with aspects and examples as on a class method. `table` and `key` are contextual words, not reserved names. The kit requires exactly one table entry and one key; the grammar admits repeated or missing entries so the validator can name the error. Columns are exported by elaboration, without an `export` on their field lines. A key has no default: an integer newtype key is generated by the database, and other keys are supplied to `create`. Private fields, `cleanup`, `trivial`, relations and scopes are not model members in this slice (X-967). Their forbidden forms, and a raw-string table entry, are syntax refusals, before the model validator runs; an unmarked column is exported by elaboration, not a private field (X-973).

```fortis
// illustrative
export model Item {
  table: "items"
  key id: ItemId
  name: String<scalars: 1..80>
  stock: Int<0..> = 0

  export pure func inStock(self) Bool => self.stock > 0
}
```

The Data kit validates and elaborates this body before ordinary checking (X-973, retiring X-970's interim refusal). `table:` occurs exactly once and uses an ordinary, unescaped double-quoted string literal, without interpolation or a raw-string form, naming a non-empty ASCII identifier: a letter or underscore followed by letters, digits or underscores, without the case-insensitive prefix `sqlite_` (`E-DATA-001`). Exactly one column is the key, and its type is not optional (`E-DATA-002`). Columns have the scalar types of Platform 5.2, their refinements and nominal types, payload-free enums, or one optional layer (`E-DATA-003`); a default must be a constant of its column's type (`E-DATA-004`). A storage column name inserts an underscore before each ASCII uppercase letter after the first character and lowercases ASCII letters; names must be unique after that conversion, ignoring ASCII case. A method must not replace a generated member (`E-DATA-005`; the four canonical codec operations use `E-MIX-001`, as in 6.10). A model key is fixed at construction: assignment, compound assignment, an editable loan and moving out of the key field are `E-DATA-007`, including access through optionals, loans, another field or an imported model (X-992, D-1214). Each field mutation is checked on its resolved receiver after unwrapping optional, loan and newtype representation layers and substituting known type arguments. A field mutation on an abstract type parameter or unresolved receiver is also `E-DATA-007`: its bounds expose methods, not writable fields, so it cannot prove the field is a non-key column. Use a bound's method with a checked concrete implementation instead (6.10). Consuming or destructuring the whole model remains legal. Constructing a value with any valid key remains legal. Each record carries `model`, `entry` and `candidates`. Diagnostics inside a model's authored methods retain the statement's source line in checking, execution and native build commands (D-1169, D-1219). The generated class exports its columns and has column-only `Equatable` and `Codec` implementations, except that a model containing `PasswordHash` has only the internal storage codec (6.10, Platform 5.2); its ordinary methods are checked by the core. `where` arguments name non-optional model columns at most once; a positional, repeated, unknown or optional-column argument is `E-DATA-006`.

The query builder is elaborated once for each column combination used in the module, in model declaration order;
call argument order does not change its fixed statement or binding order (X-974). `limit` takes a non-negative
integer and binds it as a parameter, including zero. Every executing member is synchronous `try` with `block`,
generic over `C implements Connection`; reads loan `C` and writes take `editable C`. Its statement is fixed at
check time, with quoted identifiers and positional values, and its declarations enter the same checker and
backend lowering as ordinary classes and methods (Platform 5.1).

A payload-free enum column does not need to derive `Codec`: the generated model codec reads and writes its
canonical variant string (X-983). This permission belongs only to generated codec operations; it does not add
traits or callable codec methods to the authored enum or to an authored method of the model. Model equality
compares each column's canonical scalar text, including an optional's `null`, in declaration order (X-984).
Consequently a model with `Float` columns is `Equatable` without giving `Float` that interface; the canonical
encoding in 6.10 determines the comparison, and ordinary methods do not contribute to it.

The elaborator chooses internal names that do not capture the module's names or the model's columns (X-985).
Generated derivations and interface references resolve to the prelude even when an authored declaration uses
the same name; this applies to the model and every generated helper (D-1208). Generated local bindings use the
reserved `fortisData` prefix, including failure bindings (D-1209). The generated methods expose their checked
effect and authority summaries when the model is imported from another module; querying a model needs its
connection, not `RawSql` (D-1201). An authored method retains the ordinary module-boundary rules of 11.5.
Permission to call the kit's private `execute` and `query` intrinsics, and to use a bare enum's codec in generated
code, is tied to the generated declarations and token positions. A matching name, comment or copied declaration
does not confer it, nor does an authored method copied into the generated class. These intrinsics remain an
elaboration boundary, not an application raw-SQL API (Platform 5.1; X-967, X-971). Permission follows the source
module's identity independently of the checker's working directory (D-1202). Model imports use the same installed
standard library and resolved dependency graph as ordinary imports (D-1203).

Every other head body is a balanced token sequence of the core lexer, with one exception: a **raw template region**. The region is opened lexically, with no knowledge of the enclosing declaration: a statement (in the sense of 3.2, so a continued line is not a new statement) whose tokens are `view`, optionally preceded by `export` and by one of `server`, `client`, `hybrid`, followed by nothing, by a name, or by a name and a balanced parenthesised group, and then `{`. Where the view is a declaration the grammar requires that group to be a parameter list; inside a head body the owning kit validates it. The lexer takes the text from that `{` to the `}` that balances it, counting every `{` and `}` in between (including those of `${…}` interpolations), as one token. After fixing that extent, it scans `${…}` holes as in 3.8; a hole cut by the extent is `E-SYN-013`. Literal text remains unlexed: outside a hole, backtick runs are text and no fence ends the region. Where such a region may appear (inside a `component` body, or as a standalone `view` head) is validated by the kit like the rest of a head body. This lexical rule does not install the reserved heads in v0.4. Template syntax is otherwise the kit's to define and never adds tokens to the core.

The core grammar provides exactly four **extension slots** through which a kit's syntax enters a module, and nothing else:

1. a head block, optionally prefixed by `server`, `client` or `hybrid`, which are ordinary names anywhere else (X-893);
2. an `[export] inject [lazy] name: Type` member inside a class body (an exported slot becomes an exported field, so a consumer declared in one module can be constructed by a context in another, X-138);
3. aspects (11.8) declared by the kit and applied with `@name(args)`, which need no slot of their own because they are ordinary declarations;
4. the `cases` table syntax of test declarations.

Head words are reserved words and are never imported; importing a kit package makes its heads available, and its aspects are imported by name like any declaration. The Platform Specification lists the heads, prefixes and aspects each kit defines. A head is checked only through its kit's validator and elaboration, so a head whose kit the toolchain does not install is rejected at `check` with `E-NAM-034`, which names the kit: the core never accepts a declaration it can neither validate nor elaborate, and a test runner never reports a module with one as passing.

### 16.1 The `html` binding

Importing `fortis.web.ssr` makes the `html` binding available (v0.4; X-1001, X-1002). A block produces the
kit's `Html[C]`, where the expected type supplies `C`: `Phrasing`, `Flow`, `Items`, `Rows` or `Body`.
Without an expected category a block defaults to `Flow`, or `Body` when it contains a form or a `Body` hole.
`Html[Phrasing]` converts to `Html[Flow]`, which converts to `Html[Body]`; neither conversion goes backwards.
`Items` contains only `li` roots and belongs inside `ul` or `ol`; `Rows` contains only `tr` roots and belongs
inside `thead`, `tbody` or `tfoot`. `Phrasing` contains only phrasing content. `Flow` contains flow content
without forms. `Body` admits forms (X-996), but neither a literal form nor a `Html[Body]` hole can occur under
a form. Each element's children still obey that element's content model.

The fixed element inventory is the following; names are lowercase ASCII in this binding (X-1001).

| Group | Elements |
|---|---|
| Phrasing | `a`, `abbr`, `b`, `bdi`, `bdo`, `br`, `button`, `cite`, `code`, `data`, `del`, `dfn`, `em`, `i`, `img`, `input`, `ins`, `kbd`, `label`, `mark`, `meter`, `output`, `progress`, `q`, `s`, `samp`, `select`, `small`, `span`, `strong`, `sub`, `sup`, `textarea`, `time`, `u`, `var`, `wbr` |
| Flow structures | `address`, `article`, `aside`, `blockquote`, `details`, `div`, `dl`, `fieldset`, `figure`, `footer`, `h1` to `h6`, `header`, `hr`, `main`, `nav`, `ol`, `p`, `pre`, `listing`, `section`, `table`, `ul` |
| Specific children and forms | `form`, `li`, `dt`, `dd`, `caption`, `col`, `colgroup`, `tbody`, `thead`, `tfoot`, `tr`, `td`, `th`, `option`, `optgroup`, `legend`, `summary`, `figcaption` |

`br`, `hr`, `img`, `input`, `wbr` and `col` are void. `ul` and `ol` take `li`; `dl` takes `dt` and `dd`;
`table` takes `caption`, `colgroup` and explicit sections; `colgroup` takes `col`; sections take `tr`, which
takes `td` and `th`. `select` takes `option` and `optgroup`; `optgroup` takes `option`. `textarea` and `option`
take text only. Headings, paragraphs and other phrasing containers take phrasing content; flow containers take
flow content. `summary`, `legend` and `figcaption` belong to `details`, `fieldset` and `figure` respectively.
Nested anchors, buttons, labels and forms are refused. An anchor or button cannot contain any interactive
element (`a`, `button`, `input`, `select`, `textarea`, `details` or `label`), at any depth. A label may contain
its own control. A table has at most one caption, header section and
footer section, in that order around its column groups and body sections. A summary or legend is the first
element child of its container; a figure caption is its first or last element child. Each occurs at most once.
Whitespace may separate structural children.
`script`, `style` and foreign elements are outside this inventory; CSS, event attributes, `srcdoc`, `srcset`,
`ping` and `background` are also outside this first binding. Literal URL attributes use only relative references
or the `http`, `https` and `mailto` schemes. A dynamic URL occupies its whole attribute value.

The verifier checks a complete fragment tree: every non-void start tag has its matching end tag, attribute names
are unique ignoring ASCII case, and no element or text is placed where HTML parsing would close, move or reparent
it. In particular a paragraph cannot contain a flow element, a list contains list items, and table rows have an
explicit table section. A malformed tree or an element outside the fixed inventory is `E-EMB-002`.

A text hole in a text-bearing context takes a scalar, `String` or `StringView`, an optional or a list of these.
An absent optional writes nothing; a list writes each part in order, without separators. A fragment or list of
fragments is permitted only where its category fits. A fragment hole is refused under `a`, `button` or `label`, and in
`table`, `tr`, `select`, `dl` or another context whose children require a more specific structure. A `CsrfToken`
in text context calls its trusted `markup()` member, producing the hidden `_csrf` input (Platform 8.2).

Quoted attribute values and whole unquoted values accept scalar and string holes; the emitted value is always
double-quoted. A URL attribute (`href`, `src`, `action`, `formaction`, `poster`, `cite`, `longdesc`) accepts only `SafeUrl`.
Holes in tag or attribute names, comments, `script`, `style`, an `on…` attribute, or part of an unquoted value
are `E-EMB-003`. A hole whose type or fragment category does not fit, or a block expected at another type, is
`E-EMB-004`. Diagnostics point at the offending source character or hole, not just the opening fence.

Rendering is ordinary core code using the prelude's `String.replace`, `String.join` and interpolation, with
no new intrinsic. Holes are evaluated and rendered exactly once, from left to right; a hole's rendered string
is complete before the next hole is evaluated. A scalar first uses its canonical text. Text escaping replaces `&` with `&amp;` first, then
`<` with `&lt;`, `>` with `&gt;`, U+0000 with U+FFFD and CR with `&#13;`. Attribute escaping additionally replaces
`"` with `&quot;` and `'` with `&#39;`. If the content of `pre`, `textarea` or `listing` begins with LF, rendering
prefixes one further LF, preserving the text after HTML parsing removes the first one. These rules apply on all
three backends, and to markup written by the kit's trusted members (X-1002).

`Html[C]` holds private `content: String`. Only the elaborated block and the kit's trusted members can construct
it; copying generated-looking source confers no permission to call its constructor or read its private field.
The server writes the page from this field. There is no conversion from an arbitrary string to `Html[C]`.
The `view` and `component` heads, actions, client components and the full typed HTML and ARIA model remain
reserved for later versions.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-16-01 | Fenced blocks MUST resolve an imported binding; the html binding MUST check the fragment tree, category and each hole's context, and MUST escape scalar values as in 16.1. Only trusted elaboration and kit members may construct Html. | Shared block and HTML cases; injection corpus on three backends. |

### 16.2 The `regex` binding

Importing `fortis.regex`, in any form, installs the `regex` binding (v1.1; X-145, X-1405). A block is a
regular expression. It is checked with its module and compiled once, and its value is a `Regex[C]`, which matches
text in time linear in the text. `C` holds the pattern's named groups as fields.

| Construct | Meaning |
|---|---|
| a scalar other than `\ . * + ? ( ) [ ] { } \| ^ $` | itself |
| `\` before one of `\ . * + ? ( ) [ ] { } \| ^ $ - / #` | that character |
| `\n` `\t` `\r` `\f` `\v`, `\xHH`, `\u{H}` to `\u{HHHHHH}` | line feed, tab, carriage return, form feed, vertical tab; the scalar with that hexadecimal value (two digits after `\x`, one to six in braces after `\u`), which is not a surrogate |
| `.` | any scalar but a line feed; with flag `s`, any scalar |
| `\d` `\w` `\s`, `\D` `\W` `\S` | the ASCII classes `[0-9]` and `[A-Za-z0-9_]`; whitespace as 6.6 defines it (the Unicode `White_Space` property, which `trim`, `split` and `Text.words` use); and their complements over all scalars |
| `[…]`, `[^…]` | a class of scalars: scalars, escapes, `\d \w \s` and their complements, and ranges `a-z` whose ends are single scalars in order; a `-` first or last is itself; `[`, `]` and `\` are escaped |
| `^` and `$` | the start and the end of the text; with flag `m`, also just after and just before each line feed |
| `\A` and `\z` | the start and the end of the text, whatever the flags |
| `\b` and `\B` | an ASCII word boundary (a `\w` scalar on one side only, the text's ends counting as not `\w`) and its absence |
| `(…)` and `(?:…)` | a group, which does not capture |
| `(?<name>…)` | a named group, which captures; `name` is a lowercase identifier (3.3) that is not a keyword (Appendix A) |
| `a\|b` | either; the left is preferred |
| `*` `+` `?` `{n}` `{n,}` `{n,m}` | repetition, preferring more; followed by `?`, preferring fewer; `n` ≤ `m` ≤ 1,000 |
| `(?flags)` at the very start | any of `i` (ASCII letters match either case), `m` and `s`, each at most once |

Anything else is `E-EMB-002`, at the character that is wrong, naming the construct in the record's `construct`
field: a backreference (`\1`, `\k<…>`), lookahead or lookbehind, an atomic group or possessive repetition, a
conditional, a Unicode property (`\p{…}`), a comment group, a flag group after the start, another escape, a line end
in the text (write `\n`), an unescaped `{`, `}` or `]` outside a class, or `[` inside one, a `-` in a class that is
neither first, last nor a range's, a repetition of nothing, of an anchor or of a repetition, unbalanced brackets and
parentheses, and bounds or ranges out of order. A group's name that is not a lowercase identifier, is a keyword or
names a second group is `E-EMB-002` at the name. A pattern whose compiled size exceeds 10,000 steps is `E-EMB-002` at
the opening fence: each scalar, class, anchor and hole is a step, each group adds two and an alternation one for
each alternative, and a repetition counts its operand as many times as its upper bound, or its lower bound plus one
when it has none, and one step more.

Matching works on Unicode scalar values, and a position is a scalar offset, as `slice` takes (6.6). A match is the
one a backtracking matcher would report first: leftmost, then by the preferences above. It is found without
backtracking, in time linear in the text's length for every pattern. An iteration of a repetition beyond its
minimum that matches nothing ends the repetition, as a backtracking matcher's zero-width check does, and the groups
it set keep what they matched. A group holds what it matched the last time it took part in the match.

A hole holds a `Displayable` value (3.6), whose display text is matched literally as one atom, so `${word}+`
repeats the whole text and `${word}` never adds an operator, a class or a group. A hole may stand wherever an atom
may and take `?`, `*` or `+`. In a class, after a `\`, in a group's name or flags, or under a counted repetition it
is `E-EMB-003`. With flag `i` its ASCII letters match either case. A hole does not capture. A hole whose value is not
`Displayable`, or that can fail or suspend (3.8), is `E-EMB-004`.

The block's type is `Regex[C]`:

- with no named group, `C` is `Void`;
- with no expected type, `C` is the anonymous record with one field per named group (6.9);
- with an expected `Regex[K]` (or an optional of it), `K` is a record type, or a class declared in this module,
  whose fields are exactly the group names; the binding constructs it.

A group's field is a `String`, or a `String?` when the group can be left out of a match: under `?`, `*` or
`{0,…}`, in an alternation, or inside such a group. A `String?` field may also hold a group that cannot be left
out. A field may instead have an integer type (6.2, refined or not) when its group matches only ASCII digits, at
least one and at most 18 of them: it holds the number they spell, leading zeros and all (`"0042"` gives 42), and its
type must admit every number they can spell, 0 to 10^k − 1 for at most k digits, so `\d{4}` fits `Int<0..9999>`,
`Int` or `Int16`, and `Int<1..12>` is `E-REF-001` at the group's name; an optional field (`Int?`) takes a group
that can be left out. A missing or extra field, a field of another type, an integer field for a group that can
match other text, a field that is not optional for a group that can be left out, a class from another module, and
an expected type that is not a `Regex`, are `E-EMB-004`, naming the field and the group.

| Member of `Regex[C]` | Result |
|---|---|
| `matches(text: StringView)` | `Bool`: the whole text matches |
| `groups(text: StringView)` | `C?`: the groups of a whole-text match, or `null` |
| `find(text: StringView)` | `Found[C]?`: the first match |
| `findAll(text: StringView)` | `List[Found[C]]`: the matches left to right, none overlapping; an empty match where the previous match ended is skipped |
| `split(text: StringView)` | `List[String]`: the text between the matches of `findAll`, left to right, empty pieces kept, so a text with no match is one piece |
| `replace(text: StringView, new: StringView)` | `String`: a copy with each match of `findAll` replaced by `new`, literally |

`Found[C]` has `start` and `end` (`Int<0..>`, scalar offsets), `text: String` and `groups: C`. Every member is
`pure` and allocates. A `Regex[C]` holds no loan and never changes once built. Evaluating a block evaluates its holes
once, left to right, with read loans; a block without holes is compiled once per process, and one with holes is
compiled from its checked pattern and its holes' text in time linear in both. The block elaborates to a call of
`Regex`'s private `fortisRegexBlock`, which only the binding's generated code may make (3.8). A replacement that
refers to groups and Unicode case folding are reserved for later versions.

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-16-02 | The regex binding MUST accept exactly the dialect above, type each named group as stated, match every hole's text literally, and match in time linear in the text on every backend. | Shared pattern and match tables in both checkers and both engines; the differential oracle; linear-time and hole fixtures on three backends. |

### 16.3 The `sqlite` binding

Importing `fortis.data.sqlite` installs the `sqlite` binding (v1.1; X-993; X-1406). A block holds one
SQLite statement, checked against the `model` declarations of the module and of the models it imports (Platform
5.1): a model another module declares is visible only through an import that names it, so the module's imports
state what its SQL touches (the owner's decision of 9 December). Its text reaches the database as written, with each
hole replaced by a placeholder; a hole's value is a bound parameter and never text. The statement's kind and the
expected type give the block's type:

| Statement | Expected type | Type |
|---|---|---|
| `SELECT` | `Query[R]`, required | `Query[R]` |
| `INSERT`, `UPDATE`, `DELETE` | none, or `Change` | `Change` |
| `INSERT`, `UPDATE`, `DELETE` with `RETURNING` | `ChangeReturning[R]`, required | `ChangeReturning[R]` |
| one statement of any kind, checked only as raw (below) | `RawQuery[R]` or `RawChange` | that type |

**Statements.** The binding accepts this grammar, with SQLite's keywords (in either case), literals and operator
precedence, and nothing else:

```text
statement  = select | insert | update | delete
select     = "SELECT" ["DISTINCT"] column {"," column} "FROM" table {join}
             ["WHERE" expr] ["GROUP" "BY" expr {"," expr} ["HAVING" expr]]
             ["ORDER" "BY" order {"," order}] ["LIMIT" expr ["OFFSET" expr]]
column     = "*" | name "." "*" | expr ["AS" name]
table      = name ["AS" name]
join       = ["INNER" | "LEFT" ["OUTER"]] "JOIN" table "ON" expr
order      = expr ["ASC" | "DESC"] ["NULLS" ("FIRST" | "LAST")]
insert     = "INSERT" "INTO" name "(" name {"," name} ")" "VALUES" values {"," values} [returning]
values     = "(" expr {"," expr} ")"
update     = "UPDATE" name "SET" name "=" expr {"," name "=" expr} ["WHERE" expr] [returning]
delete     = "DELETE" "FROM" name ["WHERE" expr] [returning]
returning  = "RETURNING" column {"," column}
expr       = literal | hole | name ["." name] | "(" expr ")" | unary | binary
           | "CASE" [expr] "WHEN" expr "THEN" expr {"WHEN" expr "THEN" expr} ["ELSE" expr] "END"
           | "CAST" "(" expr "AS" ("INTEGER" | "REAL" | "TEXT") ")" | function "(" arguments ")"
           | expr ["NOT"] ("LIKE" expr | "IN" "(" expr {"," expr} ")" | "BETWEEN" expr "AND" expr)
           | expr "IS" ["NOT"] (expr | "NULL")
```

The binary operators are `||`, `* / %`, `+ -`, `< <= > >=`, `= == != <>`, `AND` and `OR`; the unary ones `-`, `+`
and `NOT`. The functions are `COUNT(*)`, `COUNT([DISTINCT] x)`, `SUM`, `TOTAL`, `AVG`, `MIN` and `MAX` (aggregates
of one argument), `MIN` and `MAX` of two or more (the smaller or larger), `COALESCE`, `LOWER`, `UPPER`, `TRIM`,
`LENGTH` and `ABS`. A name is unquoted or in double quotes; a string is in single quotes. Anything else is
`E-EMB-002`, naming it, and its correction points to a raw block: a subquery, `WITH`, a window function, `UNION`,
`INTERSECT` or `EXCEPT`, `INSERT … SELECT`, `ON CONFLICT`, `REPLACE` or `OR …`, another join form, `COLLATE`,
`GLOB`, `REGEXP`, `ESCAPE`, JSON operators, another function, `DEFAULT VALUES`, a second statement or a `;`, any
statement but these four, a parameter written by hand (`?`, `?1`, `:name`, `@name`, `$name`), a name in backticks
or brackets, a double-quoted name that names nothing (which SQLite would otherwise read as a string), and a column
position in `ORDER BY` (`ORDER BY 1`: name the column).

**Names.** A table is the `table:` of a model declared in the module or imported into it; a column is a model
column's storage name (Platform 5.1). Names compare without regard to ASCII case, quoted or not, as in SQLite. A
table given an alias is named by its alias only. A column may be qualified by its table or the table's alias, and
must be when two tables in the statement have it. A result column's alias may be used in `ORDER BY`. A name that
resolves to nothing, or to more than one column, is `E-NAM-001`, with the candidates. A column of `PasswordHash`
(Platform 5.2) is `E-EMB-004` anywhere in a block, `*` included: it is read and written only through its model.

**Types.** Every expression has a Fortis type and may be nullable:

| Expression | Type | Nullable when |
|---|---|---|
| a column | its model column's type, refinement, newtype or enum kept | the column is optional, or its table is the right side of a `LEFT JOIN` |
| an integer, real or string literal; `TRUE`, `FALSE` | the type the context gives it (an integer literal takes a refined, newtype or sized column's type; a string literal compared with an enum must name a variant), else `Int`, `Float`, `String`, `Bool` | never |
| `NULL` | the context's type; only where an optional value may stand | always |
| `-x`, `x + y`, `x - y`, `x * y` | `Int` for two integers, `Float` when either is `Float`; refinements and newtypes are dropped | either operand is |
| `x / y`, `x % y` | as above | either operand is, or the divisor's type does not exclude zero (a non-zero literal, or a refinement such as `Int<1..>`, does): SQLite gives `NULL` for a zero divisor, integer or real |
| `x \|\| y` | `String`; both operands are text (`String`, an enum, or a newtype of `String`) | either operand is |
| `= == != <> < <= > >=`, `LIKE`, `BETWEEN`, `IN` | `Bool`, the operands of one family: integers with integers or `Float`; text with text; `Bool` with `Bool`; an enum or newtype only with itself | any operand is |
| `AND`, `OR`, `NOT` | `Bool`, of `Bool` operands | any operand is |
| `x IS y`, `x IS NOT y`, `x IS NULL`, `x IS NOT NULL` | `Bool`, the operands of one family | never |
| `CASE` | its results' common type (the one each result is assignable to); conditions `Bool`, or the compared values of one family | a result is, or there is no `ELSE` |
| `COALESCE(x, …)` | the arguments' common type | every argument is |
| `CAST(x AS INTEGER)`, `AS REAL`, `AS TEXT` | `Int`, `Float`, `String`; `x` a number for `INTEGER` and `REAL`, anything for `TEXT` | `x` is |
| `COUNT(…)` | `Int<0..>` | never |
| `SUM(x)`; `AVG(x)` | `x`'s base type; `Float` | the statement has no `GROUP BY`, or `x` is nullable |
| `TOTAL(x)` | `Float` | never |
| `MIN(x)`, `MAX(x)` | `x`'s type, refinement, newtype or enum kept | as `SUM` |
| `MIN(x, y, …)`, `MAX(x, y, …)` | the common type | any argument is |
| `LOWER`, `UPPER`, `TRIM`; `LENGTH`; `ABS` | `String` (ASCII case, as SQLite), of text; `Int<0..>`, of text; `x`'s base type, of a number | the argument is |

Operands outside these rules (`name + 1`, `quantity || 'x'`, an enum compared with an integer) are `E-EMB-004`.
An aggregate is allowed only in the result columns, `HAVING` and `ORDER BY`, and never inside another
(`E-EMB-002`). In a statement with `GROUP BY` or an aggregate, every column outside an aggregate in the result
columns, `HAVING` and `ORDER BY` must stand inside one of the `GROUP BY` expressions (`E-EMB-002`). A computed
result column needs `AS` (`E-EMB-002`), unless it is the only column of a scalar row.

**Holes.** A hole's value is a parameter. Its type is one a model column may have (an integer type, `Float`, `Bool`,
`String` or `StringView`, a refinement or newtype of one, a payload-free enum) or one optional layer of such a type;
any other, `${null}` included (write `NULL`), is `E-EMB-004`. Where it stands decides what it must be:

| A hole standing | must be |
|---|---|
| compared (`=`, `<`, `BETWEEN`, `IN`, `LIKE`, …) with an expression of type `T` | of `T`'s family as above, and not optional (`E-EMB-004`: a null is never equal; use `IS`) |
| in `IS` or `IS NOT` with `T` | of `T`'s family; it may be optional |
| the value of a column in `VALUES` or `SET` | assignable to the column's type as to a `let` of that type: a refinement must be proved (`E-REF-001`), a newtype is itself, `T` fits `T?` |
| an operand of `+ - * / %` with a number | an integer type, or `Float` beside a `Float` |
| an operand of `\|\|` | `String` or `StringView` |
| the argument of `LIMIT` or `OFFSET` | assignable to `Int<0..>` (`E-REF-001` when unproved) |
| the argument of `CAST(… AS T)` | an integer type for `INTEGER`, a number for `REAL`, anything admitted for `TEXT` |
| a result of `CASE` or an argument of `COALESCE`, `MIN` or `MAX` beside typed ones | of their family |

A hole anywhere else (a result column, a bare `WHERE ${flag}`, `${a} = ${b}`) is `E-EMB-003`: give it a typed
context or `CAST` it. A hole inside a string literal, a comment or a name, or where a keyword or a name must stand,
is `E-EMB-003`. Holes are evaluated once, left to right, with read loans, and none may be fallible or suspending
(3.8, `E-EMB-004`). Each value is bound as the model members bind theirs (Platform 5.1): its canonical text (6.10)
with a type hint, so a newtype is its representation, an enum its variant's name, a `Bool` 0 or 1 and an absent
optional `NULL`.

**Writes.** `INSERT` names its columns, each once; every column that is not optional, has no default and is not a
generated integer key (Platform 5.1) must be named (`E-EMB-004`). Assigning a model's key in `SET` is `E-DATA-007`.
A value written from a hole or a literal must fit the column, refinement included; a value the database computes
from columns (`stock - ${n}`) is accepted, and is checked against the column's type when it is read (`BadRow`; the
owner's decision of 9 December).

**Rows.** `R` in `Query[R]`, `ChangeReturning[R]` and `RawQuery[R]` is a model, a class with a derived decoder whose
fields are visible here, or, for one result column, a type a hole may have. Each result column has a label: its
`AS` name, or a column's own storage name. A label matches the field whose name, or whose storage name, it equals
without regard to ASCII case. In `Query[R]` and `ChangeReturning[R]` no two columns have one label, every label must
match one field, every field without an initialiser must be matched, and each column must be assignable to its
field as to a `let` of the field's type: a nullable column needs an optional field, a refinement must be proved. A
mismatch is `E-EMB-004` naming the field and the column; an unproved refinement is `E-REF-001`.

**Raw blocks.** Expected as `RawQuery[R]` or `RawChange`, a block is checked only as SQLite text: it is one
statement (no `;` outside strings and comments), with no hand-written parameter, not a pragma, `ATTACH`, `DETACH`,
`VACUUM` or transaction control (`E-EMB-002`); its holes stand where a value may, never inside a string, a comment or
a name (`E-EMB-003`), and have the types admitted above (`E-EMB-004`); a row type with a `PasswordHash` field is
`E-EMB-004`. Tables, columns, expression types and rows are not checked: rows are decoded by label at run time, and a row that does not decode fails `BadRow`. Running a raw
block takes the `RawSql` capability as well as the connection, so a contract that excludes `RawSql` (`PublicApi`)
excludes raw SQL (the owner's decision of 9 December).

**Running.** The data kit's members run a block's value (Platform 5.1), on a `Db` or a `Tx`, failing as the
builder's members do. Building a block's value is `pure` and allocates; running it is `try` and `block`.

**Dialects.** Everything above that is SQLite's own (the tag and its module, the keywords and quoting, the `?`
placeholder, the functions and their types, the division rule and the column types of Platform 5.2) is one row of
the binding's dialect table; the passes, the hole and row rules, the diagnostics and the elaboration are shared. The
`postgres` tag, installed by `fortis.data.postgres`, takes its own row when the PostgreSQL adapter ships. The tag
`sql` is reserved for a later portable form checked against every dialect a package declares (the owner's decision
of 9 December).

| Rule | Statement | Acceptance evidence |
|---|---|---|
| LANG-16-03 | The sqlite binding MUST accept exactly the statements above, resolve every name against the visible models, type every expression, hole and row as stated, bind every hole as a parameter, and run raw blocks only with `RawSql`. | Shared block table `tests/cases/data/blocks.json` in both checkers; the SQLite oracle `conformance/tools/sql_oracle.py`; execution on three backends; hostile hole values stored and read back as data. |

## Appendix A. Keyword inventory

Reserved words of the core, with the defining section. A keyword cannot name a declaration, binding or parameter, except that it may name a method or associated function; after `.` it is an ordinary member name (3.4).

| Group | Words |
|---|---|
| Declarations | `func` `fn` `let` `mut` `const` `type` `alias` `class` `trivial` `enum` `error` `interface` `mixin` `implement` `implements` `with` `derive` `requires` `forbids` `excludes` `contract` `aspect` `needs` `before` `after` `on` `metadata` `lifetime` `from` `where` `export` `import` `as` |
| Modifiers | `pure` `noalloc` `async` `try` `recovers` `editable` `owned` `dynamic` `linear` `trusted` `once` |
| Ownership | `copy` `move` |
| Control | `if` `else` `while` `for` `in` `loop` `break` `continue` `return` `fail` `give` `recover` `match` `when` `otherwise` `is` `or` `catch` `discard` `defer` `await` `scope` |
| Values | `true` `false` `null` `present` `success` `failure` `self` `Self` |
| Observation | `capture` `record` `report` `observation` `required` `version` `encoding` |
| Embedded languages | `embed` (reserved for the file-backed form; 3.8) |
| Testing | `test` `cases` `property` `forall` `fuzz` `bench` `expect` |
| Kit heads (reserved by the core, defined by kits) | outer heads `application` `context` `model` `component` `view` `explore`; words used inside head bodies `inject` `provide` `action` `resource` |

Contextual words that are not reserved: `examples` (an attached test block, 14), `fails` (a signature failure bound, 8.1, or an outcome assertion suffix, 14), `matches` and `snapshot` (a snapshot assertion suffix, 14), `launch`, `launchParallel`, `launchBlocking`, `detach` (methods on a scope value), `retain`, `validate`, `checkpoint`, `join`, `annotate`, `cleanup`, `capability`, `lazy`, `convert` (a conversion member of a class or enum, 6.13; `to` and `from` after it are ordinary words in that position only), `coercion` (a declaration modifier directly before `func`, 8.5), `coerced` and `by` (`coerced by` after a parameter's type, 8.5; `by` stays an ordinary parameter name), `extend` (an extension's head: the first word of a top-level declaration, 9.9; X-1403), `table` and `key` (entries of the `model` head, 16, X-970), `state` (a key of the `application` head and a section of a Web UI `component` body, 16; reserved until v0.3, X-890), `server`, `client` and `hybrid` (the prefixes of a head block, read by their position before a head word, 16; reserved until v0.3, X-893), `api` (the head of a later version's API contracts declaration, PROG-PRD-15, to be read by its position: a module's top-level statement beginning with `api`, optionally after `export`, followed by a name and `{`, a form no program has today and the checkers reject; an ordinary name in every other position, X-1344). Keywords are reserved in declaration and binding positions, and are ordinary names after `.` and as method or associated-function names (3.4).

## Appendix B. Closed decisions

| Topic | Decision |
|---|---|
| Declaration vs assignment | `let` / `let mut` declare; `=` assigns only. |
| Semicolons | Parse error. |
| `Void` functions | May fall off the end; non-`Void` functions need `return`/`fail` on every path. A head may leave out `Void` (X-345). |
| Markers the declaration shows | An `editable self` receiver or `fn mut` call needs no `editable` wherever the marker could be written, and is checked as the marked call; `return` of a local `let` binding needs no `move` (X-345). |
| Type of `fail` | `Never`. |
| Match-arm value | `give`. |
| Catch binding | Explicit: `catch e { … }`. |
| Unsuffixed integer literal | Type from context, default `Int`; must fit the target refinement. |
| Float literal | Needs `.` or exponent; `f32` suffix for `Float32`. |
| Decimal literal | `d` suffix. |
| String literal | `StringView from static`; converts implicitly to `String` where one is expected (allocates). |
| Named arguments | After positionals, any order, each once; names are public API. |
| Default arguments | Pure constant expressions, re-evaluated per call. |
| Variadics | `ListView[T]` parameter. |
| Negative example marker | `// reject: E-XXX-NNN`. |
| Call-site markers | `move p`, `copy p`, `editable p` required for existing places; fresh values unmarked. |
| Closure kinds | `fn`, `fn mut`, `fn once`, always written. |
| Generic lambdas | Not in v1. |
| Const generics | `N` literal only; no generic functions over `N`. |
| Partial moves | Not in v1. |
| Non-lexical lifetimes | Not in v1; loans are lexical. |
| Stored loans (lifetime parameters on user types) | Not in v1 (X-137); `E-OWN-053`. Loans live in locals, parameters and `from` returns; the standard views and cursors are compiler-known. |
| Two-phase borrows | Yes: reserve at argument evaluation, activate at call entry. |
| Two-origin loans | Rejected. |
| Operator overloading | None; `Type.add` etc. A newtype over a number may derive its representation's operators (`derive Arithmetic`, 6.9; X-1404). |
| Or-patterns | Yes, narrow (X-345): `A \| B => v`, whole patterns of an arm, no bindings, no guard (9.8). |
| `if let` | Optionals only (X-1414): `if let present(x) = e` means `match e { present(x) => … null => … }`; `while let` likewise; no guard, no other pattern (`E-MAT-006`). |
| Range patterns | Yes, v0.1 (X-517, X-518, X-522): `a..b`, `a..<b`, one-sided `a..` and `..<b`, over the integer types and the arithmetic newtypes over them (X-1404); bounds fold as a refinement's; an empty, inverted or out-of-range interval is `E-MAT-005`; usable in payloads and alternatives; over a refined scrutinee the unguarded arms' intervals count for exhaustiveness and narrow the arm (9.8). |
| `nostate` | Removed; lint only. |
| `or die` | Removed; `try main`. |
| `yield` | Replaced by `give`. |
| `defer` call form | Removed; block form only. |
| `defer await` | Not in v1; `E-DEF-001`. |
| Executor | Cooperative single thread per scope tree; parallel/blocking pools need `Shareable`. |
| Atomics | `AtomicInt`, `AtomicBool`; `SeqCst`, `Acquire` and `Release` through `LoadOrder`, `StoreOrder` and `UpdateOrder` (12.7). |
| Hash iteration | Deterministic per build; allowed in `pure`. |
| Float equality | IEEE `==` allowed; no `Equatable`/`Hashable`/`Comparable`. |
| Entry point | `main` in the manifest's entry module. |
| File extension | `.ft`. |
| Comments | `//` only; documentation is the `//` run directly above a declaration, a `///` line being one such comment. No `/* */`, no separate documentation-comment form. |
| Transparent type aliases | Not in v1; `type` is always nominal. |
| Stored and returned loans | A returned loan says `from`; a loan is never stored in a field (7.7, X-137); `within` is removed. |
| `recovers` | A modifier, written like `try`. |
| Lambda modifiers | Same as named functions; capture brackets only when non-empty. |
| Receiver markers | `editable p.m()` and `move p.m()` required for `editable self` / `owned self` methods. |
| Kept loans at call sites | `alias p` / `editable p` required for an argument the result borrows `from`. |
| Constructor naming | `create`, `of`, `from`; there is no `new`. |
| Test rows | `cases { … } as row { … }`. |
| `report` | A statement; `report e as receipt` binds the receipt. |
| Contracts | Applied in the modifier position by name (`export FastCalculation func …`); never with `@`; no arguments. |
| Parameter coercions | A function marked `coercion`, named at a parameter with `coerced by` (`order: OrderRequest coerced by orderRequest`); pure, one argument; runs when the function is entered, before its aspects' hooks; never chosen by type, never declared on a type (8.5, X-1413). |
| Aspects | `@name(args)`, lowercase, the only use of `@`; parts `needs`, `before`, `after`, `on failure`, `metadata`; specialisation with `...rest`; `on failure` may re-fail; user packages may declare them. |
| Observation attachment | `@observe(Schema)`, a core aspect. |
| Interfaces | Nominal only; `requires` for sub-interfaces; bundles satisfied automatically; no method bodies. |
| Extensions | `extend T { methods }` (X-1403): methods only, imported by name, resolved statically and called directly; a refined target is proved of the receiver; no interface implementation (X-180 stands); one name per receiver type in scope; a type's own member is never shadowed; no generic targets in Language 1.1. |
| Serialisation | `derive Codec` (= `Encodable` + `Decodable`); canonical `toBytes`/`toText`; formats as packages with `…Serialised` mixins; hand-written `encode` and `derive` cannot coexist. |
| Projection | constructor spread `...copy p` (copies taken fields) / `...move p` (consumes the whole source); `derive convert from S` opts into a borrowed field-wise copy; `as` names the target; the retired `From[S]` and `to()` remain accepted in v0.1 (X-552). |
| Aspect hooks | `before`, `after`, `on failure`, `metadata`; failure handlers innermost first; no `around`, no body re-execution. |
| Constants | Constant expressions include record/variant-map literals, list and map literals, tuples of constants, declaration names and the `Type.of(…)` intrinsics. |
| Variant maps | `VariantMap[E, V]` written `{ Variant: value }`; `[Variant: value]` is a `Map` (6.2); optional callables need parentheses `(fn(…) R)?`. |
| Map literals | `[k: v, …]` means `Map.of((k, v), …)`, `[:]` the empty map, always the standard `Map`; no set literal (X-1415). |
| Explicit type arguments at calls | Not in v1; inferred, or annotate the binding. |
| Associated types | Not in v1; interfaces take generic parameters. |
| Variadic parameters | Only in the standard library's own signatures; a program's function cannot be variadic (`E-TYP-187`; D-3027): pass a `ListView[T]`. |
| Blocking in async code | Forbidden; `launchBlocking` takes a synchronous `fn once`. |
| Length-refined collections | Immutable; mutate an unrefined collection and `validate`. |
| Effect clauses | `pure`/`noalloc`/`async`/`try`/`recovers` stay as the signature vocabulary; a full `effects(…)` clause was considered and rejected as noise on every function. Inferred `alloc`, `block`, `nondet` are shown by tooling. |
| Standard package | `fortis` (`fortis.prelude`, `fortis.text`, …); there is no `std`. |

## Appendix C. Lowering reference and the Rust-expressible subset

### C.1 Lowering shapes

Program type names, type parameters and enum variants are encoded into a separate namespace in generated Rust
(X-592). Rust prelude and runtime names reserve no Fortis names. A newtype is lowered through its representation,
including when its name also spells a built-in type.

An integer assignment already accepted by the checker is represented at the destination's machine width
without changing its value (X-593). This representation adjustment requires the source's proved interval to
fit the destination; it does not widen the language's assignability rules.

Each row names which checker is authoritative. **Rust-checked** means `rustc`'s own type and borrow checking independently verifies the lowered shape, and a `rustc` rejection of frontend-accepted code is a compiler defect. **Frontend-checked** means the property has no Rust type; `rustc` acceptance is not evidence, and the IR validator plus the whitelisted Rust subset are the controls.

| Source construct | Native representation | Rust-checked | Frontend-checked |
|---|---|---|---|
| `type` newtype | `struct Name(Repr)` with private field | nominal identity | refinement invariant |
| class | `struct` + `impl` | field privacy | generated-constructor visibility |
| trivial type | `Copy` struct/enum | `Copy` | the trivial table |
| `copy p` | `Clone::clone` of a generated `Clone` impl | | copyable set; allocation |
| read loan | `&T` | loan validity | lexical loan end (frontend is stricter) |
| exclusive loan | `&mut T` | loan validity | field-freezing rule |
| `move p` | move | use after move | |
| `from` return | `fn f<'a>(x: &'a T) -> &'a U` | lifetime | single-origin rule |
| standard view or cursor | `&'a str`, `&'a [T]`, `struct Cursor<'a, T>` owned by its holder (`fn iterate<'a>(&'a self) -> Cursor<'a, T>`, `fn next(&mut self) -> Option<&'a T>`) | lifetime | standard types only: no user type stores a loan (X-137) |
| `Shared[T]` / `Weak[T]` | `Arc<T>` / `std::sync::Weak<T>`, read through `&T` with no run-time loan check, since a `Shared` gives read access only (7.8; X-1451; D-1809) | `Send` and `Sync` when `T` is | `retain` visibility |
| `Mutex[T]` | an `Arc`-shared state: the value in a `std::sync::Mutex` taken for one `get`, `set` or `replace`, and the Fortis lock, which records its holder; pooled work never holds one (12.5, 12.7; X-1451; D-1809, D-3049) | `Send` and `Sync` when `T` is `Send` | guard-across-await rule |
| interface | trait + generics | trait bounds | effect/refinement substitutability, coherence |
| `dynamic I` | `Box<dyn I>` / `&dyn I` / `Arc<dyn I>` | object safety | dynamic-eligibility, allocation |
| mixin | generated inherent methods | | conflicts, required methods |
| extension method (9.9) | a free function of its module whose first parameter is the receiver, in its mode, and a direct call at each call the checker resolved to it (X-1403) | argument modes | reach, the refined receiver, names in scope |
| lambda | closure with concrete environment | `Fn`/`FnMut`/`FnOnce` | declared kind is at least the kind the body needs; capture list |
| ordinary callable field | concrete environment parameter of the containing record or class (X-790) | callable kind and argument modes | source ownership and effects |
| distinct callable return statements | inline choice of environments, called through one concrete closure (X-791) | callable kind and argument modes | only the selected environment is created and destroyed |
| lambda whose result is a function type | closure returning `Box<dyn Fn…>` (a Rust closure cannot name an `impl Fn` result), so the function it returns is boxed and the lambda allocates (C.3) | `Fn`/`FnMut`/`FnOnce` | as for a lambda |
| generic call whose result is `fn(…) T`, with `T` a function type | the result adapted to return its function boxed, as every value of a function type whose result is a function type does (X-1157, for review; D-1607) | `Fn`/`FnMut`/`FnOnce` | a `noalloc` callable type is refused (`E-INT-001`) |
| distinct future return statements, or the branches of an `if` or `match` expression that make different futures | a nest of inline choices, one per `return` or branch, that is the chosen future itself; a join keeps its leaves (X-1157, for review; D-1617, D-1852) | `Future` | only the chosen future is created |
| function value across a generic boundary: a generic function's (or generic class method's) callable result, a callable passed for a generic callback, a generic class's callable field | the form its declaration gives it, a parameter read at a type parameter lent (`fn(T) Int` is `Fn(&T) -> i64`); where the instantiation's own form differs (`fn(Int) Int` takes the `i64`), a closure that converts each argument and calls the value (X-1254). The adapter owns or lends the value and allocates nothing. Where no adapter carries the value without allocating, a function type nested in another type (`List[fn(T) T]`, `VariantMap[K, fn(T) T]`, `(fn(T) Int)?`, a tuple or a record of them) or text passed as `&str` to a value made over `T = String`, a generic function the program writes without interface bounds is instantiated at the call: a copy of it, and of each lambda it makes, over the call's types, so every value passes in its own form and nothing is rebuilt or copied (X-1323). A generic class's callable field or method keeps the adapter, whose copy of text is refused where `noalloc` holds: in a `noalloc` function, or through a function type that promises `noalloc`, where every call may sit (X-1323) | `Fn`/`FnMut`/`FnOnce`, argument modes | the instantiation |
| element read where it is lent: passed to a read parameter (`f(xs[i])`), called (`fs[i](x)`), or only read (a field of it, a call on it, the base of another index, a `for` over it, a `match` on it, an operand of display or comparison; D-2546) | a loan of the element's place, checked as the index read is; a trivial element is copied, as any read of one is (X-1323) | loan validity | the index proof |
| element changed where it is: the receiver of an `editable self` method (`us[i].fill(6)`) | the element's place through the list's own exclusive loan (`&mut us[Slot(i)]`), checked as the index read is, never a copy (D-2548) | loan validity | the index proof; a root that can change (7.5) |
| function type lent to a function (`fn(fn(T) Int) Int`) | `&dyn Fn…`, `&mut dyn FnMut…` for a `fn mut` or an editable loan: a loan of the closure, not a box (X-1254) | callable kind and argument modes | |
| `let mut` binding given a named function and later a closure that captures | inline choice of the functions it is given, one variant per giving statement, called through a `match` (X-1255) | callable kind and argument modes | only the held function is created and destroyed |
| `try func` | `Result<T, Failure>` | | linearity (no `Drop` of a live `Failure` is ever emitted; a `#[must_use]` plus an aborting `Drop` is the trusted backstop) |
| `catch` | `match` | | recover/return semantics |
| `T?` | `Option<T>` | | no implicit absence/failure equivalence |
| `match` | `match` | exhaustiveness (both) | ownership of bindings |
| `async func` | `async fn` state machine | | linear futures, cancellation at `await` |
| `scope` | generated join set polled by the parent future | | cancellation and join on exit |
| `launchParallel` | pooled work (12.5): a `Send + 'static` closure that makes the future on a CPU worker pool thread from the arguments it owns, which hold no `Shared`, `Weak` or `Mutex` handle, run a segment at a time; other parallel work: a `'static` future on the scheduler's thread, labelled by its executor, with the warning `E-INT-004` (X-1451; D-1810) | `Send`, `'static` | `Shareable`; which work is pooled (12.5) |
| `launchBlocking` | owned work that may cross threads and holds no `Shared`, `Weak` or `Mutex` handle: a `Send + 'static` closure that makes the work's future on a pool thread, run a segment at a time, from its turn when it captures a failure or a value with a `cleanup` (12.5); other work: a future on the scheduler's thread, with the warning `E-INT-004` (X-1451; D-1809) | `Send`, `'static` | `Shareable`; which work is pooled (12.5) |
| `defer` | body inlined at every exit path (not `Drop`); in a test build, a call made while a deferred block is registered also runs the open blocks when the case unwinds through it, then goes on unwinding (X-1256) | borrow validity of each inlined copy | places initialised at every exit |
| `cleanup` | `impl Drop` calling the method | drop order | effects contributed |
| `noalloc` | no representation | | pattern whitelist (C.3) |
| `pure`, effects | no representation | | summaries |
| `capture`/`record` | explicit frame struct writes and record calls | | definite assignment |
| capability | zero-sized or handle-carrying struct with private constructor | | `io` requires capability |

Generated application crates carry `#![forbid(unsafe_code)]`. Runtime and adapter crates are audited separately.

### C.2 Unsupported shapes

Rejected before lowering, with the listed alternative. A shape that only the lowering can identify is rejected with `E-OWN-090`. A shape that an earlier rule already excludes keeps that rule's more specific code (X-126). No shape is ever lowered with `unsafe` or lifetime erasure.

| Shape | Rejected with | Alternative |
|---|---|---|
| a loan returned `from` two parameters | `E-SYN-000`: a loan type names one origin (7.6) | return an owned value or split |
| a class that stores a loan (a lifetime parameter, or a field of a loan or loan-carrying type) | `E-OWN-053`: stored loans are not in v1 (7.7, X-137) | own, copy, hold a `Shared`, or pass per call |
| a loan stored in a collection, `Shared` or `Mutex` | `E-OWN-053` (7.7, X-605) | own the value |
| a `fn mut` closure escaping into a `Shared` | `E-OWN-090` | `Mutex` around the state and a `fn` closure |
| a future holding a loan launched on a parallel pool | `E-ASY-003`: only `Shareable` environments without loans cross a pool launch (12.7) | pass owned data |
| a self-referential class | `E-OWN-053`: no field stores a loan, of its own storage or of anything else (7.7, X-137) | indices or `Shared` + `Weak` |
| a partial move | `E-OWN-040`: no partial moves (7.2) | move the whole or restructure |

The native lowering refuses, with `E-INT-001` naming the function and the shape, a few shapes the checkers
accept and the interpreter and the VM run. Each is a known limitation with its workaround, and none is lowered by
an allocation the checkers do not charge or a copy no source `copy` asks for (X-1156, for review). No known shape
reaches rustc: a shape that gave `E-INT-002` is either built or listed here, and a release ships with no known
`E-INT-002` (X-1428):

| Shape | Workaround |
|---|---|
| a closure in an enum's payload, or in an optional, a tuple or a record that a class field holds (D-1608); a declaration of that shape that no reachable code uses is not lowered, and builds | hold the closure in a class field of its own |
| a tuple that holds a loan, passed where the parameter is a tuple of values (D-1596) | pass the tuple's elements as separate arguments |
| a tuple that holds a loan in an optional (`(xs.get(0), 1)`, `(alias own, 1)`), or a record that holds a loan (`{ item: xs.get(0), n: 1 }`), passed to a function, a function value or a `dynamic` method whose parameter (optional or not) is a tuple or a record with a value where the loan is, not a type parameter (D-360) | keep the loan in its own binding and pass it in a parameter of its own |
| a closure inside a collection or a cell of the standard library in a class field, an enum payload or a newtype's representation (`fs: List[fn(Int) Int]`, `Map[K, fn() T]`, `Shared[fn() T]`, a `List` of classes that hold a closure or of a generic class made over one); a declaration that no reachable code uses builds (D-2305) | declare the element `dynamic fn` (`fs: List[dynamic fn(Int) Int]`), as 8.4 asks where the functions differ, or make the held class's closure field `dynamic fn` |
| a generic function whose bound is a codec interface (`where T implements Codec`, `Encodable`, `Decodable`, or an interface that requires one; D-2301) | encode or decode the value where its type is known (`Holder[Int].toText()`) and pass the text or the bytes to the generic function |
| a function that returns an exclusive loan of a trivial class (or an optional one), or of a number or a Boolean from an `if` or a `match` expression (D-2379) | declare the class without `trivial`; write `return editable …` in each branch of an `if` or a `match` statement |
| a function that takes a `Scope` as a parameter (alone, or in an optional, a tuple or a record), or a synchronous function that abandons a `Task` or stores one in a collection (D-2582) | launch, keep and abandon the tasks in the async function that declares the scope |
| a task whose result is, or holds, a future that an async call made from a loan of a value of the launching function, in the launch or through a local moved into it (`tasks.launch(carry(w.hold(r)))`; D-1582) | await the future inside the task (`return await f`) instead of returning it unpolled |
| a class, an enum or a newtype named `Database`, `Db` or `Tx` in a program that has a value of `fortis.data`'s type of that name (`Sqlite.open` and `Postgres.open` give a `Database`, `connect` a `Db`, `transaction` a `Tx`; D-2356) | give the type another name |
| pool work that calls a function value it cannot follow, when one reaching `checkpoint()` may be it (12.4; D-1611, D-1851) | capture the closure itself in the launched work, or pass it as a parameter |
| a function value nested in another type (`List[fn(T) T]`) passed to or returned from a generic class's method, or a generic function with interface bounds, at a type whose form differs from the declaration's (`Int`, `String`; X-1323, D-2100) | pass the function itself as a parameter, or declare the container over the concrete function type |
| a generic class's callable field or method result made over `T = String`, called as `fn(String)` where `noalloc` holds (X-1323, D-2101) | declare the field or method over `String` itself, or call the value outside `noalloc` |
| a `Map` or a `Set` whose key hashes a map or a set (`Map[FixedMap[Int, Int, 2], Int]`, `Set[Map[Int, Int]]`, a key class with a map field), or a map given to a type parameter bounded by `Hashable`: no backend hashes a map, and the interpreter and the VM stop with a dynamic check where one is hashed (D-1654) | key the outer map by a value that identifies the entry, such as an `Int` or a `String` |
| a call through the type of an associated function (one without `self`) of a class whose field holds a closure of a plain function type (`Rx[Int].make(…)` with `build: pure fn(StringView) C`; D-2650) | make the value with its constructor where the closure is made, or declare the field `dynamic` (`build: dynamic pure fn(StringView) C`) |
| different functions, one of them a closure that captures, in one collection that no local binding of a declared `fn` element type holds: a list literal returned, passed or nested as it is (`return [f, g]`), or a collection whose elements hold the functions in a tuple, a record or an optional (`ps.push(("inc", f))`; D-2573) | bind the list to a local first (`let fs: List[fn(Int) Int] = [f, g]`), or declare the function's element or part `dynamic fn` |
| a tuple that holds a `StringView` given by a view (`let r = (1, s)` with `s: StringView`; D-3053) | keep the view in a binding of its own, or hold owned text in the tuple (`(1, String.from(s))`) |
| a `StringView`'s `slice` bound to a local and returned as a loan of the text it views (`let h = v.slice(0, 1) or fail`, then `return h`), or a view given by both branches of an `if` and bound to a local (`let x: StringView = if c { give a.trim() } else { give a.trimStart() }`, then `return x`; D-3071) | slice the `String` itself (`text.slice(0, 1) or fail`), or return the slice as it is made (`return v.slice(0, 1) or fail`); for the `if`, declare `let mut x: StringView = ""` and assign it in each branch, or return the view in each branch |
| `alias place ?? fallback` where the place holds an optional of its own and the result is a value of its own (`let k = alias r.code ?? "-"` with `r` a local; D-3151) | write `copy r.code ?? "-"` for a value of its own, or use the `??` where it is read (`"${r.code ?? "-"}"`) |
| a `let mut` view returned as a loan of one parameter that a statement also gives a view of another parameter, on a path that returns something else (`outer = b.trim()`, then `return a.trim()`, with `return outer` after; D-3170) | give the binding only views of the result's origin, and return the other parameter's view where it is taken, or keep it in a binding of its own |

### C.3 Allocation pattern whitelist

The whitelist is applied to the representation selected by the current target plan (X-812). A
bounded source type alone does not prove that representation inline. The current native plan
uses heap storage for `Array.filled`, decimal parsing and arithmetic, decimal comparison,
and failure payload fields, including bounded fields. These operations therefore carry
`alloc` until that target supplies an allocation-free lowering. A trusted intrinsic includes
allocation on a failure path as well as on success. The same target charges are used by both
checkers and by the development backends; their interpreter machinery is not a source-level
allocation. Read operations on an atomic carry `nondet`, including a read-modify-write's returned
value. The audit data and probes check these charges against the selected runtime, rather than
assuming that a `pure` intrinsic is allocation-free. Fixed collections use inline optional slots; their capacity and index failure paths also use inline storage (X-1177).

A lowering is allocation-free if every operation in it is one of: arithmetic and comparison; field and array access; construction of trivial or inline types (`Array`, `FixedList`, `FixedMap`, bounded `Failure`), and of any class or record from values that are trivial, moved, freshly constructed, returned by a call, or retained (`retain()`, `downgrade()`), since a class's own storage is inline and a heap value's allocation is counted where that value is created (X-137); read and exclusive loans; calls to synchronous functions whose summary lacks `alloc`; construction of a statically dispatched async future in its inline state, with argument effects charged separately and body effects charged when polled (X-764); `match`; `defer` lowering; cooperative `launch` of a future whose state fits the scope's inline storage declared by the runtime host; `capture` into a frame of statically bounded size. Everything else is `alloc`: `List`/`String`/`Map` growth (an empty one, `default()`, is none: it allocates nothing until its first element), `Shared.create` and `Mutex.create` (each makes the `Rc`-shared cell C.2 describes; D-3010), `dynamic` creation, `copy` of heap-owning types, boxed futures from `dynamic` async calls, extended failure payloads, `launchParallel`/`launchBlocking`, a function value returned by a lambda (boxed, C.1), and a cooperative `launch` beyond the host's inline storage. The v1 runtime host declares no inline task storage, so in v1 every cooperative `launch` is `alloc` (X-125); `join(a, b)`, which polls both futures inside the parent, is not.

## Appendix D. Rule index and old requirement IDs

| Old ID (FSPEC-0.1) | New rule |
|---|---|
| SYN-001 | LANG-05-05, LANG-08-01 |
| SYN-002 | LANG-03-03 (case rule replaces symbol-category disambiguation) |
| SYN-003 | PROG-CMP (formatter), see Delivery Programme |
| SYN-004 | LANG-05-07 |
| SYN-005, SYN-006 | PROG-DIA / PROG-CMP, see Delivery Programme |
| TYP-001 | LANG-06-01 |
| TYP-002 | LANG-06-03 |
| TYP-003 | LANG-06-04 |
| TYP-004 | LANG-06-02 |
| TYP-005 | PROG-TST (library metadata), see Delivery Programme |
| TYP-006 | LANG-06-08 |
| OWN-001 | LANG-07-01 |
| OWN-002 | LANG-07-02 |
| OWN-003 | LANG-07-03 |
| OWN-004 | LANG-07-04 |
| OWN-005 | LANG-07-06 |
| OWN-006 | LANG-07-08 |
| FUN-001, FUN-002 | LANG-08-02 |
| OO-001 | LANG-09-01, LANG-09-04 |
| GEN-001 | LANG-06-10 and PROG-CMP (bounded solving) |
| MOD-001 | LANG-04-02 |
| DOC-001 | PROG-TST, see Delivery Programme |
| ERR-001 | LANG-10-01 |
| ERR-002 | LANG-10-02 |
| ERR-003, ERR-004 | LANG-10-03 |
| ERR-005 | LANG-10-04 |
| ERR-006 | LANG-09-05 |
| ERR-007 | PLAT Telemetry / Runtime host (disposition policy) |
| EFF-001 | LANG-11-01 |
| EFF-002 | LANG-11-02 |
| EFF-003 | removed with `nostate` |
| EFF-004 | LANG-11-03 |
| EFF-005 | LANG-11-04 |
| EFF-006 | LANG-11-06 |
| RES-001 | LANG-05-02, LANG-07-07 |
| RES-002 | LANG-12-02 |
| ASY-001, ASY-003 | LANG-12-03 |
| ASY-002 | LANG-12-05 |
| ASY-004 | LANG-12-04 |
| ASY-005 | PLAT Runtime host |
| OBS-001 | LANG-13-01 |
| OBS-002 | LANG-13-02 |
| OBS-003, OBS-004, OBS-005 | PLAT Telemetry |
| OBS-006 | LANG-13-03 |

## Appendix E. Glossary

The terms that name the parts of Fortis and its distribution (PROG-PRD-38, X-150). A term defined by a section of this document is defined there; this table says which, and adds the terms that the rest of the specification uses for what surrounds the language.

| Term | Meaning |
|---|---|
| binding | Two senses, always distinguished by context. A **name binding** is a name introduced by `let`, `let mut`, a parameter, a pattern or a capture (5.1, 7.2). An **embedding binding** is the versioned package through which another language (SQL, HTML, a pattern) gains fenced blocks in Fortis: a run-time library and a verifier (Programme PROG-PRD-30). |
| coercion | A function marked `coercion` that a parameter names with `coerced by`; it turns each argument into the value the function's body sees (8.5). The parameter's **accepted type** is the coercion's parameter type, what callers pass; its **body type** is the type written at the parameter, what the body sees. A **coerced parameter** is one that names a coercion. |
| build mode | How a program is built and run: `dev` (the development VM), `native-dev` and `release` (Programme 5.4). What other toolchains call build profiles. Integer behaviour never depends on the build mode (6.4). |
| declaration head (head) | A reserved keyword that introduces a declaration whose body is validated by a schema and elaborated into ordinary core declarations before type checking, such as `application` or `component` (16). Every head is reserved by the core; `observation` is the core's own (13), `explore` belongs to developer tooling (Programme 9.1), and the others are defined by kits (16). |
| kit | A named, versioned bundle of packages that ships with the distribution and extends Fortis only through libraries, aspects (11.8), declaration heads (16), embedding bindings and verifiers: the HTTP kit, the Data kit, the Web UI kit. A kit never changes the meaning of core code (Programme PROG-FND-07, PROG-PRD-38). The kits and their packages are defined by the Platform Specification. |
| lint level | How strictly the toolchain reports lints: the baseline level and the strict level (4.3, 8.2, 11.3). A lint never changes typing. |
| module | One source file under `src/` or the test-only `tests/`; its path is its identity (4.2). |
| named group | A part of a `regex` block's pattern written `(?<name>…)`, whose text a match captures as the field `name` of the block's `C` (16.2). |
| package | The unit of distribution, versioning and visibility: a directory with `project.yaml` and `src/`, and optionally a lockfile (4.1). Packages are nominal: two versions of one package are two packages (4.1). |
| raw block | A `sqlite` block expected as `RawQuery[R]` or `RawChange`: checked only as one statement's text, with its holes still bound parameters, and run only with the `RawSql` capability (16.3). |
| toolchain component | A tool distributed with the toolchain that is neither the language nor a kit and adds nothing to a program: the daemon, the language server and the SDK generators (Programme PROG-PRD-38). |
| verifier | A package that can only make the check stricter: it reads the checked program and returns records, never code, is pure, deterministic and bounded, and holds no capability (Programme PROG-PRD-36). |
