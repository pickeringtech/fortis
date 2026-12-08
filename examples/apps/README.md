# Example applications

Larger programs, each a package with a `project.yaml`, several modules, its data and its tests. The single-file
examples are in [the folder above](../README.md), and the application each release was shown with, the web services
among them, is in [showcase/](../showcase/README.md).

| Application | What it is | What it shows |
|---|---|---|
| [orders/](orders/) | A batch job in three small modules: it reads one order per line from a file, prices each, and prints the revenue | `derive Codec` with refined fields, exact `Money`, a failure that is reported and does not stop the run, and an `@observe` record for each order |
| [ledger/](ledger/) | A command-line bookkeeping tool in 13 modules: it reads a double-entry journal, reports every faulty line once, and prints balances, a trial balance, an income statement and a register | A program of some 3,700 lines: a parser that carries on after an error, all input and output in `main` and the rest without capabilities, and 77 tests and 18 properties, some beside the code and some in `tests/` |

Run these from the repository's root, after [building the toolchain](../../CONTRIBUTING.md#build). A program's
`FileSystem` sees only the directory that `FORTIS_DEV_ROOT` names, so each command gives the application's own `data/`.

## orders

```sh
FORTIS_DEV_ROOT=examples/apps/orders/data bin/fortis run examples/apps/orders
bin/fortis test examples/apps/orders
```

The run prints `processed 2 orders, 2 failed, revenue 12.55 GBP`: of the four orders in `data/orders.txt`, one has no
lines and one a negative price. Each failure is also a record on standard error, and so is each order the program tried to price.

## ledger

```sh
export FORTIS_DEV_ROOT=examples/apps/ledger/data
bin/fortis run --vm examples/apps/ledger                                  # every report
bin/fortis run --vm examples/apps/ledger balance
bin/fortis run --vm examples/apps/ledger tree
bin/fortis run --vm examples/apps/ledger trial
bin/fortis run --vm examples/apps/ledger income 2026-01-01 2026-01-31
bin/fortis run --vm examples/apps/ledger register assets:bank
bin/fortis run --vm examples/apps/ledger check                            # only the problems; exits 1
```

The journal, `data/journal.ledger`, has five errors and a warning on purpose, so that every run shows how they are
reported. Without `--vm` the same commands run on the interpreter; checking a program of this size with the reference
checker first takes it about half a minute.

```sh
bin/fortis test examples/apps/ledger date                                 # one module's tests, on the interpreter
compiler/target/release/fortisc test examples/apps/ledger                 # every module's tests, on the VM
bin/fortis build examples/apps/ledger --out build/ledger                  # a native executable
build/ledger balance
```

Each of the two `test` commands takes about a minute.

The ledger was written for v0.0.1 from the documentation alone, to find where the documentation fell short
([what its author found](ledger/FRICTION.md)), and its package is still called `pilot.ledger`. It builds by hand some things the standard library has gained since, such as
splitting text into lines and sorting by a key.
