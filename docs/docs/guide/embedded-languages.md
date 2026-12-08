# Embedded languages

<!-- covers: LR 16 -->
*Human mode. Agent mode: [Embedded languages](../agent/embedded-languages.md). Source of truth: LR 3.8 and LR 16.1.*

v0.4 ships fenced blocks and the `html` binding from `fortis.web.ssr`. SQL blocks move to v1.1;
file-backed blocks and other bindings are later work. The `view` and `component` heads remain reserved.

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

## Strings and later bindings

Ordinary Fortis string interpolation still performs no HTML or SQL escaping (LR 3.6). Use an `html` block
for a page; do not build HTML by concatenating untrusted strings. `Html` has private storage and no public
constructor from a string.

The lexer also recognises the raw template regions described in LR 16. Their owning `view` and `component`
heads are not installed in v0.4. It checks holes within their fixed brace-counted extent; recognising a region
and its holes does not make those declarations executable.
