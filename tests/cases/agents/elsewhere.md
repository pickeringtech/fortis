<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**fixture.elsewhere**, edition 1: a program; it exports `fixture.elsewhere.errors` and `fixture.elsewhere.ledger`. Its entry is `main` in `fixture.elsewhere.main`, which takes the console.

> A program that keeps its errors in three places: src/errors.ft, src/billing/errors.ft, and beside its code.

- **Authority:** only `fixture.elsewhere.main` takes any: Console. The other 3 modules take none.
- **Errors:** 4, in `src/billing/errors.ft` and `src/errors.ft`, and 1 in other modules.
- **Modules:** 4. **Dependencies:** none beyond `fortis`.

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
| `elsewhere.billing.paid_twice` | `PaidTwice` | none | An invoice was paid twice. |
| `elsewhere.no_such_account` | `NoSuchAccount` | `name: String` | The account named is not open. |
| `elsewhere.too_large` | `TooLarge` | `limit: Int, given: Int` | An amount is over the account's limit \| a bar a table cell must escape. |
| `elsewhere.closed` | `Closed` (in `fixture.elsewhere.ledger`) | `account: String` | A posting names an account that closed before its date. |

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.elsewhere.billing.errors` | none | Billing's own errors, kept beside billing's code in a larger package. |
| `fixture.elsewhere.errors` (exported) | none | The errors the package exports, each with the stable `code` its callers match on. |
| `fixture.elsewhere.ledger` (exported) | none | The ledger, which declares one of its errors beside the code that fails with it. |
| `fixture.elsewhere.main` | `main`: Console | A program that keeps its errors in three places: src/errors.ft, src/billing/errors.ft, and beside its code. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
