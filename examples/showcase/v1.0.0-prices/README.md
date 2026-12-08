# Prices: an edition 1 package, migrated, with blocking work that overlaps

The v1.0 example is a small application, `prices/`, and `before/`, the same application as a v0.x package. It asks
three suppliers for the price of an item at once, prints each quote and then the cheapest:

| Path | Role |
|---|---|
| `prices/project.yaml` | The manifest. It states `edition: 1`, the edition Fortis 1.0 fixes (LR 4.8). |
| `prices/src/quotes.ft` | `gather` launches one blocking task per supplier inside a `scope`, then awaits each; `quoteOf` reads a response, and `cheapest` picks the lowest price. |
| `prices/src/main.ft` | Reads the path and the suppliers' base URLs from its arguments, gathers the quotes and prints them. |
| `prices/tests/quotes.ft` | Tests of `cheapest`. |
| `before/` | The same package as v0.x wrote it: no `edition:` line, `export` on `main` with its capabilities from `Host.capabilities()`, named arguments that repeat their local, and `or fail` in the tests. |
| `transcript.txt` | What `fortis migrate --check`, `fortisc migrate --check` and `fortis migrate` print for a copy of `before/`. |
| `prices.stdout` | What `main` prints, on every backend. |

`prices/` is exactly what `fortis migrate` writes for a copy of `before/`: it checks the copy and runs its tests,
applies `fortis fmt`'s release migrations and states `edition: 1`, then checks and tests it again, and writes only
because both runs passed with the same results. Both versions check and run; a manifest without `edition:` is edition
1 too, so `before/` keeps working unchanged, and migrating it is a choice, not a requirement. The
[guide](../../../docs/guide/04-modules.md#editions-migration-and-stability) explains editions, `fortis migrate` and the
stability promise.

`gather`'s three calls block, so each runs as blocking work (`launchBlocking`). In native code that work runs on the
blocking pool's threads, so the three requests are in flight together and the slowest supplier sets the time. The
interpreter and the VM run blocking work one task at a time, by design. What the program prints is the same on every
backend (LR 12.5).

From this directory, with `fortis` on your `PATH` (from the repository root it is `bin/fortis`):

```sh
fortis check prices
fortis test prices
cp -r before scratch
fortis migrate scratch --check    # lists the edits, writes nothing, exits 1
fortis migrate scratch            # checks and tests, migrates, checks and tests again
fortis run prices -- /price http://127.0.0.1:8081 http://127.0.0.1:8082 http://127.0.0.1:8083
fortis build prices --out prices-native
```

`main` needs three suppliers listening; each answers a plain-text price in pence. With them, it prints:

```text
north: 17 pence
south: 19 pence
east: 15 pence
cheapest: east at 15 pence
```

From the repository root, `timeout 40m python3 -I examples/showcase/v1.0.0-prices/check.py` migrates a copy of
`before/` with both toolchains and compares what they print with `transcript.txt` and the result with `prices/`,
byte for byte; then it starts three scripted loopback suppliers in a process under a deadline and runs `main` on the
interpreter, the VM and native code, comparing what each prints with `prices.stdout`. Natively it asks for
`/overlap`, which a supplier answers only once all three requests have arrived, so the native run passes only if the
three blocking calls overlap (D-1526). `--require-overlap` holds the interpreter and the VM to the same rendezvous,
which they fail, since they make the calls one after another. `--backends interpreter,vm` leaves out the native
build, and `--update` rewrites `transcript.txt` from the tools. Work files go under `build/showcase/prices/`. The
gate's showcase step runs both checkers, the package's tests on every backend and `check.py`. No outside service is
contacted.
