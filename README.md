# Fortis

![The Fortis emblem: a fortress tower set in a shield](website/assets/logo-256.png)

**Written by AI. Reviewed by people.**

AI agents now write a lot of the code we ship, and they write it faster than anyone can read it. Reviewing it by
feel, skimming the diff and running the happy path once, stops working long before the code stops coming. Fortis is a
programming language built for that world. Every decision that matters, who owns a value, what can change it, what
can fail and who handles it, what a function is allowed to do, is written in the source and checked by the
toolchain, so a person reading a file or a diff can see it at a glance and trust what they approve.

[Website](https://fortis.picktech.co.uk) · [Tour](docs/guide/tour.md) · [Guide](docs/guide/README.md) ·
[For agents](docs/agent/README.md) · [v1.1.0 notes](docs/releases/v1.1.0.md)

**Latest: [Build the whole service](docs/releases/v1.1.0.md)** (v1.1.0), on top of [v1.0.1: Say where it can connect](docs/releases/v1.0.1.md) and [v1.0.0: Rely on it](docs/releases/v1.0.0.md).

## Why Fortis

**You can review it without running it in your head.** Fortis puts the important facts on the line where they
happen. A value that may change is declared so, with `let mut` or `editable`, and a method call that changes it
needs no further mark. A function that changes something you hand it is marked at the call:
`normalise(editable readings)`. A function that can fail says so in its signature. You don't have to trace the
whole program to know what one line does.

**Failures can't hide.** A call that can fail must be handled: passed up, reported, or recovered from, and the
compiler checks that it is. Nothing is silently swallowed, so the unhappy path is as easy to review as the happy
one.

**Memory is safe, with no garbage collector.** Every value has one owner. Borrowing and moving are checked, and
cleanup runs exactly once, at a point you can see in the code.

**Promises are checked, not trusted.** Mark a function `pure` and the compiler proves it has no effects. Printing,
files, the network and the clock all need a capability that is handed in explicitly, so nothing reaches the
outside world by accident.

**One program, three ways to run it, one meaning.** The same checked program runs on a reference interpreter, on a
fast development VM, and as a native executable compiled through safe Rust (`#![forbid(unsafe_code)]`). All three
must agree on every program, and the test suite holds them to it.

**Made for agents as well as people.** The documentation comes in two editions: a guide for people, and a
reference written for coding agents, with rules by ID and a fix for every error. Every compiler message is also a
structured record, so an agent can read it and correct its own code. The [`fortis-code`](skills/fortis-code/SKILL.md)
skill and the website's `llms.txt` give agents the whole language in a form they can use.

**The docs can't drift.** Every example in the documentation is checked and run on all three backends whenever the
code changes. If the docs say a program prints something, it does.

**Checked, not skimmed.** Checking goes past types: property and mutation tests (`fortis test --mutants`), reviews
that lead with authority (`fortis review`), and checks that hold the docs (`fortis doc`), the OpenAPI document
(`fortis openapi --check`) and dashboard queries (`fortis metrics --check`) to the code.

## See it

```fortis
// accept
import fortis.host { Console }

export error Empty {
  code: "demo.empty"
}

// The mean of some readings; an empty list is a failure the caller must handle.
pure try func mean(readings: ListView[Int<0..1000>]) Int {
  let n = readings.count()
  if n <= 0 {
    fail Empty()
  }
  let mut total = 0
  for r in readings {
    total = total + r or fail
  }
  return total / n
}

func main(console: Console) {
  let mut readings: List[Int<0..1000>] = List.of(12, 30, 18)
  readings.push(40)
  let m = mean(readings) catch e {
    report e
    recover 0
  }
  console.print("mean of ${readings.count()} readings: ${m}")
}
```

```output
mean of 4 readings: 25
```

That's a whole program. Reading it, you can tell without running anything:

- `mean` can fail (`try`), and `fail Empty()` is where it does.
- `mean` has no side effects (`pure`), and the compiler checks the claim.
- `readings` changes, and its declaration says so: `let mut`. The `push` needs no other marker.
- The caller decides what a failure means here: `catch` reports it, then carries on with `0`.
- The addition can't silently overflow: `total + r` is checked, and `or fail` passes an overflow up.
- Printing needs the console, which `main` declares as a parameter and the runtime supplies.

## Try it in two minutes

On Linux (x86-64 or ARM64) or a Mac with Apple silicon, from v1.1.0:

```sh
curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
```

That downloads Fortis into `~/.fortis`, without `sudo`, and prints the one line that puts `fortis` on your `PATH`. Fortis
needs Python 3.12 or later. Native executables also need Rust, from `rustup.rs`, and a C compiler. [install/](install) says what
the script does, how to do the same by hand and how to remove it.

Now save the example above as `mean.ft`, then:

| To | Run |
|---|---|
| check it | `fortis check mean.ft` |
| run it | `fortis run mean.ft` |
| test it | `fortis test mean.ft` |
| build a native executable | `fortis build mean.ft --out mean` |
| format it | `fortis fmt --write mean.ft` |

### Start your own

```sh
fortis new hello
cd hello
fortis test .
fortis run .
```

`fortis new` makes the folder `hello`, with a small program and its test. `fortis new tool --cli` makes a command-line
program with commands and tests. `fortis new notes --web` makes a web service: JSON
endpoints with checked requests, health and metrics, tests and a Dockerfile. Each new package also has an `AGENTS.md`, which
tells an AI agent how to read, check and test the code. `fortis run --watch .` runs it again each time you save.

Then take [the tour](docs/guide/tour.md), and set up [your editor](docs/guide/editors.md): Visual Studio Code, Neovim, Helix or Vim.

### Build it from source

You need Git, Python 3.12 or later and Rust.

```sh
git clone https://github.com/pickeringtech/fortis
cd fortis
make
make hello
```

`make` builds Fortis, which takes a few minutes the first time, and `make hello` runs a first program. `make help` lists the
rest. Without `make`, on Windows for instance, the build is `cargo build --release --manifest-path compiler/Cargo.toml`. The
command is then `bin/fortis`; `make install` puts it on your `PATH`.

## Stability

Fortis 1.0 fixes edition 1 of the language. A package states its edition in its manifest, `edition: 1`, and a
manifest without one is edition 1 too (LR 4.8). The promise, in the Language Reference's words:

> A package that states edition 1 and checks with Fortis 1.0 keeps checking, and keeps computing the same results on
> the interpreter, the VM and native code, with every later 1.x toolchain. There are four exceptions. A soundness
> fix may refuse a program the Language Reference always rejected, with a diagnostic and a correction. A method that
> a later 1.x toolchain adds to a core type refuses an extension method of that name (LR 9.9), with a correction
> that renames it, and each release lists the core members it adds. What the Language Reference leaves unspecified
> may change: the timing of interleavings (LR 12.7), performance and the wording of messages. Anything marked as a
> preview may change. Incompatible changes come only in a new edition, which `fortis migrate` reaches mechanically,
> and every 1.x and 2.x toolchain builds edition 1 packages together with packages of later editions. Diagnostic
> codes, the record schemas and `fortis.project/v1` keep their meaning: fields may be added, never removed or
> changed. The core modules (LR 15) only grow within 1.x. Kits (`fortis.http`, `fortis.data`, `fortis.security` and
> the rest) follow semantic versioning within published compatibility sets (Platform Specification 1.3).

Each promise is kept by a check that exists: the conformance corpus is the compatibility suite, `fortis diff` says
which changes to a package's exported surface break a caller, the gate's stability check holds the core modules,
the kits, the codes, the record schemas and the corpus to the release's baseline, `library/fortis/compatibility.yaml`
names the published kits, and the schema checks hold every record to its schema (LR 4.8).
[Editions, migration and stability](docs/guide/04-modules.md#editions-migration-and-stability) shows how
`fortis migrate` moves a package to the next edition, checking and testing it before and after.

## Where it's going

Fortis is released in steps. Each release is a usable piece of the language, with its own documentation, and
keeps everything the releases before it gave you.

| Release | What it gives you |
|---|---|
| v0.0.1 | Real programs: modules, functions, classes, enums, ownership and failures, checked, run, built, formatted and tested |
| v0.0.2 | Code that says only what matters: fewer markers, capabilities as `main`'s parameters, built-in logging |
| v0.1.0 | Model a domain: refinements, newtypes, conversions, interfaces, generics, contracts, text and collections |
| v0.2.0 | Trust effects and test properly: checked effects and capabilities, property tests |
| v0.3.0 | Build a web service: an HTTP server with health, readiness and metrics built in, typed configuration and secrets, authentication and authorisation |
| v0.3.1 | Keep a web service's data: SQLite and typed queries |
| v0.4.0 | Build web apps: checked HTML, typed forms, cookie sessions with CSRF protection, and migrations |
| v0.5.0 | Run it in production: OpenTelemetry traces, timeouts, rate limits and readiness |
| v0.6.0 | Organise code: packages with dependencies and lock files, checked architecture |
| v0.7.0 | Write concurrent code: async handlers, structured scopes and tasks, cancellation and atomics |
| v0.8.0 | Use a complete standard library: `Decimal` operators, Unicode text, mathematics and more collections |
| v0.9.0 | Work at scale: `fortis diff` and `fortis review`, an editor's language server, an MCP server for agents, and feature tracing |
| v1.0.0 | Rely on it: edition 1 and the stability promise, `fortis migrate`, and blocking work on OS threads in native code |
| **v1.0.1** | Say where it can connect: limit a program to the hosts it names; container images; more programs check and build natively; every error code explained |
| **v1.1.0** | Build the whole service: install with one command and start from `fortis new`; `--watch` and your editor; jobs and schedules, monitoring with `fortis metrics`, an OpenAPI document and file uploads; `fortis doc`; list literals, `regex` blocks, newtype arithmetic, named library failures and parameter coercions |

v0.3 to v0.9 were not published on their own: [the v1.0.0 notes](docs/releases/v1.0.0.md) summarise them, and each
has its own notes in [docs/releases](docs/releases). v1.1.0's [known limitations](docs/guide/known-limitations.md)
are listed in full. The tier-1 platforms are Linux x86-64, Linux ARM64 and macOS ARM64, and the release workflow
verifies each before a release is published. Windows is not a tier-1 platform: its releases come later, on their own
track. After v1.0, the v1.x releases only add to it:
Postgres and relations, a package registry, full dependency injection and more kits.

## Learn more

- [The tour](docs/guide/tour.md): Fortis from the first program.
- [The guide](docs/guide/README.md): the language chapter by chapter, with [worked examples](docs/guide/worked-examples.md)
  and notes for people coming from [Rust](docs/guide/from-rust.md), [TypeScript](docs/guide/from-typescript.md) and
  [Python](docs/guide/from-python.md).
- [The agent reference](docs/agent/README.md): the same language, written for coding agents.
- [The Language Reference](docs/Fortis_Language_Reference.md): the specification, and the source of truth.

## What is where

| Folder | What it is | Part of |
|---|---|---|
| [docs/](docs) | the guide, the agent reference, the specifications and the [release notes](docs/releases) | the documentation |
| [examples/](examples) | short programs to read and run, and larger ones in [examples/apps/](examples/apps) | the documentation |
| [bin/](bin) | the `fortis` command | both toolchains |
| [editors/](editors) | highlighting, and the checker as you type, for Visual Studio Code, Neovim, Vim and Helix | both toolchains |
| [skills/](skills) | the `fortis-code` skill for coding agents | the documentation |
| [library/](library) | the standard library, written in Fortis | both toolchains |
| [reference/](reference) | the grammar, the library's and the kits' signatures, the record schemas, and what `fortis new` writes | both toolchains |
| [compiler/](compiler) | `fortisc`: the checker, the VM, native builds, the formatter and the editor's server | the toolchain, in Rust |
| [checker/](checker) | the reference checker, which the one in Rust must agree with | the reference toolchain, in Python |
| [interpreter/](interpreter) | the interpreter that defines what a program does; the VM and native code must agree with it | the reference toolchain, in Python |
| [telemetry/](telemetry) | the reference pipeline for the records that programs emit | the reference toolchain, in Python |
| [conformance/](conformance) | the programs both toolchains are held to, and the gate, which runs every check | the checks |
| [tests/](tests) | unit tests in Python, and the cases they share with the tests in Rust | the checks |
| [acceptance/](acceptance) | two whole applications, checked against their specifications on every backend | the checks |
| [benchmarks/](benchmarks) | Fortis programs timed against the same programs in Rust | the checks |
| [docker/](docker) | the container images: one to build a Fortis application, one to run it | both toolchains |
| [install/](install) | the downloads of a release, and how they are installed | both toolchains |
| [website/](website) | the website, built from this repository | the website |

Each folder has a README that says more.

## Contributing

To work on Fortis itself, start with [CONTRIBUTING.md](CONTRIBUTING.md); agents also follow
[AGENTS.md](AGENTS.md). Changes to the language go through the Language Reference first. To report a security
problem, see [SECURITY.md](SECURITY.md).

## Licence

Fortis is developed by Pickering Technologies Ltd and released under the [MIT License](LICENSE).
