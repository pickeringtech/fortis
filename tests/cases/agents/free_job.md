<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.free**, edition 1: a web service, the application `App` in `fixture.free.main`.

> A state that holds the console, and a schedule that is a free function, which reaches no state.

- **Authority:** `main` takes Network, Clock and Console. The routes and jobs that are methods of the state reach what the state `Shop` holds: Console (`self.out`). The other routes and jobs are free functions: they reach no state.
- **Routes:** 1, none with `auth:`. **Jobs:** 1 schedule.
- **Errors:** none: no module exports an error.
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
| `GET /` | `Shop.home` | anyone | nothing | 200 `Int` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Jobs

| Job | Runs | Payload | Retry | Fails |
|---|---|---|---|---|
| `hourly` | every 1h, UTC | none | 1 attempt | none |

A run acts for no caller and takes no capability: a free function reaches no state. Waiting runs are kept in memory: a stop drops them, with one `job.dropped` record per job. Tests drive runs with `server.runJobs()` and `server.advance(by:)`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.free.main` | `main`: Network, Clock, Console; `Shop` holds Console | A state that holds the console, and a schedule that is a free function, which reaches no state. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
