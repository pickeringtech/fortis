<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**telemetry.jobs**, edition 1: a web service, the application `Orders` in `telemetry.jobs.main`.

> A service with jobs and schedules (Platform 5.5; X-1410), served by the telemetry definition's truth check (conformance/tools/telemetry_definition_check.py) on every backend: an order enqueues a receipt, which is sent, or refused and retried an hour later, so a stop finds it waiting and drops it; a schedule runs every second; another runs nightly.

- **Authority:** `main` takes Network, Clock, Environment and FileSystem. The routes and jobs reach only what the state `Shop` holds: no authority.
- **Routes:** 1, none with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`. **Jobs:** 1 job and 2 schedules.
- **Errors:** 1, in `src/main.ft`.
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
| `POST /orders` | `Shop.placeOrder` | anyone | `receipts: Queue[SendReceipt]`, body `order: Int<1..>` | 201 `Int` | `job.full` 503 |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Jobs

| Job | Runs | Payload | Retry | Fails |
|---|---|---|---|---|
| `Shop.sendReceipt` | when enqueued: `POST /orders` | `SendReceipt` | `{ attempts: 2, backoff: 1h, maxBackoff: 1h }`: 2 attempts, 1h apart | `MailRefused` |
| `Shop.tick` | every 1s, UTC | none | 1 attempt | none |
| `Shop.purge` | cron `0 3 * * *`, UTC | none | 1 attempt | none |

A run acts for no caller and takes no capability: it reaches what the state holds. Waiting runs are kept in memory: a stop drops them, with one `job.dropped` record per job. Tests drive runs with `server.runJobs()` and `server.advance(by:)`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `mail.refused` | `MailRefused` (in `telemetry.jobs.main`) | none | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `telemetry.jobs.main` | `main`: Network, Clock, Environment, FileSystem | A service with jobs and schedules (Platform 5.5; X-1410), served by the telemetry definition's truth check (conformance/tools/telemetry_definition_check.py) on every backend: an order enqueues a… |

### Metrics

`/metrics` serves the host's request and job families; the head counts no observation schema of its own. Every family, label and value: `fortis metrics --definitions .`.

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
