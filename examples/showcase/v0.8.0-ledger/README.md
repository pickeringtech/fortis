# Ledger: the v0.8 standard library at work

A small ledger that keeps postings, adds up each account and projects one balance forward. Each part uses
something v0.8 added to the standard library:

- **`Decimal` operators.** Amounts are exact `Decimal` values, and every sum and product is a checked operator under
  `or fail`: `previous + amount or fail`, `balance * growth or fail` ([Types](../../../docs/guide/06-types.md)).
- **One spelling per account.** `accountKey` files an account under `Text.upper(Text.nfc(name))`, so `Café`, `café`
  and a `CAFÉ` whose `É` arrived as an `E` and a combining accent are one account.
- **A variant map.** `change` reads a posting's sign from `{ Credit: 1d, Debit: -1d }`, a `VariantMap[Kind, Decimal]`
  that the checker requires to have one entry for each kind.
- **An ordered map.** `balances` returns an `OrderedMap[String, Decimal]`, so the report lists the accounts in
  order of their names, whatever order the postings came in.
- **A fixed list and `fortis.numeric.math`.** `projection` computes three years of compound growth with `pow` and
  keeps them in a `FixedList[Decimal, 3]`, which never allocates
  ([The core runtime](../../../docs/guide/15-runtime.md)).

`src/ledger.ft` holds the ledger, `src/main.ft` posts six entries and prints the report, and `tests/ledger.ft` tests
each function. From the repository root:

```sh
bin/fortis check examples/showcase/v0.8.0-ledger
compiler/target/release/fortisc check examples/showcase/v0.8.0-ledger
bin/fortis run examples/showcase/v0.8.0-ledger
bin/fortis test examples/showcase/v0.8.0-ledger
compiler/target/release/fortisc test examples/showcase/v0.8.0-ledger
compiler/target/release/fortisc native examples/showcase/v0.8.0-ledger --tests
timeout 30m python3 -I examples/showcase/v0.8.0-ledger/check.py --backend interpreter
timeout 30m python3 -I examples/showcase/v0.8.0-ledger/check.py --backend vm
timeout 30m python3 -I examples/showcase/v0.8.0-ledger/check.py --backend native
```

`check.py` runs the ledger's `main` on one backend under a deadline and compares what it prints with
`ledger.stdout`; its logs are under `build/showcase/ledger/`. The gate's showcase step runs both checkers, the tests
and `check.py` on all three backends.
