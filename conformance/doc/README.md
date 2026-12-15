# The documentation corpus (P16, X-1411)

Each directory here is a package, or a directory holding one `.ft` file, that `fortisc doc --model` documents.
`expect.jsonl` is what `fortisc doc --model CASE` prints from the repository root, the paths relative to it; a case
with `strict.jsonl` is also run with `--lint-level strict`, and one with `private.jsonl` with `--private`; a case with
`refused.jsonl` does not check, and holds the check's records the command prints instead. The `doc` gate step
(`conformance/tools/doc_check.py`) compares them, validates every line, compares every card with `fortisc view
--card`, and runs both checkers on every case (neither reads documentation).

- `drift`: documentation an ordinary rename leaves stale (the design's examples 15 to 18), one record of each code;
  `drift-checked` the same package corrected, with no record.
- `basics`: each rule of LR 3.7 with a case that resolves and one that does not: a module run under a marker, a run
  above an aspect and comment lines between the aspect and the head, a comment a blank line detaches, variants, an
  error's payload field and code, members, `self` and a parameter's member through its type, a module the library does
  not export (`--private`), failure claims against open and closed sets, `fortis` and `text` blocks, a stated
  complexity, a tracing link line, and at the strict level a renamed parameter and `_`.
- `checkout`, `prices`, `service`, `v06/orders` and `single`: the design's checked showcases, which give no record.
- `refused`: a package that does not check.

## The model

`fortisc doc --model [DIR|FILE] [--private] [--lint-level baseline|strict]` prints compact JSON lines, the facts
`fortis doc` renders its pages from. Their contract is `reference/schemas/doc.schema.json`; `drift/expect.jsonl` is
an example of every record kind. In order:

1. one `doc-package` record: the package's name, version, edition, `form` (`library` when `exports:` lists a
   module, else `application`; `file` for one file in no package), its `README.md` if any, the modules documented,
   and the options of the run;
2. for each module documented, in the package's order, one `doc-module` record (its name as `fortis diff` gives it,
   `account`; its full path, `pilot.ledger.account`, which names its page; its layer; its own documentation), then one
   `doc-entry` record per entry, in source order, a type's members and variants directly after it;
3. the `E-DOC` records, as diagnostic records (`reference/schemas/diagnostic.schema.json`, class Documentation, no
   `kind` key), sorted by file, line and column.

The exit status is 0 when the package checks, whatever the warnings; 1 when it does not, and then the command prints
`fortisc check`'s records instead of the model; 2 for an invalid invocation.

**Entries.** A `doc-entry`'s `declaration` is the declaration as `fortis diff` names it (`account.AccountName.parse`):
unique in the package, the key a reference's target names. Without `--private` the entries are the documented API
(`public` true): a library's exported declarations of its `exports:` modules, an application's exported declarations of
every module, with their exported members, their variants and an interface's members. With `--private` every
declaration is an entry and `public` says which are the API.

**Documentation.** A `doc` object (on a module or an entry) holds the run's `text` exactly (LR 3.7: each line after
`//` less one space, markers and link lines left out), the source line of each text line, the `summary` (the first
sentence), the `stated` complexity (`O(...)`) and the `references`. A reference is one code span that is a name path:
`span` is its index among the text's code spans (fenced blocks left out), so a renderer that walks the Markdown's code
spans in order links the right one; `target` says what it names (a `declaration` of the package, with `entry` saying
whether that declaration has an entry to link to in this run; a `parameter`, `type-parameter` or `self`; a `module`;
or a `library` name, shown as code in 1.1), or is null when the span names nothing.

**Cards.** An entry's `card` (P15, LR 11.3) is null for a field, a constant or a variant. For a function or method it
has `authority` (each with the parameter or `self.field` it comes `via`), `effects` (`io`, `mutate`, `nondet`,
`recovers`), `claims` (what the head writes), `fails` (the module-internal inferred set, whether it is open, whether
a `fails` clause is written, and whether callers in other modules see it open) and `cost` (`alloc`, `block`,
`suspend`, a written `noalloc` and the `stated` complexity, which a page labels "stated"). For a type it has
`authority`, `cleanup` and, for an error, `error` (its code and payload). `fortisc view --card NAME --json` prints the
same object as a `card` record.
