# Embedded languages (LR 3.8, LR 16.1, LR 16.2, LR 16.3)

<!-- covers: LR 16 -->
*Agent mode. Human mode: [Embedded languages](../guide/embedded-languages.md). Source of truth: LR 3.8, LR 16.1, LR 16.2 and LR 16.3.*

Installed bindings: `html` (`fortis.web.ssr`, v0.4), `regex` (`fortis.regex`, v1.1) and `sqlite` (`fortis.data.sqlite`, v1.1). File-backed blocks, public
bindings, `view` and `component` remain later work.

| Fact | Source |
|---|---|
| Import `fortis.web.ssr` to use the `html` tag. The tag names a binding, not a function or string. | LR 3.8 |
| A fence is three or more backticks; its close has exactly the same maximal length. Inline blocks need a separating space and close on their line. Multi-line blocks remove the closing fence's exact margin. | LR 3.8 |
| Holes contain one expression, run once left to right, take read loans and cannot be fallible or suspend. They contain no line end, comment or backtick fence. | LR 3.8 |
| A mark `$$` directly after the tag makes `$${…}` a hole and `${…}` text; longer marks follow the same rule. | LR 3.8 |
| `Html[Phrasing]` converts to `Html[Flow]`, then `Html[Body]`. `Items` fits a list; `Rows` fits a table section. A form requires `Body`, and accepts no `Body` fragment beneath it. | LR 16.1 |
| Text and ordinary attributes take escaped scalars, strings, optionals and lists. URL attributes take `SafeUrl`. A fitting fragment may enter text; a CSRF token calls its trusted markup member. | LR 16.1 |
| Holes cannot supply tag or attribute names, comments, script, style, event handlers or part of an unquoted value. | LR 16.1 |
| `Html` stores private markup. Neither a constructor call nor copied elaborated code grants access to it. | LR 16.1 |
| Importing a module in any form installs its tag. Generated code carries its binding's mark, which alone reaches the private members the module keeps for it; one binding's mark gives none of another's. | LR 3.8 |
| `regex`: a block is a `Regex[C]`, checked with the module and matched in time linear in the text. `matches`, `groups` (whole text), `find`, `findAll` (`Found[C]`: `start`, `end`, `text`, `groups`), `split`, `replace` (literal). | LR 16.2 |
| `regex` dialect: literals, escapes, `.`, `\d \w \s` and negations (`\d \w \b` ASCII, `\s` LR 6.6 whitespace), classes, `^ $ \A \z \b \B`, `( )` and `(?: )` (no capture), `(?<name> )`, `\|`, greedy and lazy repetition with bounds ≤ 1,000, flags `(?ims)` at the start only. No backreference, lookaround, atomic group, possessive, conditional or `\p{…}`. A line end is written `\n`. Compiled size ≤ 10,000 steps. | LR 16.2 |
| `regex` groups: `C` is `Void` with none; a record of the groups without an expected type; else the expected record or class of this module, fields exactly the group names. A field is `String`, or `String?` where the group can be left out (`?`, `*`, `{0,…}`, an alternative, or inside such a group); or an integer type (refined or not, `T?` where the group can be left out) for a group of 1 to 18 ASCII digits whose every number, 0 to 10^k − 1, the type admits (else `E-REF-001` at the group's name). | LR 16.2 |
| `regex` holes: a `Displayable` value's display text, matched literally as one atom (`${w}+` repeats all of it). Not in a class, after `\`, in a group's name or flags, or under `{n}`, `{n,}`, `{n,m}`. | LR 16.2 |

## Corrections (LR 3.8, LR 16.1)

| Code | Correction | LR |
|---|---|---|
| `E-SYN-010` | Add a lowercase tag or the closing fence. An inline close belongs on the opening line.  LR 3.8 |
| `E-SYN-011` | Prefix every non-blank content line with the closing fence's exact spaces and tabs.  LR 3.8 |
| `E-SYN-012` | Use a lowercase tag, no mark or at least two dollar signs, and one separating space before inline text.  LR 3.8 |
| `E-SYN-013` | Keep one expression on one line without comments or backtick runs. For literal `${…}`, lengthen the mark and intended openers.  LR 3.8 |
| `E-EMB-001` | Apply the record's correction, which imports the module that installs the tag (`fortis.web.ssr` for `html`, `fortis.regex` for `regex`, `fortis.data.sqlite` for `sqlite`).  LR 3.8 |
| `E-EMB-002` | `html`: close and nest tags explicitly, remove duplicate attributes and obey the parent's content model.  LR 16.1. `regex`: read the record's `construct`; escape the character, or for a backreference or lookaround match more and compare or test the group in code; write a line end as `\n`; name a group with a lowercase non-keyword identifier, once.  LR 16.2 |
| `E-EMB-003` | `html`: move the value into text or a permitted whole attribute value. Never weaken escaping.  LR 16.1. `regex`: move the hole out of the class or counted repetition; for one of several texts write an alternation of holes; repeat a value with `?`, `*` or `+`.  LR 16.2 |
| `E-EMB-004` | `html`: supply the expected scalar or fragment category; parse a dynamic URL as `SafeUrl` before the block; use `Body` for forms.  LR 16.1. `regex`: resolve a fallible hole before the block; give the field named in `field` the type `String`, or `String?` for a group that can be left out; add or remove fields to match the groups; expect a `Regex[…]`.  LR 16.2 |

## SQL blocks (LR 16.3)

| Fact | Source |
|---|---|
| Import `fortis.data.sqlite` to use the `sqlite` tag. `postgres` waits for the PostgreSQL adapter; `sql` is reserved. | LR 16.3 |
| A block holds one SELECT, INSERT, UPDATE or DELETE, checked against the models the module declares or imports. | LR 16.3 |
| A `SELECT` needs its row type from the expected type: `let rows: Query[Row] = …`. Writes are `Change`; with `RETURNING`, `ChangeReturning[R]`. | LR 16.3 |
| A row type is a model, a class that derives `Codec`, or one column type. Labels (`AS` name, or the column's storage name) match fields by name or storage name, ignoring ASCII case. | LR 16.3 |
| Holes are bound parameters typed by their context: compared with a column, they are of its family and not optional (use `IS` for optionals); in `VALUES` or `SET`, assignable to the column, refinement proved; `LIMIT` and `OFFSET` take `Int<0..>`. | LR 16.3 |
| A nullable column needs an optional field. `SUM`, `AVG`, `MIN` and `MAX` are nullable without `GROUP BY`; `/` and `%` are nullable unless the divisor excludes zero. | LR 16.3 |
| Run with `all(db)`, `first(db)` or `run(editable db)`; on a `Db` or a `Tx`. | Platform 5.1 |
| Outside the inventory (subquery, `WITH`, `UNION`, `ON CONFLICT`, other functions): a raw block, `RawQuery[R]` or `RawChange`, run with a `RawSql` argument. | LR 16.3 |

| Code | Correction (sqlite) | LR |
|---|---|---|
| `E-EMB-001` | Import `fortis.data.sqlite` (the record's correction does). | LR 3.8 |
| `E-EMB-002` | Rewrite within the inventory, or make the block raw (`RawQuery[R]`, `RawChange`) and pass `RawSql`; label a computed column with `AS`; group or aggregate a bare column; write `${value}` for a parameter. | LR 16.3 |
| `E-EMB-003` | Move the hole out of the string, comment or name; compare it with a column, or `CAST(${x} AS INTEGER)`. | LR 16.3 |
| `E-EMB-004` | Annotate the binding (`let rows: Query[Row] = …`); make the field optional; use `IS ${x}` for an optional hole; pass a value of the column's newtype or enum. | LR 16.3 |
| `E-NAM-001` | Use the column's storage name (`closed_on`), qualify a shared column (`o.id`), or import the model that declares the table. | LR 16.3 |
| `E-REF-001` | Narrow the value first (`n as Int<1..20> or fail`), or declare the field with the column's wider type. | LR 16.3 |

