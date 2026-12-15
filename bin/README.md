# bin: the `fortis` command

`bin/fortis` is the command the documentation uses, run from a checkout of this repository. `check`, `run` and `test`
are the reference toolchain's, in Python ([checker/](../checker/README.md) and
[interpreter/](../interpreter/README.md)), and need Python 3.12 or later.

`build`, `view`, `fmt`, `diff`, `review`, `trace`, `lsp`, `mcp` and `run --vm` are the production toolchain's: the
command hands them to `fortisc`, which `make` builds
([compiler/](../compiler/README.md)).

`check`, `run` and `test` with `--watch` run again at each saved change: `conformance/tools/watch.py` starts the plain
command as a child for each round.

In a download ([install/](../install/README.md)) this folder is `lib/fortis/bin`, and the command beside it, which a person
runs, finds Python and starts this one.

`bin/fortis --help` lists every command.
