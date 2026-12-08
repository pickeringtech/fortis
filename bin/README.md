# bin: the `fortis` command

`bin/fortis` is the command the documentation uses, run from a checkout of this repository. `check`, `run` and `test`
are the reference toolchain's, in Python ([checker/](../checker/README.md) and
[interpreter/](../interpreter/README.md)), and need Python 3.12 or later.

`build`, `view`, `fmt`, `diff`, `review`, `trace`, `lsp`, `mcp` and `run --vm` are the production toolchain's: the
command hands them to `fortisc`, which `make` builds
([compiler/](../compiler/README.md)).

`bin/fortis --help` lists every command.
