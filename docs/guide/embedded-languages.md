# Embedded languages

<!-- covers: LR 16 -->
*Human mode. Agent mode: [Embedded languages](../agent/embedded-languages.md). Source of truth: LR 3.8, LR 16.1, LR 16.2 and LR 16.3.*

Fenced blocks put another language in Fortis code, checked with the module. Three bindings are installed: `html`
from `fortis.web.ssr` (v0.4), `regex` from `fortis.regex` (v1.1) and `sqlite` from `fortis.data.sqlite` (v1.1).
Importing the module, in any form, installs its tag. File-backed blocks and other bindings are later work. The
`view` and `component` heads remain reserved.

## Writing HTML (LR 3.8, LR 16.1)

A block starts with three or more backticks followed by `html`. An inline block has a separating space and
closes on the same line. A multi-line block starts on the following line; the closing fence sets the exact
spaces and tabs removed from each content line. Lengthen the fence when the text needs its current run of
backticks. Formatting keeps the text's value.

````fortis
// accept
import fortis.web.ssr { Html, Flow }

pure func greeting(name: String) Html[Flow] {
  return ```html <p>Hello, ${name}</p>```
}

func main() {
  let message = greeting("<friend>")
}
````

A hole, `${expression}`, supplies a typed value. In text, strings and scalars are escaped so their characters
remain text. In an attribute they are escaped for a double-quoted value. URL attributes require `SafeUrl`.
A hole cannot supply a tag name, an attribute name, a comment, executable script or CSS, or an event handler.
Each expression is evaluated once, left to right; resolve a fallible call before placing its result in a hole.

The result is `Html[C]`. Use `Phrasing` for text and inline elements, `Flow` for ordinary page content,
`Items` for list items and `Rows` for table rows. A fragment holding a form is `Body`. A form can contain
`Flow` fragments but cannot contain a `Body` fragment, so inserting a fragment cannot nest forms.
The checker also rejects malformed trees such as a `div` inside a paragraph or a row outside a table section.

A block that needs literal `${…}` text uses `html$$` after the opening fence. Its Fortis holes then start
with `$${`; the single-dollar form is ordinary text. More dollar signs extend this rule in the same way.

## Matching text (LR 16.2)

A `regex` block is a regular expression, checked when the module is checked: a malformed or unsupported pattern is
an error at the character that is wrong. Its value is a `Regex[C]`, and matching never backtracks, so its time is
linear in the text and no input can make a pattern hang. `matches` asks whether the whole text matches:

````fortis
// accept
import fortis.regex { Regex }

// One to ten capital letters, such as GBP.
export pure func isCommodityCode(text: StringView) Bool => ```regex [A-Z]{1,10}```.matches(text)

test "a commodity code" {
  expect isCommodityCode("GBP")
  expect !isCommodityCode("gbp")
}
````

A named group, `(?<name>…)`, becomes a field. With no expected type the groups are an anonymous record; with a
`Regex[K]` expected they fill the class `K`, whose fields are exactly the group names. A field is a `String`, or a
`String?` when the group can be left out of a match (under `?` or `*`, or in one side of `|`). A group of one to 18
digits, such as `\d{4}` or `[01]\d`, may fill an integer field with the number it spells, when the field's type
admits every such number: `\d{4}` fits `Int` or `Int<0..9999>`, not `Int<1..12>`. `groups` gives the fields of a
whole-text match, or `null`; a misspelt group or field is an error when the module is checked:

````fortis
// accept
import fortis.regex { Regex }

export class Version {
  export major: Int
  export minor: Int
  export patch: Int
  export pre: String?
}

export pure func versionOf(text: StringView) Version? {
  let semver: Regex[Version] = ```regex (?<major>\d{1,9})\.(?<minor>\d{1,9})\.(?<patch>\d{1,9})(-(?<pre>[0-9A-Za-z.-]+))?```
  return semver.groups(text)
}

test "a version" {
  let v = versionOf("1.4.2-rc.1")
  expect v != null
  expect versionOf("1.4") == null
}
````

`find` gives the first match and `findAll` every match, left to right, each a `Found[C]` with its scalar offsets
`start` and `end`, its `text` and its `groups`. `split` gives the text between matches and `replace` puts its text
in place of each, literally:

````fortis
// accept
import fortis.regex { Regex }

// The #tags of a description: a `#` at the start or after whitespace, then a name.
export pure func tagsOf(text: StringView) List[String] {
  let tag = ```regex (^|\s)#(?<name>[a-z][a-z0-9-]*)```
  return tag.findAll(text).map(fn(found) => copy found.groups.name)
}

test "two tags" {
  expect tagsOf("#travel lunch a#b #food").count() == 2
}
````

A hole holds a value whose display text is matched literally, as one atom: `${prefix}-\d+` matches the prefix
itself, dots and brackets included, and `${word}+` repeats the whole word. A hole cannot stand in a class or under a
counted repetition such as `{3}`. A hole's text is part of the pattern, so the matching time grows with it too:
bound a value that comes from a user, as `String<scalars: 1..100>` does.

````fortis
// accept
import fortis.regex { Regex }

// An order reference: the configured prefix, a dash and digits (ORD-1042).
export pure func isReference(text: StringView, prefix: StringView) Bool => ```regex ${prefix}-\d+```.matches(text)

test "a reference" {
  expect isReference("ORD-1042", "ORD")
  expect !isReference("ORDX1042", "ORD")
}
````

The dialect is a linear-time one. `\d`, `\w` and `\b` are ASCII; `\s` is the whitespace that `trim`, `split` and
`Text.words` use (LR 6.6). The flags `i`, `m` and `s` are written once, as `(?ims)`, at the pattern's start, and `i`
folds ASCII letters only. There are no backreferences, lookaround, atomic groups or Unicode properties: each is an
error that names it. A plain `(…)` groups without capturing. Where the text methods already say it, prefer them:
`line.split(",")` and `Text.words(text)` are as short as a pattern and need no import.

## Writing SQL (LR 16.3)

Importing `fortis.data.sqlite` installs the `sqlite` binding. A block holds one SQLite statement, and the checker
reads it against the `model` declarations the module declares or imports: a misspelt table or column, a value of the
wrong type, a nullable column read into a field that is not optional, or a column outside `GROUP BY` is a record
inside the block, at the offending character.

````fortis
// accept
import fortis.data { Db, Query }
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem }

export type AccountId = Int<1..>
export type OrderId = Int<1..>

export model Order {
  table: "orders"
  key id: OrderId
  owner: AccountId
  quantity: Int<1..20>
}

export try func latestOrders(db: Db, who: AccountId, count: Int<0..>) List[Order] {
  let latest: Query[Order] = ```sqlite
  SELECT * FROM orders WHERE owner = ${who} ORDER BY id DESC LIMIT ${count}
  ```
  return latest.all(db) or fail
}

test "the latest orders come newest first" (files: FileSystem) {
  let database = Sqlite.open(files, "orders.db")
  let mut db = database.connect()
  Order.createTable(editable db)
  discard Order.create(editable db, owner: AccountId(7), quantity: 2)
  discard Order.create(editable db, owner: AccountId(7), quantity: 5)
  discard Order.create(editable db, owner: AccountId(8), quantity: 1)
  let latest = latestOrders(db, AccountId(7), 1)
  expect latest.count() == 1
  for order in latest {
    expect order.quantity == 5
  }
}
````

Every hole is a bound parameter, never text, so no value can change the statement. The checker types each hole by
where it stands: compared with the `owner` column, `who` must be an `AccountId`; as the `LIMIT`, `count` must be
proved non-negative. A hole with no typed context, such as a bare result column, is refused; give it one, or `CAST`
it.

The block's type follows the statement. A `SELECT` is a `Query[R]`, and its row type comes from the binding's
annotation: a model, a class that derives `Codec`, or one column's type (`Query[Int<0..>]` for a count). Each result
column's label (its `AS` name, or the column's own) names a field. An `INSERT`, `UPDATE` or `DELETE` is a `Change`,
whose `run` gives the number of rows changed; with `RETURNING` it is a `ChangeReturning[R]`. Run a query with
`all(db)` or `first(db)`, and a change with `run(editable db)`; each also runs on a transaction.

The binding takes the statements most code needs: joins, grouping and `HAVING`, sorting, paging, `LIKE`, `IN`,
`BETWEEN`, `IS NULL`, `CASE`, `CAST`, `COALESCE`, the aggregates and a few text functions. Anything else (a subquery,
`WITH`, `UNION`, `ON CONFLICT`, another function) is refused, and the record points to a raw block: the same block
expected as `RawQuery[R]` or `RawChange`. A raw block is checked only as one statement's text, its holes stay
parameters, and running it takes the `RawSql` capability beside the connection, so a contract that excludes `RawSql`
excludes raw SQL.

## Strings and later bindings

Ordinary Fortis string interpolation still performs no HTML or SQL escaping (LR 3.6). Use an `html` block
for a page; do not build HTML by concatenating untrusted strings. `Html` has private storage and no public
constructor from a string.

The lexer also recognises the raw template regions described in LR 16. Their owning `view` and `component`
heads are not installed in v0.4. It checks holes within their fixed brace-counted extent; recognising a region
and its holes does not make those declarations executable.
