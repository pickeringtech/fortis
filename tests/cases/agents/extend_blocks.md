<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.ext**, edition 1: a program. Its entry is `main` in `fixture.ext.main`, which takes the console and the file system.

> A program whose helper module declares an `extend` block that takes the file system.

- **Authority:** `fixture.ext.main` takes Console and FileSystem. What the `extend` blocks of `fixture.ext.helper` take is not stated: no card describes their methods.
- **Errors:** none: no module exports an error.
- **Modules:** 2. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run .`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.ext.helper` | not stated: no card describes its `extend` blocks' methods | none |
| `fixture.ext.main` | `main`: Console, FileSystem | A program whose helper module declares an `extend` block that takes the file system. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
