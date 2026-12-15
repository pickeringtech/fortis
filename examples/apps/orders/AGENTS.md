# Working in this package

The orders batch job, one of the repository's example applications. [Their page](../README.md#orders) says how to
run it and what it prints.

<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**shop.orders**, edition 1: a program; it exports `shop.orders.orders` and `shop.orders.pricing`. Its entry is `main` in `shop.orders.main`, which takes the file system and the console.

> The orders batch job: reads one canonical-text order per line from orders.txt through the FileSystem capability, processes each, and prints a summary.

- **Authority:** only `shop.orders.main` takes any: FileSystem and Console. The other 2 modules take none.
- **Errors:** 1, in `src/pricing.ft`.
- **Modules:** 3. **Dependencies:** none beyond `fortis`.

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
| `pricing.invalid` | `InvalidPrice` (in `shop.orders.pricing`) | `quantity: Int` | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `shop.orders.main` | `main`: FileSystem, Console | The orders batch job: reads one canonical-text order per line from orders.txt through the FileSystem capability, processes each, and prints a summary. |
| `shop.orders.orders` (exported) | none | Orders as typed records decoded from the canonical text codec. |
| `shop.orders.pricing` (exported) | none | Prices in exact money arithmetic. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
