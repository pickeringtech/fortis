# starter

A web service in [Fortis](https://fortis.picktech.co.uk) that keeps notes in a SQLite database and serves them as JSON.
It also runs the commands of a command-line program.

| File | What it holds |
|---|---|
| `src/notes.ft` | the model `Note`, a row of the table `notes`, and `openDatabase`, which makes the table and applies the migrations |
| `migrations/0001_notes_by_text.sql` | the first migration: no two notes have the same text |
| `src/service.ft` | the JSON endpoints, which read and write through the model, and `/health`, `/ready` and `/metrics` |
| `src/commands.ft` | the commands, such as `fortis run . hello Ada` |
| `src/errors.ft` | the errors the package exports, each with the `code` its callers match on |
| `src/main.ft` | the entry: it runs the command it is given, or else serves the notes |

```sh
fortis test .
FORTIS_DEV_ROOT=. fortis run .
```

Then, in another terminal:

```sh
curl -H 'Content-Type: application/json' -d '{"text": "Buy milk"}' localhost:8080/notes
curl localhost:8080/notes/1
curl localhost:8080/ready
```

`FORTIS_DEV_ROOT=.` gives the program this folder as its file system, so it reads `migrations/` here and keeps its
notes in `notes.db` from one run to the next. Without it the program has an empty folder of its own, and stops because
it finds no migration. `fortis build .` makes it an executable, `build/bin/starter`, which also needs `FORTIS_DEV_ROOT`. A new migration is the
next number in `migrations/`: never change one that has been applied. `fortis new --upgrade --app` makes it a web app
with pages and sign-in in place of the JSON endpoints, and never writes over a file you have changed.
[Keep a service's data](https://fortis.picktech.co.uk/docs/guide/data.html) explains models, and [Build web apps](https://fortis.picktech.co.uk/docs/guide/web-apps.html)
migrations. [AGENTS.md](AGENTS.md) tells an AI agent how to work here and what this package is.
