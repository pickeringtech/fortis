# Embedded languages (LR 3.8, LR 16.1)

<!-- covers: LR 16 -->
*Agent mode. Human mode: [Embedded languages](../guide/embedded-languages.md). Source of truth: LR 3.8 and LR 16.1.*

v0.4 ships fenced blocks and the `html` binding. SQL blocks move to v1.1; file-backed blocks, public bindings,
`view` and `component` remain later work.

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

## Corrections (LR 3.8, LR 16.1)

| Code | Correction | LR |
|---|---|---|
| `E-SYN-010` | Add a lowercase tag or the closing fence. An inline close belongs on the opening line.  LR 3.8 |
| `E-SYN-011` | Prefix every non-blank content line with the closing fence's exact spaces and tabs.  LR 3.8 |
| `E-SYN-012` | Use a lowercase tag, no mark or at least two dollar signs, and one separating space before inline text.  LR 3.8 |
| `E-SYN-013` | Keep one expression on one line without comments or backtick runs. For literal `${…}`, lengthen the mark and intended openers.  LR 3.8 |
| `E-EMB-001` | Import `fortis.web.ssr` and use `html`; v0.4 has no other installed binding.  LR 16.1 |
| `E-EMB-002` | Close and nest tags explicitly, remove duplicate attributes and obey the parent's content model.  LR 16.1 |
| `E-EMB-003` | Move the value into text or a permitted whole attribute value. Never weaken escaping.  LR 16.1 |
| `E-EMB-004` | Supply the expected scalar or fragment category; parse a dynamic URL as `SafeUrl` before the block; use `Body` for forms.  LR 16.1 |
