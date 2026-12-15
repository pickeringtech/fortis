<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.authrule**, edition 1: a web service, the application `App` in `fixture.authrule.main`.

> Routes whose `auth:` rules take arguments: an enum variant's and a class's.

- **Authority:** `main` takes Network and Clock. The routes reach only what the state `Svc` holds: no authority.
- **Callers:** `Caller` (the head's `caller:`), with a bearer token.
- **Routes:** 2, all with `auth:`.
- **Errors:** none: no module exports an error.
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
| `GET /a` | `Svc.a` | `Rule.Role("admin")`, caller `Caller` | nothing | 200 `Int` | none |
| `GET /b` | `Svc.b` | `NeedRole(want:"ops")`, caller `Caller` | nothing | 200 `Int` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. A route with `auth:` answers 401 without a caller (303 to the sign-in page with a session authenticator that names one) and 403 when the rule refuses the caller. The whole contract: `fortis openapi .`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.authrule.main` | `main`: Network, Clock | Routes whose `auth:` rules take arguments: an enum variant's and a class's. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
