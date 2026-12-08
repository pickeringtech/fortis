# checker: the reference checker, in Python

The static checks of the [Language Reference](../docs/Fortis_Language_Reference.md), written to be read beside it:
declarations, types and refinements, ownership, obligations, effects and the kits' own rules. It is the reference
that the production checker in Rust ([compiler/](../compiler/README.md)) is compared with: the two must report the
same records on every program of the corpus (`conformance/tools/frontend_check.py`).

| File | What it holds |
|---|---|
| `check.py` | the entry points: check one module, or a set of packages |
| `decls.py`, `types.py` | declarations, and what a type is and can do |
| `typer.py` | the walk of each body: types, ownership, loans and obligations |
| `intervals.py` | the arithmetic of refined integers |
| `effects.py`, `effect_worklist.py` | the effects a function has, and the claims it makes |
| `cfg.py` | the control-flow graph of a body |

The lexer, the parser and name resolution are in `conformance/tools` (`lexer.py`, `parser.py`, `names.py` and
`resolve.py`). `bin/fortis check FILE.ft` runs it all.
