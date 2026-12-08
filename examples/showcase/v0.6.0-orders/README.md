# Orders with checked architecture

Two sibling packages show v0.6's package and architecture rules (LR 4.1 to 4.3 and 4.7):

| Path | Role |
|---|---|
| `orders/src/domain.ft` | The shared `Order` type and `OrderStore` port. |
| `pricing@1.0.0/src/prices.ft` | The exact-version pricing dependency, named as a domain prefix. |
| `orders/src/application.ft` | The use case prices an order and calls the port. |
| `orders/src/adapters.ft` | `DatabaseOrders` holds `Database`, writes and reads a SQLite row, then deletes it so the demo is repeatable. |
| `orders/src/main.ft` | The root opens the database, constructs the adapter and passes it to the use case. |
| `orders/tests/checkout.ft` | A fake port checks what the use case saves, with no database authority. |
| `orders/tests/database.ft` | The adapter writes and reads back successive orders with the test runner's isolated file-system authority. |

The example has no DI declarations. The port uses a read receiver; `main` owns the adapter and lends it to
`place`. The domain and application never receive a capability. The adapter maps domain data to its private model.

Build the toolchain first. From the repository root, review the dependency and toolchain changes before refreshing
the committed lock for your local build:

```sh
bin/fortis lock examples/showcase/v0.6.0-orders/orders
compiler/target/release/fortisc lock examples/showcase/v0.6.0-orders/orders --check
bin/fortis check examples/showcase/v0.6.0-orders/orders
compiler/target/release/fortisc check examples/showcase/v0.6.0-orders/orders
bin/fortis view --architecture examples/showcase/v0.6.0-orders/orders
bin/fortis run examples/showcase/v0.6.0-orders/orders
compiler/target/release/fortisc vm examples/showcase/v0.6.0-orders/orders --stdout
bin/fortis build examples/showcase/v0.6.0-orders/orders --out build/orders
build/orders
```

Each run creates `orders.db` inside its `FileSystem` development root: a fresh private temporary directory
by default, or the existing directory named by `FORTIS_DEV_ROOT` ([runtime guide](../../../docs/guide/15-runtime.md)).
It prints the bytes pinned in `orders.stdout`:

```text
placed order: 700 pence
```

`architecture.txt` pins both tools' architecture view. It lists the adapter's authority types, including inferred
local and loan types, and its explicit implementation of `OrderStore`; it does not infer wiring from `main`.

```sh
bin/fortis test examples/showcase/v0.6.0-orders/orders
compiler/target/release/fortisc test examples/showcase/v0.6.0-orders/orders
compiler/target/release/fortisc native examples/showcase/v0.6.0-orders/orders --tests
bin/fortis test examples/showcase/v0.6.0-orders/pricing@1.0.0
compiler/target/release/fortisc test examples/showcase/v0.6.0-orders/pricing@1.0.0
compiler/target/release/fortisc native examples/showcase/v0.6.0-orders/pricing@1.0.0 --tests
```

The gate's `showcase` step copies the example to a temporary directory, verifies that dependency pins still
match, refreshes the build-specific compiler/standard-library/Rust pins, compares both writers byte for byte,
checks both locks, checks both views, and runs the application and both packages' tests on all three backends.
Each main run receives that temporary directory explicitly through `FORTIS_DEV_ROOT`, so its SQLite file
lives there. The tracked lock stays unchanged (X-1090, X-1091).
