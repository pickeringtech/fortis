<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.deparch**, edition 1: a program. Its entry is `main` in `fixture.deparch.main`, which takes the console and the file system.

> A checked architecture whose port and adapter two dependencies declare.

- **Authority:** only `fixture.deparch.main` takes any: Console and FileSystem. The other 3 modules take none.
- **Errors:** none: no module exports an error.
- **Architecture:** hexagonal, checked.
- **Modules:** 4. **Dependencies:** `dep_port` 1.0.0, `dep_ad` 1.0.0.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
fortis lock --check .
```

Run it with `fortis run .`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.deparch.adapters` | none | none |
| `fixture.deparch.application` | none | none |
| `fixture.deparch.domain` | none | none |
| `fixture.deparch.main` | `main`: Console, FileSystem | A checked architecture whose port and adapter two dependencies declare. |

### Architecture

| Layer | Modules | Authority |
|---|---|---|
| domain | `dep_port.ports` (from `dep_port`), `fixture.deparch.domain` | none |
| application | `fixture.deparch.application` | none |
| adapters | `dep_ad.impls` (from `dep_ad`), `fixture.deparch.adapters` | `dep_ad.impls` holds FileSystem |
| root | `fixture.deparch.main` | `main`: Console, FileSystem |

`Repo` (`dep_port.ports`) is implemented by `FsRepo` (`dep_ad.impls`).

`fortis check` refuses an import outward (E-ARC-001), a kit in an inner layer (E-ARC-002) and authority in an inner layer (E-ARC-003).

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
