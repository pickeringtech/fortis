<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.jobco**, edition 1: a web service, the application `App` in `fixture.jobco.main`.

> A job whose payload a coercion turns into another type.

- **Authority:** `main` takes Network and Clock. The routes and jobs reach only what the state `Svc` holds: no authority.
- **Routes:** 1, none with `auth:`. **Jobs:** 1 job.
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
| `POST /send` | `Svc.send` | anyone | `q: Queue[RawMsg]`, body `id: Int` | 204 | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Boundaries

| Where | Parameter | Arrives as | The body gets | Coercion | Fails |
|---|---|---|---|---|---|
| `Svc.handle` | `msg` | payload `RawMsg` | `CleanMsg` | `cleanMsg` | `BadId` |

A job's coercion runs when its run starts, on the payload the queue carries; its failure is the run's.

### Jobs

| Job | Runs | Payload | Retry | Fails |
|---|---|---|---|---|
| `Svc.handle` | when enqueued: `POST /send` | `RawMsg` | 1 attempt | `BadId` |

A run acts for no caller and takes no capability: it reaches what the state holds. Waiting runs are kept in memory: a stop drops them, with one `job.dropped` record per job. Tests drive runs with `server.runJobs()` and `server.advance(by:)`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `fixture.bad_id` | `BadId` (in `fixture.jobco.main`) | none | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.jobco.main` | `main`: Network, Clock | A job whose payload a coercion turns into another type. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
