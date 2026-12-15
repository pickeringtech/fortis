<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.pipes**, edition 1: a program. Its entry is `main` in `fixture.pipes.main`, which takes the console.

> A program whose error's code holds a `|`, which a table cell escapes.

- **Authority:** only `fixture.pipes.main` takes any: Console.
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

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `bad\|pipe` | `PipeErr` (in `fixture.pipes.main`) | none | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.pipes.main` | `main`: Console | A program whose error's code holds a `\|`, which a table cell escapes. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
