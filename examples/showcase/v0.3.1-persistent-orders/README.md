# Persistent orders

The v0.3.0 orders service with stock and orders in SQLite (v0.3.1 R11, R12; X-980). Authentication,
authorisation, configuration, request logs and metrics keep the earlier service's shape. `src/main.ft` declares
both models and the handlers that query them, avoiding the cross-module refusal D-1201. Request bodies and
errors remain in `src/orders.ft`.

`main` opens the configured `databasePath` through `FileSystem` and calls `createTable` per model before
starting the host. This is development/test setup, not a migration system. It never seeds or resets rows on
restart. `OrderBook` holds the `Database`; each handler connects, and placing an order reads stock, decrements
it and inserts the order in one transaction before `move tx.commit()`. The name is the stock row's key, keeping
v0.3.0's order request body. Order IDs are database-generated. All four data errors are mapped in `failures:`;
`databaseUp` calls `reachable()` and is named in `readiness:` (Platform 5).

Run these commands from the toolchain checkout root (D-1202 affects interpreter/VM commands from elsewhere):

```sh
bin/fortis check examples/showcase/v0.3.1-persistent-orders
compiler/target/release/fortisc check examples/showcase/v0.3.1-persistent-orders
bin/fortis test examples/showcase/v0.3.1-persistent-orders
compiler/target/release/fortisc test examples/showcase/v0.3.1-persistent-orders
compiler/target/release/fortisc native examples/showcase/v0.3.1-persistent-orders --tests
python3 -I conformance/tools/data_service_check.py --json
```

The Fortis tests send real loopback requests: create and read rows, reject an order without changing stock or
order count, restart the server on the same file, and corrupt the database file to make `/ready` return 503.
Every test gets its own temporary filesystem. The gate's `showcase` step runs these tests on all three runners.

The same gate step enforces `checks.json` through `data_service_check.py`, using each backend's real `main`.
It sends 24 concurrent orders, reads every created order back, checks exactly 26 units and 25 orders remain,
stops the process and starts another on the same file, and replaces the database path with a directory to
check failed readiness and the mapped `data.unavailable` response. Fortis's portable test API supplies a
synchronous HTTP client and an in-process server; simultaneous clients and a process restart are checked by
this external harness on all three runners. The harness also writes a negative stock row with Python's
SQLite API and runs `evidence/external-row.ft`, which must fail the read with `BadRow` naming `stock`.

To serve locally, set the same JWT public key as the old showcase and an API key, then run in an isolated data
root. The public key in `checks.json` is test material, not a deployment identity.

```sh
export APP__JWT_KEY="$(python3 -c 'import json; print(json.load(open("examples/showcase/v0.3.1-persistent-orders/checks.json"))["jwtKey"])')"
export APP__API_KEY=change-me
mkdir -p build/orders-data
export FORTIS_DEV_ROOT="$PWD/build/orders-data"
timeout 1h bin/fortis run examples/showcase/v0.3.1-persistent-orders
```

From another terminal with the same API key, create stock and place an order:

```sh
curl -s -H "X-Api-Key: $APP__API_KEY" -H 'Content-Type: application/json' -d '{"name":"tea","stock":10}' localhost:8080/items
curl -s -H "X-Api-Key: $APP__API_KEY" -H 'Content-Type: application/json' -d '{"item":"tea","quantity":2}' localhost:8080/orders
curl -s -H "X-Api-Key: $APP__API_KEY" localhost:8080/items/tea
curl -s localhost:8080/ready
```
