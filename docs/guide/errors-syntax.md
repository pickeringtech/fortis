# Errors: syntax and embedded HTML

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: LR 3, LR 5.6, LR 16.1.*

The `E-SYN` codes mean that the text of a file is not Fortis yet, so the checker cannot say anything else about it.
Correct them first, and check again: other errors may be found behind them. The `E-EMB` codes are about the HTML in a
block, and can appear beside other errors. Nearly all come from a habit of another language. The chapters behind them
are [Lexical structure](03-lexical.md), [Statements and expressions](05-statements.md) and [Embedded
languages](embedded-languages.md) (LR 3, LR 5.6, LR 16.1). The other classes are in [the index of codes](errors.md).

## E-SYN-000: this is not a Fortis sentence (LR 3.2)

The parser reached a word or a sign that cannot come next. The record points at that place, and lists some of what could
have come instead. The mistake is there, or a little before: a missing closing brace is noticed only when something else
begins.

```fortis
// reject: E-SYN-000
/* a comment */                   // reject: E-SYN-000
func main() {
}
```

Fortis has one kind of comment, from `//` to the end of the line.

```fortis
// accept
// a comment
func main() {
}
```

These forms from other languages are the ones people meet most:

| You wrote | Write |
|---|---|
| `try save()` at a call | `save() or fail`: `try` belongs in a function's head |
| `let total = 0` outside any function | `const total: Int = 0`, or move it into a function |
| `not ready` | `!ready` |
| `cond ? a : b` | `if cond { give a } else { give b }` |
| `x++` | `x += 1` where the range of `x` is known, otherwise `x = x + 1 or fail` |

*Read more:* [Lines and statements](03-lexical.md#lines-and-statements), LR 3.2, LR 5.6. A keyword used as a name has a
code of its own, `E-SYN-002` (LR 3.4).

## E-SYN-001: there are no semicolons (LR 3.2)

A statement ends with its line. A `;` has no meaning in Fortis code, so it is refused rather than ignored, and everyone's
code looks the same.

```fortis
// reject: E-SYN-001
func main() {
  let a = 1; let b = 2            // reject: E-SYN-001
}
```

Put each statement on its own line. The correction in the record does this for you, and deletes a `;` at the end of a
line.

```fortis
// accept
func main() {
  let a = 1
  let b = 2
}
```

A statement may still run over several lines: after an operator, a comma or an open bracket, or where the next line starts
with `.`, `or`, `catch`, `??` or `else`.

*Read more:* [Lines and statements](03-lexical.md#lines-and-statements), LR 3.2.

## E-SYN-002: this name is a keyword (LR 3.4)

The word you chose for a variable, a parameter, a function or a type already has a meaning in the language.

```fortis
// reject: E-SYN-002
func main() {
  let match = 1                   // reject: E-SYN-002
}
```

Choose another word. Some keywords look like good names, and are easy to forget: `record`, `report`, `give`, `copy`,
`capture` and `from` among them.

```fortis
// accept
func main() {
  let matched = 1
}
```

A method may keep such a name, because it always follows a dot: `Celsius.from(21)`.

*Read more:* [Keywords](appendix-a-keywords.md), the whole list, and [Keywords in the language](03-lexical.md#keywords),
LR 3.4, LR A.

## E-SYN-004: mixed operators need brackets (LR 5.6)

There are three families of operators here: `&&` and `||`, then `??`, then the outcome operators (`or fail`, `or
recover`, `catch`). Two families may not be mixed in one expression without brackets: readers would have to remember a
table, and many would remember it wrongly. `&&` and `||` are one family and may be mixed, and `&&` binds tighter.

```fortis
// reject: E-SYN-004
pure func choose(a: Bool, b: Bool?, c: Bool) Bool {
  return a || b ?? c              // reject: E-SYN-004
}

func main() {
}
```

Say which comes first.

```fortis
// accept
pure func choose(a: Bool, b: Bool?, c: Bool) Bool {
  return a || (b ?? c)
}

test "the brackets decide" {
  expect choose(false, null, true)
  expect !choose(false, false, true)
}
```

*Read more:* [Operators](05-statements.md#operators), LR 5.6.

## E-SYN-010: a fenced block has no tag, or no end (LR 3.8)

Three backticks begin a block of another language inside Fortis, and a tag says which language: `html`. A block without a
tag, or one that is never closed, is refused. A block that has text on its first line must also end on that line.

````fortis
// reject: E-SYN-010
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] {
  return ```html <p>Hello</p>     // reject: E-SYN-010
}
````

Close it with the same number of backticks that opened it.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] {
  return ```html <p>Hello</p>```
}

test "a closed block is a value" {
  discard hello()
}
````

*Read more:* [Writing HTML](embedded-languages.md#writing-html-lr-38-lr-161), LR 3.8.

## E-SYN-011: a line of a block is not indented far enough (LR 3.8)

In a block of several lines, the spaces before the closing fence are the margin. They are removed from every line, so that
the block can be indented with the code around it. This line has less than the margin, so there is nothing to remove.

````fortis
// reject: E-SYN-011
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] {
  return ```html
 <p>Hello</p>                     // reject: E-SYN-011
  ```
}
````

Indent each line at least as far as the closing fence, with the same spaces or tabs.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] {
  return ```html
  <p>Hello</p>
  ```
}

test "the margin is removed" {
  discard hello()
}
````

*Read more:* [Writing HTML](embedded-languages.md#writing-html-lr-38-lr-161), LR 3.8.

## E-SYN-012: the start of a block is malformed (LR 3.8)

After the backticks comes the tag, in lower case. Then there may be a mark of two or more dollar signs, and then a space
before any text on the same line. One of these is wrong.

````fortis
// reject: E-SYN-012
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] {
  return ```html$ <p>Hello</p>``` // reject: E-SYN-012
}
````

The dollar signs say how a hole begins. Without them a hole is `${…}`, which is what most blocks need. Use `html$$`, with
holes written `$${…}`, when the text itself contains `${`.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func hello(name: String) Html[Flow] {
  return ```html$$ <p>Write ${name} to greet $${name}</p>```
}

test "two marks, one hole" {
  discard hello("Ada")
}
````

*Read more:* [Writing HTML](embedded-languages.md#writing-html-lr-38-lr-161), LR 3.8.

## E-SYN-013: a hole has no proper expression (LR 3.8)

A hole, `${…}`, holds exactly one expression, on one line, without a comment. This one is empty or broken, or it uses
`await` or handles an outcome.

````fortis
// reject: E-SYN-013
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] {
  return ```html <p>${}</p>```    // reject: E-SYN-013
}
````

Work the value out before the block, if it is long, and name it in the hole.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func hello(first: String, last: String) Html[Flow] {
  let name = "${first} ${last}"
  return ```html <p>${name}</p>```
}

test "one name in the hole" {
  discard hello("Ada", "Lovelace")
}
````

If you wanted the characters `${` in the text and not a hole, see `E-SYN-012`.

*Read more:* [Strings and interpolation](03-lexical.md#strings-and-interpolation),
[Writing HTML](embedded-languages.md#writing-html-lr-38-lr-161), LR 3.8, LR 3.6.

## E-SYN-014: the words of a head are in the wrong order (LR 8.1)

The modifiers of a function have one order: `trusted pure noalloc async try recovers`. A head with another order, or with a
word twice, is refused, so that two heads can be compared at a glance.

```fortis
// reject: E-SYN-014
try pure func parse(text: String) Int => text as Int or fail   // reject: E-SYN-014

func main() {
}
```

`fortis fmt` writes them in order.

```fortis
// accept
pure try func parse(text: String) Int => text as Int or fail

test "pure, then try" {
  expect parse("12") == 12
}
```

*Read more:* [Named functions](08-functions.md#named-functions), LR 8.1.

## E-EMB-001: the block's language is not imported (LR 3.8)

A tag such as `html` is a name that a module provides. The file does not import the module, or no module provides that
language.

````fortis
// reject: E-EMB-001
func main() {
  discard ```html <p>Hello</p>``` // reject: E-EMB-001
}
````

Import `fortis.web.ssr`. It provides `html`, the one embedded language of this version.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func hello() Html[Flow] => ```html <p>Hello</p>```

test "the import provides html" {
  discard hello()
}
````

*Read more:* [Embedded languages](embedded-languages.md), LR 3.8, LR 16.1.

## E-EMB-002: the HTML is not well formed (LR 16.1)

The block is read as HTML when the program is checked. A tag is not closed, an attribute is written twice, an element is
not one that Fortis knows, or an element stands where HTML does not allow it.

````fortis
// reject: E-EMB-002
import fortis.web.ssr { Flow, Html }

pure func card() Html[Flow] => ```html <p><div>Tea</div></p>```   // reject: E-EMB-002
````

A browser repairs such a page in silence: it ends the paragraph where the `div` begins, and your styles and scripts then
see another page than the one you wrote. Use an element that may hold the other.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func card() Html[Flow] => ```html <div><p>Tea</p></div>```

test "a div may hold a paragraph" {
  discard card()
}
````

`script` and `style` elements are not available in a block.

*Read more:* [Write HTML as a checked expression](web-apps.md#write-html-as-a-checked-expression), LR 16.1.

## E-EMB-003: a hole is in a place that cannot be made safe (LR 16.1)

A value from outside can be put into text, or into a quoted attribute value, because Fortis escapes it there. It cannot
choose the name of a tag or of an attribute, and it cannot be part of an unquoted value, a comment or an event attribute
such as `onclick`.

````fortis
// reject: E-EMB-003
import fortis.web.ssr { Flow, Html }

pure func tip(text: String) Html[Flow] => ```html <p title=x${text}>Tea</p>```   // reject: E-EMB-003
````

In those places one space or quotation mark in the value would be enough to add markup of its own, which is how script
injection works. Put quotation marks round the value.

````fortis
// accept
import fortis.web.ssr { Flow, Html }

pure func tip(text: String) Html[Flow] => ```html <p title="x${text}">Tea</p>```

test "a quoted value is escaped" {
  discard tip("hot \" onclick=\"steal()")
}
````

*Read more:* [Writing HTML](embedded-languages.md#writing-html-lr-38-lr-161), LR 16.1. A hole in a good place whose value
has the wrong type is `E-EMB-004`.

## E-EMB-004: the value does not fit the hole (LR 16.1)

Text takes strings, numbers and fragments. An address such as `href` or `src` takes only a `SafeUrl`, because
`javascript:` is a valid address that runs code. A fragment must also suit its place: one that contains a form cannot go
inside a paragraph.

````fortis
// reject: E-EMB-004
import fortis.web.ssr { Flow, Html }

pure func link(url: String) Html[Flow] => ```html <a href="${url}">Shop</a>```   // reject: E-EMB-004
````

`SafeUrl.parse` accepts web, mail and relative addresses, and fails for the rest.

````fortis
// accept
import fortis.web.ssr { Flow, Html, SafeUrl }

try func link(url: String) Html[Flow] {
  let safe = SafeUrl.parse(url) or fail
  return ```html <a href="${safe}">Shop</a>```
}

test "a script is no address" {
  discard link("/orders")
  expect link("javascript:alert(1)") fails
}
````

A call that can fail gives this code too, because its result is an outcome: take its value before the block. With `or
fail` or `await` in the hole itself, the code is `E-SYN-013` (LR 3.8).

*Read more:* [Write HTML as a checked expression](web-apps.md#write-html-as-a-checked-expression), LR 16.1, LR 3.8.
