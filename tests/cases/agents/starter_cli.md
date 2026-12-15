<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**starter**, edition 1: a program. Its entry is `main` in `starter.main`, which takes the console and the command line.

> The entry: it hands the command line to `run`. `fortis new --upgrade` replaces this file as the package grows, so keep your own code in the other modules.

- **Authority:** `starter.commands` takes Console; `starter.main` takes Console. The other module takes none.
- **Errors:** 1, in `src/errors.ft`.
- **Modules:** 3. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run . -- ARGUMENTS`: `main` takes the command line.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `cli.unknown_command` | `UnknownCommand` | `name: String` | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `starter.commands` | functions take Console | The program's commands: `fortis run . hello Ada` greets Ada, `fortis run . sum 2 3` adds numbers up, and `fortis run . help` lists them. |
| `starter.errors` | none | The errors this package exports, each with the stable `code` that callers, tests and logs match on. |
| `starter.main` | `main`: Console | The entry: it hands the command line to `run`. `fortis new --upgrade` replaces this file as the package grows, so keep your own code in the other modules. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
