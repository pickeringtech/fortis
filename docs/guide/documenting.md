# Document a package

<!-- covers: LR 3.7 -->
*Human mode. Agent mode: [Working at scale, by rule](../agent/scale.md#document-a-package). Source of truth: LR 3.7,
LR 11.3 and LR 14.*

A package's documentation is written where its code is: the `//` lines above each declaration, and the `examples`
blocks after it. `fortis doc` turns them into reference pages that look like these ones, and into one dense file for
an agent. While it builds them, it checks the documentation against the code: a name in backticks that names nothing,
a failure the function cannot have, and a block of Fortis that does not parse are reported, so a comment cannot go
stale unnoticed. Every function and type also gets a *summary card*, the facts its head does not show: the authority
it takes, its effects, the failures that can leave it, and its cost.

`fortis doc` reads the documentation and writes pages; it never changes what a checker accepts or what a program
does (LR 3.7, LR 11.3). These pages use a small package, `shelf`:

```yaml
# file: shelf/project.yaml
schema: fortis.project/v1
name: shelf
version: 1.0.0
exports: [prices]
dependencies:
  fortis: "1.0"
```

```fortis
// accept
// file: shelf/src/prices.ft
import fortis.host { Console }

// A price below zero, which no item has.
export error NegativePrice {
  code: "shelf.negative_price"
}

// The cost of `count` items at `pence` each, in pence. Fails `NegativePrice` when `pence` is below zero.
export pure try func costOf(pence: Int<-100000..100000>, count: Int<0..1000>) Int {
  if pence < 0 {
    fail NegativePrice()
  }
  return pence * count
}
examples {
  test "three at 120 pence" {
    expect costOf(120, 3) == 360
  }
  test "a price below zero" {
    expect costOf(-1, 3) fails NegativePrice
  }
}

// Prints the cost of `count` items at `pence` each, through `console`.
export try func printCost(console: Console, pence: Int<-100000..100000>, count: Int<0..1000>) {
  let cost = costOf(pence, count) or fail
  console.print("${cost} pence")
}
```

## Run it

```console
$ fortis doc shelf
fortis doc: 2 pages and agent.md for shelf, 0 warnings; open shelf/build/doc/index.html
```

`fortis doc` checks the package first, once, and writes nothing if the check fails: it prints the records as
`fortis check` would, and its exit status is 1. Otherwise it writes `shelf/build/doc/` (or the folder `--out` names),
replacing what was there, and its status is 0, whatever it found in the comments:

- `index.html`, the package: its name, version and edition, its `README.md` if it has one, its modules with the
  first sentence of each one's documentation, its errors with their codes, and every authority its entries take;
- one page per module, named by its module path (`shelf.prices.html`): the module's documentation, then its types,
  functions, constants, and aspects and contracts, each in the order the source has them. The module in
  `src/errors.ft`, where a package keeps the errors it exports, is the package's *Errors* page;
- `agent.md`, the same facts for an agent, one table per module;
- `model.jsonl`, every fact the pages are made from, which `fortis doc --model` prints instead of writing pages;
- the search index and the stylesheets, so the pages work from a folder, with no server and no network.

A library documents its API: the exported declarations of the modules its `exports:` lists, with the members a user
can name. An application has no API, so it documents the exported declarations of every module. `--private` adds
everything else (LR 3.7, LR 4.4).

## What documentation is

The documentation of a declaration is the run of `//` lines directly above it, with no blank line between. The run may
stand above the declaration's aspects. A blank line ends it; a `//` line with nothing after it does not, and starts a
new paragraph. A module's documentation is the run that begins on its first line and is followed by a blank line, an
`import` or the end of the file. An example's marker line (`// accept`) and a tracing line (`implements CHK-01`) are
not part of the text (LR 3.7).

The text is Markdown, as these pages are: paragraphs, `-` lists, `*emphasis*`, links, code spans and fenced blocks.
A heading, a table or HTML in a comment is shown as you typed it. The first sentence is the *summary*, which the
module's page and the agent's file show beside the name.

## Names in backticks

A code span whose text is a name, or names joined by dots, is a *reference*: `` `costOf` ``, `` `Stock.add` ``,
`` `self.count` ``. `fortis doc` looks it up as the checker would look up the same name written in the declaration:
first the function's parameters and `self`, then its type's members, then the module and what it imports
(LR 3.7). A reference that resolves becomes a link to its entry; a parameter is shown in a parameter's colour. In
`costOf`'s comment above, `count` and `pence` are its parameters and `NegativePrice` is the error it links to.

A span that is not a name, such as `` `-1,234.50` `` or `` `--out` ``, is code text and is never judged. A span that
plainly means a name, because it starts with a capital letter or goes through a type or a parameter, and that names
nothing is reported as [`E-DOC-001`](errors-tools.md#e-doc-001-a-name-in-the-documentation-names-nothing-lr-37). That is
what a rename leaves behind: change `Stock.parse` to `Stock.from` and every comment that still says `` `Stock.parse` ``
is found. With `--lint-level strict`, a lone lower-case word in backticks that names nothing in a function's comment
is reported too, as [`E-DOC-004`](errors-tools.md#e-doc-004-a-word-in-backticks-names-nothing-lr-37), because a
renamed parameter looks like that (LR 3.7).

## Failures

A function's card already lists the failures that can leave it, so a comment never has to. When it does, in the form
the standard library uses, a code span after the word `fails` is a *failure claim*, and it is checked:
`` Fails `NegativePrice` when `pence` is below zero ``. A claim on a function that is not `try`, or one naming an error
that the function's failure set does not hold when that set is closed, is
[`E-DOC-002`](errors-tools.md#e-doc-002-the-documentation-claims-a-failure-the-function-cannot-have-lr-37)
(LR 3.7, LR 8.1).

## Examples

An example that must stay true is an `examples` block after the declaration (LR 14): it is checked with the module,
and `fortis test` runs it on every backend. `fortis doc` shows each one under its declaration, with its title, so the
page's examples are the ones the tests ran. Write `expect costOf(120, 3) == 360` there rather than "360 for three at
120" in the comment.

A fenced block inside a comment is shown as written and never run. Use one for text that is not Fortis, such as a
file format, tagged `text`. A block tagged `fortis` must parse, as a module or as statements; one that does not is
[`E-DOC-003`](errors-tools.md#e-doc-003-a-fortis-block-in-the-documentation-does-not-parse-lr-37), whose correction
tags it `text` (LR 3.7).

## The summary card

Every function, method and type has a card. For `costOf` above it says:

| Row | `costOf` |
|---|---|
| Authority | none |
| Effects | pure |
| Fails | `NegativePrice`; callers in other modules see it open: write `fails NegativePrice` to promise it |
| Cost | none |
| Examples | “three at 120 pence”, “a price below zero” |

and for `printCost`: authority `Console (console)`, effects `io`, and the failures of `costOf`, which it passes on.
The rows come from the checker's own facts, the ones `fortis diff` compares between two versions, so a card and a
review never disagree (LR 11.3). *Authority* is what the function takes and uses (LR 11.6). *Effects* are the claims
its head writes and what it does: `io`, `mutate`, `nondet`. *Fails* is the set the checker inferred, marked open when
other failures can leave it too. *Cost* says whether it allocates, blocks the thread or suspends, and adds a
complexity the comment states, such as `O(n log n)`, labelled "stated": the checker does not prove it. A type's card
says which authorities it holds, whether destroying it runs a cleanup, and, for an error, its code.
`fortis view --card costOf shelf` prints one card in a terminal.

## For agents

`agent.md` has one row per entry: its head, then its card's rows, then the whole comment on one line with the titles of
its examples:

```markdown
| Declaration | Authority | Effects | Fails | Cost | Contract |
|---|---|---|---|---|---|
| `export pure try func costOf(pence: Int<-100000..100000>, count: Int<0..1000>) Int` | none | pure | NegativePrice | none | The cost of `count` items at `pence` each, in pence. Fails `NegativePrice` when `pence` is below zero. Examples: “three at 120 pence”, “a price below zero”. |
```

The [agent mode](../agent/scale.md#document-a-package) states the rules, and
[its records](../agent/records.md#documentation-records) the model's fields.

*Read more:* [Lexical structure](03-lexical.md) for comments, [Tests](14-tests.md) for `examples` blocks, LR 3.7 and
LR 11.3.
