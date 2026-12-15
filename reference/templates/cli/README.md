# starter

A command-line program in [Fortis](https://fortis.picktech.co.uk). Its commands are in `src/commands.ft`, and
`src/main.ft` hands them the command line.

| To | Run |
|---|---|
| test it | `fortis test .` |
| run a command | `fortis run . hello Ada` or `fortis run . sum 2 3` |
| list its commands | `fortis run . help` |
| make it an executable | `fortis build .`, which writes `build/bin/starter` |

A command that fails, such as `fortis run . sum 2 three`, writes one report to standard error and ends the program
with exit status 1.

It can grow, in this folder: `fortis new --upgrade --data` gives it a SQLite database and serves it as JSON, and
`fortis new --upgrade --app` makes it a web app with pages and sign-in. Each writes only what it adds or changes, and
never over a file you have changed. Keep your code out of `src/main.ft`, which they replace; they add an error to
`src/errors.ft` too.

[The tour](https://fortis.picktech.co.uk/docs/guide/tour.html) explains the language. [AGENTS.md](AGENTS.md) tells an AI agent how
to work here and what this package is.
