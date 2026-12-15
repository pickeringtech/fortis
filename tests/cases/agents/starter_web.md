<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**starter**, edition 1: a web service, the application `NotesService` in `starter.main`.

> A small web service: it keeps notes in memory and serves them as JSON.

- **Authority:** `main` takes Network, Clock, Environment and FileSystem. The routes reach only what the state `Notes` holds: no authority.
- **Routes:** 2, none with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
- **Errors:** 1, in `src/errors.ft`.
- **Modules:** 2. **Dependencies:** none beyond `fortis`.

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
| `POST /notes` | `Notes.add` | anyone | body `NewNote` | 201 `Note` | none |
| `GET /notes/{id}` | `Notes.find` | anyone | path `id: Int<1..>` | 200 `Note` | `NoSuchNote` 404 |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `notes.no_such_note` | `NoSuchNote` | `id: Int` | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `starter.errors` | none | The errors this package exports, each with the stable `code` that callers, tests and logs match on. |
| `starter.main` | `main`: Network, Clock, Environment, FileSystem | A small web service: it keeps notes in memory and serves them as JSON. |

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
