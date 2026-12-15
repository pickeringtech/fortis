<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.shadow**, edition 1: a web service, the application `App` in `fixture.shadow.main`.

> A head whose state is another module's `Shop`, beside a class of the same name that holds other authority.

- **Authority:** `main` takes Network, Clock and Console. The routes reach what the state `billing.Shop` holds: Console (`self.out`).
- **Routes:** 1, none with `auth:`.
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

### Routes

| Route | Handler | Access | Takes | Answers | `failures:` |
|---|---|---|---|---|---|
| `GET /n` | `Shop.n` | anyone | nothing | 200 `Int` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.shadow.billing` | `Shop` holds Console | none |
| `fixture.shadow.main` | `main`: Network, Clock, Console; `Shop` holds FileSystem | A head whose state is another module's `Shop`, beside a class of the same name that holds other authority. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
