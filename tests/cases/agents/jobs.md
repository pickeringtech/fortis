<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**exec.jobs**, edition 1: a web service, the application `Orders` in `exec.jobs.app`.

> Jobs and schedules (Platform 5.5; v1.1, X-1410), every form of the design's examples in one service: a request that enqueues (and a queue that is full), a job that is refused, an hourly-style schedule that enqueues a job retried as its `retry:` says, a nightly cron, a weekday cron that enqueues one job per watcher, and an async schedule with a deadline whose run logs through its `TaskContext`.

- **Authority:** `main` takes Network, Clock and Console. The routes and jobs reach only what the state `Shop` holds: no authority.
- **Routes:** 1, none with `auth:`. **Jobs:** 3 jobs and 4 schedules.
- **Errors:** 2, in `src/app.ft`.
- **Modules:** 1. **Dependencies:** none beyond `fortis`.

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
| `POST /orders` | `Shop.placeOrder` | anyone | `receipts: Queue[SendReceipt]`, `request`, body `order: Int<1..>` | 201 `Int` | `job.full` 503 |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Jobs

| Job | Runs | Payload | Retry | Fails |
|---|---|---|---|---|
| `Shop.sendReceipt` | when enqueued: `POST /orders` | `SendReceipt` | 1 attempt | `MailRefused` |
| `Shop.restock` | every 6h, UTC | none | 1 attempt | open |
| `Shop.reorder` | when enqueued: `Shop.restock` | `Reorder` | `{ attempts: 3 }`: 3 attempts, the wait doubling from 1s | `WarehouseDown` |
| `Shop.purge` | cron `0 3 * * *`, UTC | none | 1 attempt | none |
| `Shop.digest` | cron `30 7 * * MON-FRI`, UTC | none | 1 attempt | open |
| `Shop.sendDigest` | when enqueued: `Shop.digest` | `Digest` | 1 attempt | none |
| `Shop.refresh` | every 2h, UTC | none | 1 attempt | none |

A run acts for no caller and takes no capability: it reaches what the state holds. Waiting runs are kept in memory: a stop drops them, with one `job.dropped` record per job. Tests drive runs with `server.runJobs()` and `server.advance(by:)`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `mail.refused` | `MailRefused` (in `exec.jobs.app`) | none | none |
| `warehouse.down` | `WarehouseDown` (in `exec.jobs.app`) | none | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `exec.jobs.app` | `main`: Network, Clock, Console | Jobs and schedules (Platform 5.5; v1.1, X-1410), every form of the design's examples in one service: a request that enqueues (and a queue that is full), a job that is refused, an hourly-style… |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
