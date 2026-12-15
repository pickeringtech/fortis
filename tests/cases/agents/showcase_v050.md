<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**showcase.shop**, edition 1: a web app, the application `Shop` in `showcase.shop.main`; it exports `showcase.shop.main`.

> The v0.5 shop: the browser flow with production limits, observation and readiness.

- **Authority:** `main` takes Network, Clock, Environment and FileSystem. The routes reach what the state `Store` holds: Database (`self.database`).
- **Callers:** `Customer` (the head's `caller:`), signed in with a session cookie.
- **Routes:** 8, 3 with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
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
| `GET /` | `Store.home` | anyone | nothing | 200 page | none |
| `GET /signup` | `Store.signUpPage` | anyone | `request` | 200 page, or 303 | none |
| `POST /signup` | `Store.signUp` | anyone | `request`, form `SignUp` | 200 page, or 303 | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `GET /login` | `Store.signInPage` | anyone | `request` | 200 page, or 303 | none |
| `POST /login` | `Store.signIn` | anyone; body 65536 bytes, 5s, 5 per 1min | `request`, form `SignIn` | 200 page, or 303 | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `POST /logout` | `Store.signOut` | `Signed.In`, caller `Customer` | `request` | 200 page, or 303 | `Busy` 503, `Unavailable` 503 |
| `GET /orders` | `Store.orders` | `Signed.In`, caller `Customer` | `request` | 200 page, or 303 | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |
| `POST /orders` | `Store.addOrder` | `Signed.In`, caller `Customer` | `request`, form `NewOrder` | 200 page, or 303 | `Busy` 503, `Conflict` 409, `BadRow` 500, `Unavailable` 503 |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. A route with `auth:` answers 401 without a caller (303 to the sign-in page with a session authenticator that names one) and 403 when the rule refuses the caller. A form posted from another site is refused 403. The whole contract: `fortis openapi .`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `showcase.shop.main` (exported) | `main`: Network, Clock, Environment, FileSystem; other functions take Database; `Store` holds Database | The v0.5 shop: the browser flow with production limits, observation and readiness. |

### Metrics

`/metrics` is served (`operations`). The head's `metrics:` counts:

| Schema | Family | Labels |
|---|---|---|
| `SignInAttempt` v1 | `sign_in_attempt_total` | `valid: Bool` |

Every family, label and value: `fortis metrics --definitions .`.

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi .` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
