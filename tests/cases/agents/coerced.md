<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**exec.coerce.http**, edition 1: a web service, the application `Orders` in `exec.coerce.http.app`.

> Platform 4.1, LR 8.5 (X-1413): a package's endpoints, declared in one module, coerce their parameters with another module's coercions, through an imported name and through the module's alias; the head in a third module serves them.

- **Authority:** `main` takes Network and Console. The routes that are methods of the state reach only what the state `Shop` holds: no authority. The other routes are free functions: they reach no state.
- **Routes:** 3, none with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
- **Errors:** 1, in `src/orders.ft`.
- **Modules:** 3. **Dependencies:** none beyond `fortis`.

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
| `POST /orders` | `Shop.place` | anyone | body `OrderForm → Order` | 201 `String` | none |
| `GET /orders` | `Shop.list` | anyone | query `page: Int<1..100>? → Int<1..100>` | 200 `String` | none |
| `GET /double/{n}` | `double` | anyone | path `n: Int<1..50> → Int<2..100>` | 200 `String` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Boundaries

| Where | Parameter | Arrives as | The body gets | Coercion | Fails |
|---|---|---|---|---|---|
| `POST /orders` | `order` | body `OrderForm` | `Order` | `orderOf` | open |
| `GET /orders` | `page` | query `Int<1..100>?` | `Int<1..100>` | `pageOf` | none |
| `GET /double/{n}` | `n` | path `Int<1..50>` | `Int<2..100>` | `doubled` | none |

A route's coercion runs after the request is read and before the handler; its failure answers 422 with its code and the parameter's name, unless `failures:` maps it.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `shop.unknown_item` | `UnknownItem` (in `exec.coerce.http.orders`) | none | The wire model and its coercion, in a module of their own (Platform 4.1, LR 8.5; X-1413). |

### Modules

| Module | Authority | Says |
|---|---|---|
| `exec.coerce.http.app` | `main`: Network, Console | Platform 4.1, LR 8.5 (X-1413): a package's endpoints, declared in one module, coerce their parameters with another module's coercions, through an imported name and through the module's alias; the… |
| `exec.coerce.http.orders` | none | none |
| `exec.coerce.http.shop` | none | The service's endpoints, whose parameters another module's coercions coerce (Platform 4.1, LR 8.5; X-1413). |

### Metrics

`/metrics` serves the host's request families; the head counts no observation schema of its own. Every family, label and value: `fortis metrics --definitions .`.

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
