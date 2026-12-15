# Data, by rule

<!-- covers: LR 6.12, LR 7.1, LR 10.1, LR 11.1, LR 11.6, LR 12.4, LR 12.7, LR 14, LR 16 -->
*Agent mode. Human mode: [Keep a service's data](../guide/data.md). Source of truth: LR 16 and
[Platform 5](../Fortis_Platform_Specification.md#5-data-kit). Corrections: [codes.md](codes.md#model-corrections).*

The examples below check and run on all three backends. Tests take `FileSystem` to create SQLite files in
their isolated temporary roots (LR 14); the [showcase](../../examples/showcase/v0.3.1-persistent-orders/)
also runs real HTTP requests, concurrent orders, restart persistence and readiness failure.

`fortis new NAME --data` starts a service with a model, a migration, endpoints that read and write through the model,
`readiness:` on `Database.reachable` and tests; it runs with `FORTIS_DEV_ROOT=.`, so `FileSystem` holds `migrations/`
and `notes.db`. In a package that `--cli` started, `fortis new --upgrade --data` adds the same layer. Both write
files, so ask the person to run them.

## Connections and effects (LR 11.6; Platform 5.1, 5.4)

| Form | Result and rule |
|---|---|
| `import fortis.data { Connection, Database, Db, Tx, Busy, Conflict, BadRow, Unavailable }` | Import only the names used; a standard module, no added manifest dependency (LR 4.3). Importing the kit makes `model` available. |
| `import fortis.data.sqlite { Sqlite }` | SQLite adapter; open with a `FileSystem` authority. `Sqlite()` is `E-NAM-004`: its handle field is private, so `Sqlite.open` makes the `Database` (LR 9.2). |
| `Sqlite.open(files, path) or fail` | `Database`; `path: StringView`; synchronous `try`, `io`, `block`, `alloc`. |
| `import fortis.data.postgres { Postgres }` | PostgreSQL adapter (v1.1; X-1407); open with a `Network` authority. |
| `Postgres.open(network, url) or fail` | `Database`; `url: Secret[String]` (`postgres://user:password@host:port/database`, `?sslmode=verify-full` by default or `disable`), `poolSize: Int<1..64> = 10`, `certificates: String? = null` (PEM text trusted instead of the system's); connects once before returning; a host outside `network.allowHosts(...)` fails `network.not_allowed` first. Same `Database`, `Db`, `Tx` and generated members as SQLite. |
| `database.connect() or fail` | `Db`; synchronous `try`, `io`, `block`, `alloc`; call through the `Database` held by state, `self.database.connect()`. |
| `database.reachable()` | `Bool`; `io`, `block`, `alloc`, not `try`; false on connection or trivial-query failure. Name a state method that calls it in `readiness:`, and include `operations` in `routes:`; false makes `/ready` 503 (Platform 2.3). |
| `db.transaction() or fail` | `Tx`; synchronous `try`, `io`, `block`, `alloc`; starts `BEGIN IMMEDIATE` on SQLite, `BEGIN ISOLATION LEVEL SERIALIZABLE` on PostgreSQL. |
| `move tx.commit() or fail` | `Void`; consumes the handle; synchronous `try`, `io`, `block`, `alloc`. |
| `move tx.rollback()` | `Void`; consumes the handle; `io`, `block`, `alloc`, not `try`; cleanup reports a rollback failure. |

`Database` is `Shareable`; `Db` and `Tx` are not copyable or `Shareable` (LR 12.7). Each `Db` holds one
activation's connection. The signature authority chain is `FileSystem` or `Network` to `Database` to `Db` to `Tx`, including
authority held by a method receiver. A generated connection loan preserves the caller's transaction obligation
(LR 6.12, LR 11.6; X-972, X-982).

## Model rules and corrections (LR 16; Platform 5.1, 5.2)

All `E-DATA` records have class `Data` and mandatory fields `model`, `entry`, `candidates`. Follow
[codes.md's model corrections](codes.md#model-corrections); the table below is the entry checklist (PLAT-05-01).

| Code | Required shape / correction |
|---|---|
| `E-DATA-001` | Exactly one `table: "items"`; ordinary unescaped double-quoted literal, no interpolation or raw-string form; ASCII letter or underscore, then ASCII letters, digits or underscores; no case-insensitive `sqlite_` prefix. |
| `E-DATA-002` | Exactly one `key name: Type`; non-optional supported type. An integer newtype key is generated and omitted from `create`; other keys are caller-supplied. |
| `E-DATA-003` | Columns: `Int`, sized integers, `Float`, `Bool`, `String`, their refinements and nominal types, payload-free enums, or one optional layer over one of these. |
| `E-DATA-004` | A column default is a constant of its declared type, within refinements and integer range; preserve nominal and enum identity. Otherwise remove it and supply a `create` argument. |
| `E-DATA-005` | Storage names insert `_` before each ASCII uppercase letter after the first and lowercase ASCII letters; names are unique after conversion, ignoring ASCII case. Rename a colliding column or a method that replaces a generated operation. |
| `E-DATA-006` | `where` arguments are named, non-optional columns, each at most once; no positional, repeated, unknown or optional-column arguments. Supply values of the declared types. |
| `E-DATA-007` | A model key is fixed at construction. Do not assign, compound-assign, move out or take an editable loan of it; optional, loan and newtype layers preserve this restriction. Abstract field mutation is also refused: use a bound's checked method instead; construct or create a separate value for a different key (X-992). |

Additional shape rules (LR 16, Platform 5.1):

- `[export] model Name { ... }`, uppercase name, no prefix or type-parameter list; body entries one per line.
- Column lines have no `export`; elaboration exports them. Ordinary methods may be exported and carry aspects
  and examples as class methods do.
- No private fields, `cleanup`, `trivial`, key default, relation or scope form in this slice. The grammar refuses
  excluded forms before semantic model validation; a raw-string table entry is also a syntax refusal.
- The result is an exported class with column-only `Codec` and `Equatable`. Returning it from an endpoint
  exposes every column (a new column changes the wire shape).
- A payload-free enum column needs no authored codec. Generated permission adds no codec or equality interface
  to the enum itself. Model equality compares canonical scalar text in declaration order, including `null` for
  absence; a Float column gives no new equality operator to `Float` (X-983, X-984).
- Generated helper names are internal; no spelling or comment grants access to private statement intrinsics.
  An ordinary method remains ordinary checked code (X-985).

## Generated member signatures (LR 16; Platform 5.1)

Notation: `M` is the model, `K` its key type, `Q` an inferred generated query type; `columns` denotes the model's
actual named parameters, not a literal parameter. Every `[C]` below has `where C implements Connection`.
These are signature shapes; use the model's names when writing a call.

| Member | Signature shape | Effects / result rule |
|---|---|---|
| `M.find` | `try func find[C](conn: C, key: K) M?` | `fail`, `io`, `block`, `alloc`; read loan; no row is `null`. |
| `M.where` | `pure func where(columns) Q` | Pure; can allocate; binds equality predicates, no execution; `where()` is unfiltered. |
| `Q.limit` | `pure func limit(self, n: Int<0..>) Q` | Pure; can allocate; zero yields no rows and count zero. |
| `Q.all` | `try func all[C](self, conn: C) List[M]` | `fail`, `io`, `block`, `alloc`; owned rows in key order within the limit. |
| `Q.first` | `try func first[C](self, conn: C) M?` | `fail`, `io`, `block`, `alloc`; at most one row within the limit. |
| `Q.count` | `try func count[C](self, conn: C) Int` | `fail`, `io`, `block`, `alloc`; count within the limit. |
| `M.create` | `try func create[C](conn: editable C, columns) M` | `fail`, `io`, `block`, `alloc`; insert; all columns except a generated key, with each declared default. |
| `M.save` | `try func save[C](self, conn: editable C)` | `fail`, `io`, `block`, `alloc`; writes non-key columns; exactly one affected row, otherwise `Conflict(message: "no row with this key")`. |
| `M.delete` | `try func delete[C](owned self, conn: editable C)` | `fail`, `io`, `block`, `alloc`; `move item.delete(editable conn)` requires exactly one affected row, otherwise the same `Conflict`; consumes the model on success and failure. |
| `M.createTable` | `try func createTable[C](conn: editable C)` | `fail`, `io`, `block`, `alloc`; development and test schema creation or comparison. |

A model key cannot change after construction (`E-DATA-007`; X-992). `save` and `delete` require exactly one affected row; a never-stored value or a row deleted since reading fails with `Conflict(message: "no row with this key")`. `delete` consumes the value even on failure.

`save`, `delete` and `createTable` return `Void`; source omits that result (LR 8.1). No executing member is
`async`; write `or fail`, not `await`. The nominal `Connection` marker requires `Authority`, but the prerequisite
does not infer membership: `Db` and `Tx` qualify; `Database`, `Console`, `Int` and `C implements Authority` alone
do not (`E-TYP-090`, LR 9.5, Platform 5.1, X-986). Correct a connection argument by calling `database.connect()`
or by requiring `C implements Connection`, rather than weakening authority checking.

Ordinary generated value operations are `equals(self, other: M) Bool` and the core `Codec` operations
(`encode`, `decode`, `toText`, `fromText`, `toBytes`, `fromBytes`; LR 6.10). Equality and encoding are pure;
decoding is fallible, and codec operations may allocate. None requires a connection or runs SQL.
The [library reference](library.md#fortisdata) lists the concrete kit declarations.

## Transactions and corrections

| Rule | Required action | Source |
|---|---|---|
| A `Tx` contains `Must` and implements `Abandonable`. | Consume on every normal exit with `move tx.commit() or fail` or `move tx.rollback()`. A dropped live handle is `E-OBL-001`; see [codes](codes.md) and [linear outcomes](10-outcomes.md). | LR 6.12, LR 10.1, LR 12.4; Platform 5.4 |
| Generated members borrow the connection. | `Item.find(tx, id)` reads; `Item.create(editable tx, ...)` writes; neither discharges `tx`. | LR 6.12; Platform 5.1, 5.4 |
| A failure unwinds a live handle through `abandon`. | Roll back; preserve the primary failure, report cleanup failure. A failed commit also consumes and rolls back; a failed rollback makes the connection unusable. | LR 12.4; Platform 5.4 |
| A transaction owns its connection's active work. | Use `tx` while live; any call on its parent `db`, even another `transaction()`, fails `Busy`. | Platform 5.4 |
| WAL and five-second busy timeout. | Handle `Busy`; do not share `Db` or `Tx` between activations. | LR 12.7; Platform 5.2 |
| `save` writes non-key columns; exactly one affected row, otherwise `Conflict(message: "no row with this key")`. | Put a read and its dependent write in one transaction to avoid lost updates between requests. | Platform 5.1 |

Forgotten consumption, rejected by both checkers (LR 6.12, LR 10.1, Platform 5.4):

```fortis
// reject: E-OBL-001
import fortis.data { Db }

try func unfinished(db: Db) {
  let tx = db.transaction() or fail // reject: E-OBL-001
}
```

Accepted shapes: a generic helper loans `tx`; its caller still commits. Explicit rollback needs no `or fail`.
The test executes both transaction functions against SQLite (LR 6.12, LR 14, Platform 5.4).

```fortis
// accept
import fortis.data { Connection, Db }
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem }

export type ItemId = Int<1..>

export model Item {
  table: "items"
  key id: ItemId
  name: String
}

try func insert[C](conn: editable C) Item where C implements Connection {
  return Item.create(editable conn, name: "tea") or fail
}

try func committed(db: Db) Item {
  let mut tx = db.transaction() or fail
  let item = insert(editable tx) or fail
  move tx.commit() or fail
  return item
}

try func cancelled(db: Db) {
  let mut tx = db.transaction() or fail
  let item = insert(editable tx) or fail
  move tx.rollback()
}

test "the row codec is independent of the connection" {
  let item = Item(id: ItemId(1), name: "tea")
  let decoded = Item.fromText(item.toText())
  expect decoded == item
}

test "commit keeps a row and rollback discards one" (files: FileSystem) {
  let database = Sqlite.open(files, "transactions.db")
  let mut db = database.connect()
  Item.createTable(editable db)
  let item = committed(db)
  expect Item.find(db, item.id) == present(copy item)
  cancelled(db)
  expect Item.where().count(db) == 1
}

```

## Rows, schema and failures (Platform 5.1, 5.2, 5.3)

| Boundary | Rule / correction |
|---|---|
| SQLite storage | `STRICT`; integers to `INTEGER`, Float to `REAL`, Bool to 0 or 1, String to `TEXT`, bare enum to canonical variant text with a check, optional to nullable. |
| Value checks | Refuse `UInt64` above `Int64.max` and Float NaN on write; REAL normalises negative zero. On read validate primitive storage, then model codec refinements, nominal identity and enum values; fail `BadRow` naming a bad column. |
| Schema | Call `M.createTable(editable conn)` per model in development/test setup; no `models:` application entry. Create missing tables; never alter existing ones. Compare ordered columns, types, nullability, key, defaults and constraints; mismatch is `BadRow` naming the column. |
| SQL | Statements fixed at check time, identifiers quoted, values bound as engine parameters; property access never runs SQL, no global connection, no lazy loading, no application raw SQL API. |
| `Busy` | `data.busy`, payload `{ message: String }`; timeout or a live transaction on the parent connection. |
| `Conflict` | `data.conflict`, payload `{ message: String }`; unique or foreign-key violation, or no row at the key for save/delete. |
| `BadRow` | `data.bad_row`, payload `{ column: String, message: String }`; invalid row or incompatible schema. |
| `Unavailable` | `data.unavailable`, payload `{ message: String }`; cannot open, read or write, WAL refused, or another engine failure (X-977 revised). |
| HTTP | Map in `failures: { Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 }`; these statuses are application choices. Unmapped failures are 500; problems never expose payload values (Platform 4.1). |

## PostgreSQL (Platform 5.2, 5.3, 5.4; X-1407)

> Preview in 1.1.0: `fortis.data.postgres` may change in a later 1.x release, each change a stability exception naming X-1426 (LR 4.8).

| Boundary | Rule / correction |
|---|---|
| Engine | Fixed by the call that made the `Database`; models, members, migrations and sessions are the same code on both. Each generated member carries one statement per engine (`tests/cases/data/statements.json`). |
| Storage | `bigint`/`integer`/`smallint` by base integer type, `double precision`, `boolean`, `text COLLATE "C"` (code-point order, as SQLite), enum check kept, generated integer key an identity column. A `String` holding U+0000 fails `BadRow` (`invalid String value for PostgreSQL`) before it is sent. A table, column or field name over 63 bytes fails `Unavailable` (`name longer than PostgreSQL's 63 bytes`) on PostgreSQL alone. |
| Failures | By SQLSTATE: unique `Conflict` (`UNIQUE constraint failed`, also for a duplicate primary key), foreign key `Conflict`, not null and check `BadRow` with an empty column, class 22 `BadRow` (`value does not fit its column`), serialisation, deadlock, lock, cancel and too many connections `Busy` (`database is busy`), the rest `Unavailable` (`database unavailable`). No server text is passed on. |
| Transactions | Serialisable: a conflicting transaction fails `Busy` instead of waiting; map `Busy` to 503. A failed statement inside a `Tx` leaves the transaction usable, as on SQLite. |
| Pool and timeouts | At most `poolSize` connections; `connect()` waits 5 s for one, then `Busy` (`no free connection`); 10 s to connect, then `Unavailable`; `lock_timeout` 5 s; the request deadline cancels the running statement. |
| Migrations | One folder: `NNNN_name.sql` for both engines, twins `NNNN_name.postgres.sql` and `NNNN_name.sqlite.sql` where the SQL differs; a plain file beside a twin, or two names for one number, is `MigrationMismatch`. A PostgreSQL file that controls the transaction (`BEGIN`, `COMMIT`, ...), changes the session (`SET`, `RESET`, `DISCARD`), runs a `DO` block, uses `COPY`, holds a `U&` escape or names a kit table (`fortis_migrations`, `fortis_sessions`, `fortis_openid_flows`) is refused `Unavailable` (`migration 0001: BEGIN is not allowed`) before any of it runs: remove the statement, or write the `DO` block's work as plain statements. On SQLite a file that changes a kit table fails `Unavailable` and rolls back. |
| Tests | A test's `Environment` is empty unless the run passes `--env NAME` (`fortis test --env APP__DATABASE_URL`, LR 14); a test's `Network` reaches loopback alone. |

## Deferred forms (Platform 5.1 to 5.5; X-993, revising X-967)

v0.4 supplies numbered SQLite migration files through `Database.migrate`; see [Web apps, by rule](web-apps.md).

- **v1.1:** fenced `sql` blocks (X-145) and `RawSql`/`Sql.raw`.
- **v1.3:** relations and `W-DATA-001`, typed descriptors,
  `filter`, `orderBy`, `offset`, `paginate`, optional-column predicates, timestamps, soft deletion and scopes,
  dirty tracking, `Decimal`/`Timestamp`/`Duration`/`Bytes` columns, savepoints, isolation, `DatabaseOnly`,
  migration classification, old/new compatibility checks and resumable backfills.
- **v1.1 (shipped):** PostgreSQL through `Postgres.open` (section above).
- **v0.5 (shipped):** database operation duration histograms; see [production](production.md).
- **v0.9:** generated model class in `fortis explain`.
- **v1.3:** outbox and saga helpers.

The [guide's deferred-work table](../guide/data.md#what-comes-later) spells out the related member names. Do not
suggest a deferred form as a correction for a v0.3.1 program.
