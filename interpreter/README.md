# interpreter: the definitional interpreter, in Python

It runs a checked program straight from its parse tree, as the
[Language Reference](../docs/Fortis_Language_Reference.md) defines it, and favours clarity over speed. The other two
ways to run a program, the development VM and native code ([compiler/](../compiler/README.md)), must print what it
prints.

`bin/fortis run FILE.ft` and `bin/fortis test FILE.ft` check a program and then run it here.

- [ARCHITECTURE.md](ARCHITECTURE.md): how it works, from the parse tree to the records it writes.
- [INTRINSICS.md](INTRINSICS.md): the operations it implements itself, which the standard library declares.
- `eval.py` is the evaluator, `executor.py` runs tasks, `values.py` holds the values, and the rest is one file to a
  subject: `numeric.py`, `codec.py`, `data.py` (SQLite), `server.py` (HTTP) and so on.
