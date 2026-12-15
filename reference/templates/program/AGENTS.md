# Working in this package

This is a [Fortis](https://fortis.picktech.co.uk) package: `project.yaml` describes it, `src/` is the program, and a test stands beside
the code it tests or in `tests/`. People review every change, so make it small and easy to read.

Read the part generated from the code, below, before you change anything. After each change, run its **Commands**, until
the first prints nothing and every test passes. When `fortis agents --check .` says that part is out of date, finish your
change and ask the person to run `fortis agents --write .`: it rewrites part of this file, so do not run it yourself.

## Read

Use `fortis view`, not `cat` or `grep`: it reads the code as the compiler does.

| To | Run |
|---|---|
| list every declaration | `fortis view --decls src` |
| read one of them | `fortis view --symbol main src` |
| see what one takes, does and fails with | `fortis view --card main` |
| find each place that can fail | `fortis view --query or-fail src` (`--queries` lists the others) |
| see what your change does to callers | `fortis review HEAD`, in a git repository |

## Fix a record

`check` writes one JSON record for each thing it finds.

1. If the record has a `correction`, make that edit.
2. If not, look up its `code`, which is explained with its correction:
   `curl -s https://fortis.picktech.co.uk/docs/agent/codes.md | grep E-OWN-001`.
3. A `status` of `unproved` asks for a check or a narrower type. It does not say that the code is wrong.

## Errors

The errors this package exports are in `src/errors.ft`: declare a new one there, with its `code`, and import it in the
module that fails with it. Name the standard library's failures by their kinds, `is NumericOverflow` or `fails
FsNotFound`, rather than compare `e.code` with a string.

## Do not

- remove an `expect`, or change what it expects, to make a test pass;
- drop `pure` or a type's range, or discard a failure, to make a check pass;
- change the `code` of an `error` that is in use, because callers and logs rely on it.

The language by rule, written for agents: <https://fortis.picktech.co.uk/docs/agent/README.md>.

<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**starter**, edition 1: a program. Its entry is `main` in `starter.main`, which takes the console and the command line.

> Greets whoever you name: `fortis run . Ada`.

- **Authority:** only `starter.main` takes any: Console. The other module takes none.
- **Errors:** none: no module exports an error.
- **Modules:** 2. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run . -- ARGUMENTS`: `main` takes the command line.

### Errors

None: no module exports an error.

### Modules

| Module | Authority | Says |
|---|---|---|
| `starter.errors` | none | The errors this package exports go here, each an `error` declaration with the stable `code` that callers, tests and logs match on: a package keeps them in src/errors.ft, and a module that fails with… |
| `starter.main` | `main`: Console | Greets whoever you name: `fortis run . Ada`. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
