<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**orders**, edition 1: a program. Its entry is `main` in `orders.main`, which takes the console and the file system.

> (no documentation: src/main.ft has no // run at its top)

- **Authority:** `orders.adapters` takes Database and holds Database; `orders.main` takes Console and FileSystem. The other 2 modules take none.
- **Errors:** none: no module exports an error.
- **Architecture:** hexagonal, checked.
- **Modules:** 4. **Dependencies:** `pricing` 1.0.0.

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
| `orders.adapters` | functions take Database; `DatabaseOrders` holds Database | none |
| `orders.application` | none | none |
| `orders.domain` | none | none |
| `orders.main` | `main`: Console, FileSystem | none |

### Architecture

| Layer | Modules | Authority |
|---|---|---|
| domain | `orders.domain`, `pricing.prices` (from `pricing`) | none |
| application | `orders.application` | none |
| adapters | `orders.adapters` | `orders.adapters` holds Database, Db |
| root | `orders.main` | `main`: Console, FileSystem |

`OrderStore` (`orders.domain`) is implemented by `DatabaseOrders` (`orders.adapters`).

`fortis check` refuses an import outward (E-ARC-001), a kit in an inner layer (E-ARC-002) and authority in an inner layer (E-ARC-003).

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
