# library: the standard library, in Fortis

`fortis/` is the package `fortis`, which every program can import: `prelude` (imported for you), `collections`,
`config`, `host` (the capabilities: files, the console, the clock), `money`, `numeric`, `security`, `text` and `time`.
Both toolchains read it from here, so a function written in Fortis means the same on each. A declaration marked
`trusted` has no body in Fortis: the interpreter and the runtime in Rust implement it.

`fortis/compatibility.yaml` names the published kits and the versions that work together. The kits' signatures
(`fortis.http`, `fortis.data` and the rest) are in [reference/](../reference/README.md).

To read the library's declarations: `bin/fortis view --decls library/fortis`. [The guide](../docs/guide/library.md) and
[the agent reference](../docs/agent/library.md) describe each module.
