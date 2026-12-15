<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**openapi.auth**, edition 1: a web service, the application `Counting` in `openapi.auth.main`.

> The OpenAPI document's schemes (Platform 4.4, 8.2; X-1409): a bearer token and an API key whose header is a `const`, combined; the key holds a scope, which an endpoint's `scopes:` lists in its security requirement (X-1417). `fortis openapi` writes tests/cases/openapi/documents/openapi.auth.json from it.

- **Authority:** `main` takes Network, Environment and FileSystem. The routes reach only what the state `Counter` holds: no authority.
- **Callers:** `Caller` (the head's `caller:`), with a bearer token, or with an API key in the header `X-Service-Key`.
- **Routes:** 4, 3 with `auth:` or `scopes:`.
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
| `GET /count` | `Counter.count` | `Access.Read`, caller `Caller` | nothing | 200 `Int<0..1000>` | none |
| `POST /count` | `Counter.add` | `Access.Write`, caller `Caller` | body `by: Int<1..10>` | 200 `Int` | none |
| `GET /open` | `Counter.open` | anyone | nothing | 200 `Bool` | none |
| `GET /scoped` | `Counter.scoped` | scopes `count:read`, caller `Caller` | nothing | 200 `Int<1..>` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. A route with `auth:` or `scopes:` answers 401 without a caller (303 to the sign-in page with a session authenticator that names one) and 403 when the rule refuses the caller or the caller lacks a scope. The whole contract: `fortis openapi .`.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `keys.missing` | `MissingKey` (in `openapi.auth.main`) | none | none |

### Modules

| Module | Authority | Says |
|---|---|---|
| `openapi.auth.main` | `main`: Network, Environment, FileSystem | The OpenAPI document's schemes (Platform 4.4, 8.2; X-1409): a bearer token and an API key whose header is a `const`, combined; the key holds a scope, which an endpoint's `scopes:` lists in its… |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
