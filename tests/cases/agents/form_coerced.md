<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.formco**, edition 1: a web service, the application `App` in `fixture.formco.main`.

> A route whose form a coercion turns into another type.

- **Authority:** `main` takes Network and Clock. The routes reach only what the state `Svc` holds: no authority.
- **Routes:** 1, none with `auth:`.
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

### Routes

| Route | Handler | Access | Takes | Answers | `failures:` |
|---|---|---|---|---|---|
| `POST /f` | `Svc.f` | anyone | form `Raw → Clean` | 200 `Int` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi .`.

### Boundaries

| Where | Parameter | Arrives as | The body gets | Coercion | Fails |
|---|---|---|---|---|---|
| `POST /f` | `c` | body `Form[Raw]` | `Clean` | `toClean` | `Bad` |

A route's coercion runs after the request is read and before the handler; its failure answers 422 with its code and the parameter's name, unless `failures:` maps it.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `fixture.bad` | `Bad` (in `fixture.formco.main`) | none | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.formco.main` | `main`: Network, Clock | A route whose form a coercion turns into another type. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
