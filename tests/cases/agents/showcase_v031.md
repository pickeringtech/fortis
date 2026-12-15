<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**showcase.persistent**, edition 1: a web service, the application `Orders` in `showcase.persistent.main`; it exports `showcase.persistent.access`, `showcase.persistent.orders` and `showcase.persistent.settings`.

> Persistent orders: the v0.3.0 service with models and a transaction per order.

- **Authority:** `main` takes Network, Clock, Environment and FileSystem. The routes reach what the state `OrderBook` holds: Database (`self.database`).
- **Callers:** `Caller` (the head's `caller:`), with a JWT bearer token, or with an API key in the header `X-Api-Key`.
- **Routes:** 5, all with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
- **Errors:** 5, in `src/access.ft` and `src/orders.ft`.
- **Modules:** 4. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run .`.

### Routes

| Route | Handler | Access | Takes | Answers | `failures:` |
|---|---|---|---|---|---|
| `GET /orders/{id}` | `OrderBook.getOrder` | `OrderAccess.Read`, caller `Caller` | path `id: Int<1..>` | 200 `Order` | `NoSuchOrder` 404, `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `GET /orders` | `OrderBook.countOrders` | `OrderAccess.Read`, caller `Caller` | nothing | 200 `OrderCount` | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `POST /orders` | `OrderBook.placeOrder` | `OrderAccess.Write`, caller `Caller` | `request`, body `NewOrder` | 201 `Order` | `TooMany` 422, `NoSuchItem` 404, `OutOfStock` 409, `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `GET /items/{name}` | `OrderBook.getItem` | `OrderAccess.Read`, caller `Caller` | path `name: String<scalars: 1..40>` | 200 `Item` | `NoSuchItem` 404, `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `POST /items` | `OrderBook.addItem` | `OrderAccess.Write`, caller `Caller` | body `NewItem` | 201 `Item` | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. A route with `auth:` answers 401 without a caller (303 to the sign-in page with a session authenticator that names one) and 403 when the rule refuses the caller. The whole contract: `fortis openapi .`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `orders.bad_subject` | `BadSubject` (in `showcase.persistent.access`) | none | none |
| `orders.no_such_order` | `NoSuchOrder` (in `showcase.persistent.orders`) | `id: Int` | none |
| `orders.too_many` | `TooMany` (in `showcase.persistent.orders`) | `limit: Int` | none |
| `orders.no_such_item` | `NoSuchItem` (in `showcase.persistent.orders`) | `name: String` | none |
| `orders.out_of_stock` | `OutOfStock` (in `showcase.persistent.orders`) | `name: String` | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `showcase.persistent.access` (exported) | none | Who calls the service, and what each endpoint lets them do (v0.3 R19, R20). |
| `showcase.persistent.main` | `main`: Network, Clock, Environment, FileSystem; other functions take Database; `OrderBook` holds Database | Persistent orders: the v0.3.0 service with models and a transaction per order. |
| `showcase.persistent.orders` (exported) | none | What the service reads and writes: the body of `POST /orders`, the order it answers with, and the failures an endpoint maps to statuses (v0.3 R5, R7). |
| `showcase.persistent.settings` (exported) | functions take FileSystem | What the service is configured with (v0.3 R8, R9, X-942). `main` loads `OrdersConfig` with `Config.load` from its layers, each over the one before: the field initialisers, config/base.yaml,… |

### Metrics

`/metrics` is served (`operations`). The head's `metrics:` counts:

| Schema | Family | Labels |
|---|---|---|
| `OrderPlaced` v1 | `order_placed_total` | `large: Bool` |

Every family, label and value: `fortis metrics --definitions .`.

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
