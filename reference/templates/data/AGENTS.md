# Working in this package

This is a [Fortis](https://fortis.picktech.co.uk) package: `project.yaml` describes it, `src/` is the program, and a test stands beside
the code it tests or in `tests/`. People review every change, so make it small and easy to read.

Read the part generated from the code, below, before you change anything. After each change, run its **Commands**, until
the first prints nothing and every test passes. When `fortis agents --check .` says that part is out of date, finish your
change and ask the person to run `fortis agents --write .`: it rewrites part of this file, so do not run it yourself.

## Read

Use `fortis view`, not `cat` or `grep`: it reads the code as the compiler does.

| To | Run |
|---|---|
| list every declaration | `fortis view --decls src` |
| read one of them | `fortis view --symbol main src` |
| see what one takes, does and fails with | `fortis view --card main` |
| find each place that can fail | `fortis view --query or-fail src` (`--queries` lists the others) |
| see what your change does to callers | `fortis review HEAD`, in a git repository |

## Fix a record

`check` writes one JSON record for each thing it finds.

1. If the record has a `correction`, make that edit.
2. If not, look up its `code`, which is explained with its correction:
   `curl -s https://fortis.picktech.co.uk/docs/agent/codes.md | grep E-OWN-001`.
3. A `status` of `unproved` asks for a check or a narrower type. It does not say that the code is wrong.

## Errors

The errors this package exports are in `src/errors.ft`: declare a new one there, with its `code`, and import it in the
module that fails with it. Name the standard library's failures by their kinds, `is NumericOverflow` or `fails
FsNotFound`, rather than compare `e.code` with a string.

## Do not

- remove an `expect`, or change what it expects, to make a test pass;
- drop `pure` or a type's range, or discard a failure, to make a check pass;
- change the `code` of an `error` that is in use, because callers and logs rely on it.

## Grow it

This package started as a command-line program and has grown a SQLite database and a JSON service. When a request
needs pages, forms or sign-in, ask the person to run this in its folder: it writes files of its own, so do not run it
yourself.

| Command for the person | What it adds |
|---|---|
| `fortis new --upgrade --app` | a web app in place of the JSON service: pages (`src/pages.ft`), forms, password sign-in |

It writes only what it adds or changes. It replaces `src/main.ft`, `src/service.ft`, `tests/service.ft`, `README.md`
and this file, so keep your code in the other modules: `src/commands.ft`, `src/notes.ft`, the migrations and the modules
you add stay as they are. If a file it would replace has been changed, it writes nothing and lists the files in the
way.

The language by rule, written for agents: <https://fortis.picktech.co.uk/docs/agent/README.md>.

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
