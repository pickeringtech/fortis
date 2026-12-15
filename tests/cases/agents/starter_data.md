<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**starter**, edition 1: a web service, the application `NotesService` in `starter.service`.

> The entry.

- **Authority:** `main` takes Console, Network, Clock, Environment and FileSystem. The routes reach what the state `Notes` holds: Database (`self.database`).
- **Routes:** 2, none with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
- **Errors:** 2, in `src/errors.ft`.
- **Modules:** 5. **Dependencies:** none beyond `fortis`.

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
| `POST /notes` | `Notes.add` | anyone | body `NewNote` | 201 `Note` | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `GET /notes/{id}` | `Notes.find` | anyone | path `id: Int<1..>` | 200 `Note` | `NoSuchNote` 404, `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `cli.unknown_command` | `UnknownCommand` | `name: String` | none |
| `notes.no_such_note` | `NoSuchNote` | `id: Int` | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `starter.commands` | functions take Console | The program's commands: `fortis run . hello Ada` greets Ada, `fortis run . sum 2 3` adds numbers up, and `fortis run . help` lists them. |
| `starter.errors` | none | The errors this package exports, each with the stable `code` that callers, tests and logs match on. |
| `starter.main` | `main`: Console, Network, Clock, Environment, FileSystem | The entry. |
| `starter.notes` | functions take FileSystem | The notes, kept in a SQLite database: the model, whose typed reads and writes the service makes, and the database that `openDatabase` opens and migrates. |
| `starter.service` | functions take Database; `Notes` holds Database | The JSON service: each request reads or writes the notes through the model, on a connection of its own. |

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
