# starter

A web app in [Fortis](https://fortis.picktech.co.uk). A person creates an account, signs in with a password, and reads
the notes and adds to them, which a SQLite database keeps. The server renders each page and checks each form: a form
that is not valid comes back with a message at each field that is wrong. It also runs the commands of a command-line
program.

| File | What it holds |
|---|---|
| `src/service.ft` | the pages' endpoints, accounts, sign-in with cookie sessions, and `/health`, `/ready` and `/metrics` |
| `src/pages.ft` | the pages, and the forms on them |
| `src/notes.ft` | the model `Note`, a row of the table `notes`, and `openDatabase`, which applies the migrations |
| `migrations/` | the migrations, applied in the order of their numbers: never change one that has been applied |
| `src/commands.ft` | the commands, such as `fortis run . hello Ada` |
| `src/errors.ft` | the errors the package exports, each with the `code` its callers match on |
| `src/main.ft` | the entry: it runs the command it is given, or else serves the app |

It signs its session cookies with a key that it reads from `.env`, a file that only you may read, and that git leaves
out:

```sh
fortis test .
(umask 077 && echo "APP__SESSION_KEY=$(openssl rand -hex 32)" > .env)
FORTIS_DEV_ROOT=. fortis run .
```

Then open <http://localhost:8080>. `FORTIS_DEV_ROOT=.` gives the program this folder as its file system, so it reads
`.env` and `migrations/` here and keeps its data in `notes.db`. Its cookies are `Secure`, so anywhere but this machine
serve it over HTTPS. `fortis build .` makes it an executable, `build/bin/starter`, which also needs `FORTIS_DEV_ROOT`.
[Build web apps](https://fortis.picktech.co.uk/docs/guide/web-apps.html) explains pages, forms, sessions and CSRF.
[AGENTS.md](AGENTS.md) tells an AI agent how to work here and what this package is.
