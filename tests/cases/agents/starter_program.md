<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**starter**, edition 1: a program. Its entry is `main` in `starter.main`, which takes the console and the command line.

> Greets whoever you name: `fortis run . Ada`.

- **Authority:** only `starter.main` takes any: Console. The other module takes none.
- **Errors:** none: no module exports an error.
- **Modules:** 2. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run . -- ARGUMENTS`: `main` takes the command line.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `starter.errors` | none | The errors this package exports go here, each an `error` declaration with the stable `code` that callers, tests and logs match on: a package keeps them in src/errors.ft, and a module that fails with… |
| `starter.main` | `main`: Console | Greets whoever you name: `fortis run . Ada`. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
