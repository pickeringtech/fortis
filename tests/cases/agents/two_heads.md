<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check . --application App` says whether this part
is out of date, and `fortis agents . --application App` prints it as the code stands.*

**fixture.two**, edition 1: a web service, the application `App` in `fixture.two.main`.

> A package with two application heads: the part describes the one `--application` names.

- **Authority:** `main` takes Network and Clock. The routes reach only what the state `Real` holds: no authority.
- **Applications:** this part describes one head; the package also declares `Early` in `fixture.two.aaa`: `fortis agents . --application NAME` prints the part of each.
- **Routes:** 1, none with `auth:`; `operations` adds `/health`, `/ready` and `/metrics`.
- **Errors:** none: no module exports an error.
- **Modules:** 2. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check . --application App
```

Run it with `fortis run .`.

### Routes

| Route | Handler | Access | Takes | Answers | `failures:` |
|---|---|---|---|---|---|
| `GET /real` | `Real.real` | anyone | nothing | 200 `Int` | none |

Any route may also answer the host's 400, 413, 422 (a body or parameter that does not decode, before the handler runs), 429 and 503, and 500 with its code for a failure `failures:` does not map. The whole contract: `fortis openapi . --application App`.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `fixture.two.aaa` | none | none |
| `fixture.two.main` | `main`: Network, Clock | A package with two application heads: the part describes the one `--application` names. |

### Metrics

`/metrics` serves the host's request families; the head counts no observation schema of its own. Every family, label and value: `fortis metrics --definitions .`.

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| the HTTP contract | `fortis openapi . --application App` |
| what it emits, and how to collect it | `fortis metrics --definitions .` |
| this part, as the code stands, or one section whole | `fortis agents . --application App`, `fortis agents . --application App --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
