# Keep a service's data

<!-- covers: LR 6.12, LR 7.1, LR 10.1, LR 11.1, LR 11.6, LR 12.4, LR 12.7, LR 14, LR 16 -->
*Human mode. Agent mode: [Data, by rule](../agent/data.md). Source of truth: LR 16 and the
[Platform Specification](../Fortis_Platform_Specification.md), section 5.*

The [web service chapter](web-service.md) keeps orders in memory. The v0.3.1 data kit gives that service a
SQLite database: its state holds the database authority, each handler opens a connection, and a `model` gives
rows their checked types and operations. These connections are ordinary fields and calls (LR 11.6, X-964).

The [persistent orders showcase](../../examples/showcase/v0.3.1-persistent-orders/) keeps both stock and orders
in SQLite and places an order in a transaction. Its tests and the examples below run on the interpreter, VM
and native backend. Each test receives its own temporary `FileSystem`; the database files do not escape it
(LR 14). The showcase also tests concurrent requests, a process restart on the same file and failed readiness.

To start a service of your own that keeps its data, run `fortis new NAME --data`: a model, a migration, endpoints
that read and write through the model, `/ready` that checks the database, and tests. A package that
`fortis new NAME --cli` started grows into one with `fortis new --upgrade --data` ([the tour](tour.md)).

## From the state to a row

Import `fortis.data` and `fortis.data.sqlite` as standard modules, with no extra manifest dependency (LR 4.3).
`Sqlite.open(files, "shop.db")` takes a `FileSystem` authority and returns a `Database`. Keep it in the service's
state. A handler takes its ordinary read `self` and calls `self.database.connect() or fail` for its `Db`; the
host does not inject a database parameter (LR 11.6, Platform 5.1, X-964).

The module below supplies the state, routes and development setup. In the service's `try main(network: Network,
clock: Clock, files: FileSystem)`, build the state with `let shop = openShop(files) or fail`, then call
`Shopfront.run(network, clock, state: move shop) or fail`, as in the web service chapter (LR 4.6, Platform 2.3).
`openShop` is a separate function so the test can use the same setup with its temporary filesystem and loopback host.

```fortis
// accept
import fortis.data { BadRow, Busy, Conflict, Database, Unavailable }
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem, Network }
import fortis.http.server { PublicApi, get, operations, post }

export type ItemId = Int<1..>

export model Item {
  table: "items"
  key id: ItemId
  name: String<scalars: 1..80>
  stock: Int<0..> = 0

  export pure func inStock(self) Bool => self.stock > 0
}

export error NoSuchItem {
  code: "shop.no_such_item"
  payload { id: ItemId }
}

export error OutOfStock {
  code: "shop.out_of_stock"
  payload { id: ItemId }
}

export class Shop {
  database: Database

  export func create(database: owned Database) Shop => Shop(database: move database)
  export func databaseUp(self) Bool => self.database.reachable()

  @get("/items/{id}", failures: { NoSuchItem: 404, Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func getItem(self, id: ItemId) Item {
    let db = self.database.connect() or fail
    let found = Item.find(db, id) or fail
    return move found or fail NoSuchItem(id: id)
  }

  @post("/items/{id}/take", failures: { NoSuchItem: 404, OutOfStock: 409, Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func takeItem(self, id: ItemId) Item {
    let db = self.database.connect() or fail
    let mut tx = db.transaction() or fail
    let found = Item.find(tx, id) or fail
    let mut item = move found or fail NoSuchItem(id: id)
    if item.stock == 0 {
      fail OutOfStock(id: id)
    }
    item.stock = item.stock - 1
    item.save(editable tx) or fail
    move tx.commit() or fail
    return item
  }
}

export application Shopfront {
  state: Shop
  routes: [Shop.getItem, Shop.takeItem, operations]
  readiness: [Shop.databaseUp]
}

// Development and test setup, called before starting the host.
export try func openShop(files: FileSystem) Shop {
  let database = Sqlite.open(files, "shop.db") or fail
  let mut db = database.connect() or fail
  Item.createTable(editable db) or fail
  return Shop.create(move database)
}

test "a model's default and method are ordinary values" {
  let item = Item(id: ItemId(1), name: "tea")
  expect item.stock == 0
  expect !item.inStock()
}

test "a route reads and changes a stored item" (files: FileSystem, network: Network) {
  let shop = openShop(files)
  let database = Sqlite.open(files, "shop.db")
  let mut db = database.connect()
  let made = Item.create(editable db, name: "tea", stock: 1)
  let server = Shopfront.start(network, state: move shop)
  let client = server.client()
  expect client.get("/ready").status == 200
  let read = client.get("/items/1")
  expect read.status == 200
  expect Item.fromText(read.body) == made
  expect client.post("/items/1/take", json: "{}").status == 200
  expect client.post("/items/1/take", json: "{}").status == 409
  let remaining = Item.fromText(client.get("/items/1").body)
  expect remaining.stock == 0
}
```

`Item` declares exactly one table and one non-optional key. `ItemId` is an integer newtype, so the database
generates its value on `Item.create`; a plain `Int` key, or a supported non-integer key, must instead be supplied
by the caller. `stock` has a constant default, which becomes the corresponding `create` argument's default.
The model's fields are exported without writing `export` on them; its methods are ordinary class methods
(LR 16, Platform 5.1).

A model also has column-only `Codec` and `Equatable`. Returning an `Item` from a route exposes all its columns:
adding a column changes that response's wire shape. Reading `item.stock` and calling `item.inStock()` use the
value already held; property access never runs a query (LR 16, Platform 5.1).

The model's table is a SQLite `STRICT` table. Supported columns are `Int`, the sized integers, `Float`, `Bool`,
`String`, refinements and nominal types of those, payload-free enums and one optional layer over a supported
type. A bare enum needs no codec derivation for use as a column. `UInt64` above `Int64.max` and a Float NaN are
refused on write; SQLite normalises negative zero to positive zero. A nullable column maps `null` to SQL NULL.
On read, the runtime checks the stored primitive representation and the model's codec checks each column's
refinement and enum value. A bad column fails the reading call with `BadRow`, naming the column (Platform 5.2).

The value API also includes pure `equals(self, other: Item) Bool`, used by `==`, and the ordinary codec members
`encode`, `decode`, `toText`, `fromText`, `toBytes` and `fromBytes`. Equality and encoding are pure; decoding is
fallible, and these operations can allocate. They take no connection and run no query (LR 6.10,
Platform 5.1). The codec round-trip test below uses that distinction.

## The generated operations

Every executing operation below is synchronous `try`, with `io` through its connection and the inferred `block`
effect; it can allocate and cannot be called from `pure` or `noalloc` code. There is no `await` on these calls.
A read takes a loan of the connection; a write takes `editable`. Both accept a `Db` or a `Tx`, through a generic
`C implements Connection` bound (LR 6.12, LR 11.1, LR 11.6, Platform 5.1). Query construction is `pure`, can
allocate, and does no database work.

| Call | Result | Work and effects |
|---|---|---|
| `Item.find(conn, id)` | `Item?` | Executes a read by key; `null` means no row. |
| `Item.where(name: "tea", stock: 3)` | a query builder | Pure equality predicates; arguments name non-optional columns, each at most once. |
| `query.limit(5)` | a query builder | Pure; takes `Int<0..>`; zero admits no rows. |
| `query.all(conn)` | `List[Item]` | Executes a read; owned rows in key order, within the limit. |
| `query.first(conn)` | `Item?` | Executes a read; at most the first row within the limit. |
| `query.count(conn)` | `Int` | Executes a read; counts the rows within the limit. |
| `Item.create(editable conn, name: "tea", stock: 3)` | `Item` | Executes an insert; all columns except a generated key are arguments, with the declared defaults. |
| `item.save(editable conn)` | `Void` | Writes every non-key column at the fixed key; requires exactly one affected row, otherwise `Conflict(message: "no row with this key")`. |
| `move item.delete(editable conn)` | `Void` | Deletes exactly one row at the fixed key, otherwise the same `Conflict`; consumes the model value on success and failure. |
| `Item.createTable(editable conn)` | `Void` | Executes schema creation or comparison, for development and test. |

For a list without predicates, `Item.where().all(conn)` uses the same builder. Let the checker infer a builder's
type; the helper names are generated. Statements are fixed at check time and bind values as parameters, so
quotes or SQL-looking text in a `String` remain data. There is no application raw SQL call (Platform 5.1).

A model's key is fixed at construction: assigning to it, compound assignment, moving out and an editable loan are `E-DATA-007` (LR 16, Platform 5.1; X-992). Optional, loan and newtype layers preserve that restriction. A generic body cannot mutate a field that its bounds do not prove writable; use a bound's method with a checked implementation instead (LR 6.10). Constructing a separate value with any valid key is legal. `save` and `delete` require exactly one affected row; a never-stored value or a row deleted since reading fails with `Conflict(message: "no row with this key")`. `delete` consumes the value on failure too.

This example runs create, save, delete and the three query executions. Its model uses an unrefined
`stock` to keep the example about connection loans; a service can use the refined model above (LR 16).

```fortis
// accept
import fortis.data { Db }
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem }

export type ItemId = Int<1..>

export model Item {
  table: "items"
  key id: ItemId
  name: String
  stock: Int = 0
}

export try func addAndRemove(db: editable Db) {
  let mut item = Item.create(editable db, name: "tea") or fail
  item.stock = 3
  item.save(editable db) or fail
  move item.delete(editable db) or fail
}

export try func inStock(db: Db) List[Item] {
  return Item.where(stock: 3).limit(5).all(db) or fail
}

export try func allItems(db: Db) List[Item] {
  return Item.where().all(db) or fail
}

export try func firstTea(db: Db) Item? {
  return Item.where(name: "tea", stock: 3).first(db) or fail
}

export try func countTea(db: Db) Int {
  return Item.where(name: "tea").limit(5).count(db) or fail
}

test "a model value round trips without a database" {
  let item = Item(id: ItemId(1), name: "tea", stock: 3)
  let decoded = Item.fromText(item.toText())
  expect decoded == item
}

test "generated operations execute against SQLite" (files: FileSystem) {
  let database = Sqlite.open(files, "operations.db")
  let mut db = database.connect()
  Item.createTable(editable db)
  addAndRemove(editable db)
  expect allItems(db).count() == 0
  let made = Item.create(editable db, name: "tea", stock: 3)
  expect inStock(db).count() == 1
  expect firstTea(db) == present(copy made)
  expect countTea(db) == 1
  expect Item.where().limit(0).count(db) == 0
}
```

## Keep a transaction until it is finished

`db.transaction() or fail` starts a write transaction with `BEGIN IMMEDIATE` and gives a linear `Tx`. Its private
`Must` witness means every normal exit must consume it. `move tx.commit() or fail` commits and consumes the
handle; `move tx.rollback()` consumes it without committing. A failed commit also consumes it and rolls back.
Passing `tx` to `find`, or `editable tx` to `save`, only loans it: the caller still owes the commit or rollback
(LR 6.12, LR 12.4, Platform 5.4).

`takeItem` reads and writes through the same transaction. If the item is absent or out of stock, or another
fallible operation propagates failure, unwinding calls `abandon`, which rolls back. A rollback failure keeps the
primary failure and is reported through cleanup; the failed connection is not reused. Do not catch a failure
and silently forget the live handle: a normal path still has to consume it (LR 10.1, LR 12.4, Platform 5.4).
The [agent chapter](../agent/data.md#transactions-and-corrections) shows the forgotten-commit diagnostic
`E-OBL-001` and its correction.

`Database` is `Shareable`; `Db` and `Tx` are neither copyable nor `Shareable`. Keep the database in shared state
and the connection in the handler's activation. While a `Tx` is live, calls through its parent `Db`, including
another `transaction()`, fail with `Busy`; they do not join that transaction. Other connections use WAL and a
five-second busy timeout, then fail with `Busy` if the database is still busy (LR 12.7, Platform 5.2, 5.4).

`save` writes every non-key column. Two requests saving different columns of the same old row can lose one another's
updates. Group a read and its dependent write in one transaction, as `takeItem` does; dirty tracking is a later
feature (Platform 5.1, X-969).

## Failures and readiness

The endpoint's `failures:` maps declared errors to HTTP statuses. The mappings in this chapter are application
choices: `Busy` to 503, `Conflict` to 409, `BadRow` to 500 and `Unavailable` to 503, alongside the service's own errors. An unmapped
failure is 500. HTTP problems expose the failure code and request ID, never the error's payload (Platform 4.1).

| Error | Code and payload | Meaning |
|---|---|---|
| `Busy` | `data.busy`, `message: String` | The busy timeout expired, or the parent connection has a live transaction. |
| `Conflict` | `data.conflict`, `message: String` | A unique or foreign-key constraint was violated, or save/delete found no row with the key. |
| `BadRow` | `data.bad_row`, `column: String`, `message: String` | A row could not be decoded, a value was rejected, or an existing table has a differing column. |
| `Unavailable` | `data.unavailable`, `message: String` | Cannot open, read or write, WAL refused, or another engine failure (X-977 revised). |

These are the kit's declared errors (Platform 5.1). Ordinary failure handling and authority requirements still
apply; a `PublicApi` handler can query through its state's database (LR 10.1, LR 11.6).

`databaseUp` is an ordinary state method: `self.database.reachable()` opens a connection and runs a trivial
query, returning `false` on failure. It is synchronous and blocking, but not `try`. Naming it in `readiness:`
and including `operations` in `routes:` connects it to `/ready`: a false check makes readiness answer 503.
This proves reachability, not that every model's schema is compatible (Platform 2.3, 5.4).

## Create tables explicitly in development and test

`openShop` calls `Item.createTable(editable db)` before returning the state. Call it once per model, in the
setup code that should create missing tables; a test can use the same call with its own `FileSystem`. The
`application` head has no `models:` entry and starts no automatic schema creation (Platform 5.3, X-966).

`createTable` never alters an existing table. It compares the ordered columns, types, nullability, key, defaults
and constraints with the model and fails with a column-naming `BadRow` if they differ. It is a development and
test tool, not a production migration system. v0.4 supplies numbered SQLite migration files through
`Database.migrate`; see [Build web apps](web-apps.md) (Platform 5.2, 5.3).

## Use PostgreSQL

> Preview: the PostgreSQL client (`fortis.data.postgres`) is a preview in 1.1.0. Until it has had real use and a
> security review, a later 1.x release may change it, and its release notes say what changed (LR 4.8, X-1426).

Since v1.1 the same models, transactions, migrations and sessions run on PostgreSQL too (Platform 5.2's
*PostgreSQL*, X-1407). Open the database with `Postgres.open(network, url)` from `fortis.data.postgres` instead of
`Sqlite.open(files, path)`: the engine is fixed by the call that made the `Database`, so everything after it reads the
same, and a program can test on SQLite and run on PostgreSQL. A database across the network is reached through
`Network`, as `Sqlite.open` reaches a file through `FileSystem`, so a function that opens one names `Network` in its
signature, and `Network` authorises the `Db` and `Tx` made from it (LR 11.6).

The URL holds the password, so it is a `Secret[String]`, here a field of the configuration class that `Config.load`
fills from `APP__DATABASE_URL` (Platform 10.1). Nothing of it reaches a failure, a log, a trace or a display.

```fortis
// accept (exit status 1)
import fortis.config { Config }
import fortis.data { Database }
import fortis.data.postgres { Postgres }
import fortis.host { Environment, FileSystem, Network, Secret }

export class OrdersConfig {
  export databaseUrl: Secret[String]
}

export model Order {
  table: "orders"
  key id: Int
  quantity: Int<1..>
}

export try func openOrders(network: Network, url: Secret[String]) Database {
  let database = Postgres.open(network, url) or fail
  let mut db = database.connect() or fail
  Order.createTable(editable db) or fail
  return database
}

try func main(network: Network, environment: Environment, files: FileSystem, args: List[String]) {
  let config: OrdersConfig = Config.load(environment, files, args) or fail
  let database = openOrders(network, config.databaseUrl) or fail
}
```

Without `APP__DATABASE_URL` the program stops at `Config.load` with status 1, as the documentation's run of it
shows. `Postgres.open` connects once before it returns, so a wrong URL, password or server also fails at startup
with one failure. The URL is `postgres://user:password@host:port/database`, with `?sslmode=verify-full` (the
default: TLS, the server's certificate checked against the system's authorities and the host name) or
`?sslmode=disable`. `poolSize:` (1 to 64, by default 10) bounds the connections the `Database` keeps; `connect()`
borrows one, and a `Db` that leaves scope gives it back. `certificates:` is PEM text of the authorities to trust
instead of the system's, for a server a private authority signed. Narrow the `Network` with `allowHosts` and the
database is reached only at those hosts. To choose the engine at startup, make the URL optional and open SQLite
without it:

```fortis
// accept (exit status 1)
import fortis.config { Config }
import fortis.data { Database }
import fortis.data.postgres { Postgres }
import fortis.data.sqlite { Sqlite }
import fortis.host { Environment, FileSystem, Network, Path, Secret }

export class PrivateConfig {
  export databaseUrl: Secret[String]
}

export class ShopConfig {
  export databaseUrl: Secret[String]? = null
  export databasePath: String<scalars: 1..200> = "shop.db"
}

export try func openPrivately(network: Network, files: FileSystem, url: Secret[String]) Database {
  let egress = network.allowHosts(List.of("db.internal.example")) or fail
  let authority = files.readText(Path.parse("config/db-ca.pem") or fail) or fail
  return Postgres.open(egress, url, certificates: authority) or fail
}

export try func openEither(network: Network, files: FileSystem, config: ShopConfig) Database {
  let database: Database = match config.databaseUrl {
    present(url) => {
      give Postgres.open(network, url) or fail
    }
    null => {
      give Sqlite.open(files, config.databasePath) or fail
    }
  }
  return database
}

try func main(network: Network, environment: Environment, files: FileSystem, args: List[String]) {
  let config: PrivateConfig = Config.load(environment, files, args) or fail
  let database = openPrivately(network, files, config.databaseUrl) or fail
}
```

What differs between the engines is small, and each difference is fixed:

- **Column types.** Text columns are `text COLLATE "C"`, so text compares and orders by code point on both engines.
  Integers are `bigint`, `integer` or `smallint` by the column's base type; `Float` is `double precision` and `Bool`
  is `boolean`. PostgreSQL text holds no U+0000, so such a `String` fails `BadRow` before it is sent.
- **Failures.** The same four errors, with fixed messages chosen by the server's SQLSTATE; a duplicate key reads
  `UNIQUE constraint failed` where SQLite says `PRIMARY KEY constraint failed`.
- **Transactions are serialisable.** Two transactions that read the same row and both write it cannot both commit:
  the second fails `Busy`, where SQLite would make it wait. Map `Busy` to 503, as the chapter's handlers do, and the
  client retries. A failed statement inside a transaction leaves it as it was, on both engines.
- **Names.** PostgreSQL keeps 63 bytes of a name: a model with a longer table, column or field name fails
  `Unavailable` on PostgreSQL alone.

Migrations stay in one folder (Platform 5.3). A plain `NNNN_name.sql` runs on both engines; where the SQL differs,
write twins that share a number and a name, `NNNN_name.postgres.sql` and `NNNN_name.sqlite.sql`:

```text
migrations/0001_orders_by_owner.sql              CREATE INDEX orders_by_owner ON orders (owner);
migrations/0002_account_verified.postgres.sql    ALTER TABLE accounts ADD COLUMN verified boolean NOT NULL DEFAULT FALSE;
migrations/0002_account_verified.sqlite.sql      ALTER TABLE accounts ADD COLUMN verified INTEGER NOT NULL DEFAULT 0 CHECK (verified IN (0, 1));
```

`database.migrate(files, "migrations")` is the same call on both. On PostgreSQL a file may not begin or end its own
transaction: many tools write `BEGIN;` and `COMMIT;` around a migration, and Fortis refuses such a file before any
of it runs, since the runtime already runs each file in a transaction of its own. It refuses a `DO` block and a
`U&` escape too, whose SQL can name a table the check cannot read: write the block's work as plain statements. No
migration may change the kit's own tables, `fortis_migrations`, `fortis_sessions` and `fortis_openid_flows`, on
either engine.

A test's `Environment` has no variables, so to test against a server pass its URL to the test run with `--env`
(LR 14): `fortis test --env APP__DATABASE_URL tests/` gives every test that variable, as a secret, and a test's
`Network` reaches the server when it runs on the test's machine (loopback). The test below is
`conformance/programs/pg_test_env.ft`, which the gate runs against a server on all three backends:

```fortis
// illustrative
…                  // the model Refund { table: "refunds"; key id: Int } and the error NoDatabase
test "a new database has no refunds" (network: Network, environment: Environment) {
  let database = Postgres.open(network, environment.get("APP__DATABASE_URL") or fail NoDatabase())
  let mut db = database.connect()
  Refund.createTable(editable db)
  expect Refund.where().count(db) == 0
}
```

Tests of model code can stay on SQLite: both engines run statements the checkers generate from the same model, and
the gate runs the same programs on both (Platform 5.2).

## What comes later

The data kit remains a narrow slice. After v0.4 adds SQLite migrations, the following work remains deferred
under X-993, revising X-967 (Platform 5.1 to 5.5):

| Release | Work moved there |
|---|---|
| v1.1 | Checked `sql` blocks in X-145's fenced form and raw SQL through `RawSql` (`Sql.raw`); no unchecked SQL path exists in v0.3.1. |
| v1.3 | Relations (`belongsTo`, `hasMany`, `via`, `Relation[T]`, `including`, `load`) and the loop-load warning `W-DATA-001` (Platform 5.1). |
| v1.3 | Typed `columns` and `relations` descriptors, `filter` with ranges, membership and null tests, `orderBy`, `offset`, `paginate`, and `where` on optional columns. |
| v1.3 | `timestamps`, `softDelete`, `scope`, `withDeleted`, `unscoped`, and dirty tracking for `save`. |
| v1.1 (shipped) | PostgreSQL, through `Postgres.open`, beside SQLite; see [Use PostgreSQL](#use-postgresql). |
| v1.3 | `Decimal`, `Timestamp`, `Duration` and `Bytes` columns. Migration classification, old/new compatibility checks and resumable backfills. |
| v1.3 | Savepoints, an isolation parameter and the `DatabaseOnly` contract. |
| v0.5 (shipped) | Database operation duration histograms, alongside per-route metrics; see [Run in production](production.md). |
| v0.9 | `fortis explain` showing a model's generated class. |
| v1.3 | Outbox and saga helpers. |

The generated [library reference](library.md#fortisdata) lists the kit's public declarations and their effects;
[Data, by rule](../agent/data.md) gives the signatures and diagnostic corrections compactly.
