# reference: the definitions both toolchains read

What the two toolchains must agree on, written once as data. None of it is a program to run, but for the
templates.

| Where | What it is |
|---|---|
| `grammar/fortis.ebnf` | the grammar; the parser in Rust is generated from it, and the one in Python interprets it |
| `library/` | the signatures of the standard library and, in `library/kits/`, of the kits; `library/effects/` says what effects each operation has |
| `schemas/` | the JSON schemas of the records the tools write: diagnostics, the IR, coverage and reviews |
| `matrix.json` | the combinations of backend, target and feature that are supported, and how each is tested |
| `testing-protocol.md` | how property tests draw their values and replay a failure |
| `coverage.json`, `mutants.json` | what `fortis test` counts as a line to cover, and the changes `--mutants` makes |
| `html/` | the HTML character references that checked HTML knows |
| `templates/` | the packages `fortis new` starts: `program/` and, with `--web`, `web/`. Each is a package as it stands, and its name, `starter`, is the one word the command changes |

The specification itself is [the Language Reference](../docs/Fortis_Language_Reference.md).
