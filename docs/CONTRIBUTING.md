# Contributing to Fortis

Thank you for wanting to help. Fortis is a language, its tools and its documentation, all in this repository, and
they are kept in step: a change to one is checked against the others. This page tells you how to build it, how to
check your change, and what a change needs before it can merge. The README's
[What is where](README.md#what-is-where) says what each folder is for.

## What you need

- Rust, stable, with Cargo (`rustup` is the easy way to get it).
- Python 3.12 or later. The reference tools use only the standard library. The interpreter's SQLite kit also
  needs SQLite 3.37 or later through Python's standard sqlite3 module.
- Pillow (`python3 -m pip install Pillow`), only if you build the website.
- Linux, to run the whole gate: some of its checks sandbox the tools with Linux namespaces and seccomp, so they need
  unprivileged user namespaces to be allowed.

## Build

```bash
make
```

That is `cargo build --release --manifest-path compiler/Cargo.toml`, after a look at what it needs. It builds `fortisc`, the production toolchain, into `compiler/target/release/`. The reference toolchain needs no
build: `bin/fortis` runs the reference checker and the definitional interpreter. When a command of `bin/fortis` runs
`fortisc` (`view`, `fmt`, `build` and the others) and one of the sources it was built from has changed since, it says
so once on standard error and names `make`: an old `fortisc` answers for other sources.

Every build is offline. The toolchain vendors the HTTP stack (Tokio, hyper and rustls on ring) under
`fortis-runtime`'s `http` feature and bundled SQLite 3.54.1 (rusqlite 0.41.1 over libsqlite3-sys 0.39.1) under its
`data` feature. `fortisc` turns both features on by default; its VM serves an `application` (X-931); `cargo build --release --no-default-features` builds a toolchain without the stack, whose VM
refuses an HTTP program. A native build turns the feature on only for a program that imports `fortis.http`. The
crates are vendored in `compiler/vendor`, with the two reviewed manifest/build-script patches in
`conformance/tools/vendor_patches.py`, and `.cargo/config.toml`
points Cargo there. The active Windows graph keeps `windows-link` and `windows-sys` whole too; unused target crates remain stubs.
`python3 -I conformance/tools/vendor_tree.py` checks the tree against the published checksums, and its docstring
says how to update it. A new or changed crate needs a licence and advisory review.

The tier-1 hosts are Linux x86-64, Linux ARM64 and macOS ARM64; Windows is not one, though the toolchain is kept
building for it. Preparation runs without downloads: `python3 -I conformance/tools/tier1.py --mode probe` checks macOS
ARM64, Linux ARM64 and Windows x86-64 (MSVC) with the locally installed Rust standard libraries, C compilers and
SDKs. It writes logs and a report under `build/tier1/`; exit 2 means evidence is unavailable, not that a build
passed. If qemu-aarch64 and an ARM64 fortisc are present it also runs a checker/VM smoke test. The host runs are
`--mode build` (Cargo build and tests) and `--mode quick` (the quick gate, including Cargo tests). Windows needs
the Visual Studio developer environment for `link.exe`; `FORTIS_LINKER` can name an explicit linker executable,
and should name MSVC's under Git Bash, whose own `link.exe` comes first on its PATH. On Windows the gate runs each
step in Git for Windows' bash (`FORTIS_BASH` names another) and runs its own interpreter for `python3`.
Cargo's tests start Python as `PYTHON` names it, else the first `python3` or `python` on `PATH`; on Windows the gate
and `tier1.py` set `PYTHON` to their own interpreter.
`.github/workflows/tier1.yml` runs the two hosts beside Linux x86-64, only by hand or at a `v1.*` tag: Linux ARM64 in
the quick mode, macOS ARM64 in the build mode. The release workflow requires both passing reports at the same commit.
Cross-checks do not replace them.
At a release's tag whose candidate sits on the same commit, tier1.yml runs no host: the candidate's reports stand.

```bash
bin/fortis check examples/01_hello.ft
compiler/target/release/fortisc check examples/01_hello.ft
```

## Check your change

Start with unit tests for each function you change, in both languages where both implement it. Python uses
`unittest` in `tests/python/<area>/test_*.py`: run `python3 -I conformance/tools/unit_check.py` (or add `--json`).
Rust tests live beside the code or in a crate's `tests/` directory: run `cargo test --manifest-path compiler/Cargo.toml`
(or select a crate with `-p`). Use shared case tables for checker rules and seeded properties for algebraic logic;
keep corpus programs for end-to-end behaviour and interactions. See [tests/README.md](tests/README.md).

Every change passes the gate. It runs the repository's checks, each with its own time limit, and gives one
verdict. A pull request must pass its quick tier:

```bash
python3 -I conformance/tools/gate.py --tier quick
```

The quick tier runs every program on the interpreter, the VM and natively and compares them, and runs every
documentation example, both acceptance applications and the tests of `examples/apps/ledger` (the `pilot` step, which
in the full tier also builds the ledger natively and compares it with the VM); it leaves out a few compile-side checks,
and lists them. The full tier (no `--tier`) runs everything, and runs at every release tag. The first run
builds the compiler and takes a while; later runs are quicker, and the gate runs independent steps at once when
your machine has the cores. Add `--json build/gate.json` for a report, `--only STEP,STEP` to rerun the steps you
are working on, and `--from STEP` to resume. The unit step runs first and stops the gate if it fails; after that, every selected step runs so one run shows
everything else to fix.

## How a change gets in

1. Open the pull request as a draft (`gh pr create --draft`). CI does not run on drafts.
2. Run `python3 -I conformance/tools/gate.py --tier quick --changed origin/master` locally, and fix what it finds.
   It prints the classes, steps and reasons for the changes since the merge base, including staged and unstaged
   edits and new files. Add new files to git before the final run, because some checks read tracked files only.
3. When it passes, put the gate's summary line in the pull request's description and leave it a draft. The
   maintainers take ready changes into an integration pull request (a branch `integrate/*`), and CI runs there, once
   for the batch: it uses the same plan against the batch's base and runs what the changes can affect, split across
   machines. CI does not run on any other pull request, because Actions minutes are budgeted (10,000 a month).
4. When CI and the review agree, the maintainers merge the batch, and its pull requests show as merged.

The shared path table is `PATH_RULES` in `conformance/tools/ci_plan.py`. Named process Markdown runs the docs
checks (`plan`, `cite`, `terms`, `hygiene`, with `syntax` first), without building the compiler. Documentation
whose examples or rendered pages are checked also builds the toolchain and runs `docs`, `docset`, `website`,
`site`, `libref`, `limitations` and `stability` (the diagnostic codes are in the stability baseline), plus the
showcase and ownership-shape checks (with their checker prerequisite). Test files run Python units and the Rust
tests, adding the docs checks when Markdown cites them. A change spanning classes runs their union. Every
unrecognised path runs the whole quick tier, including new areas and tools kept under documentation directories. Both names of a renamed file count,
as do deleted files. An empty diff or a manual CI run uses the whole quick tier.

Rendered pages take precedence over process prose: this includes the Delivery Programme in the offline site
and the published release notes. The table names these exceptions; a unit test checks it against the tools'
document inventories. `quick` remains the one aggregate CI status: every planned job must pass and every
gate step assigned to the shards must have exactly one owner. CI runs the Python unit step once, before builds
and shards start, when the plan selects it. The shards repeat only prerequisites whose results they read, such
as syntax; the combined verdict requires the separate passing
unit report from the same commit and tier. Release CI uses the same rule. The unit step runs its modules
across worker processes under a five-minute deadline (X-827, amending X-808 and X-778). The separate line coverage job keeps its instrumented workload. Without
`--changed`, the local gate runs as before. The release mop-up and every release candidate's tag run everything;
a release is tagged on the commit of a candidate that passed, and is then published without running it all again.

The public repository, [pickeringtech/fortis](https://github.com/pickeringtech/fortis), receives one commit per
release: the release's whole tree, tagged with its version. The maintainers develop Fortis in a working repository
of their own, with the plans and reviews that sit behind each release. So an accepted pull request is not merged here. It is applied there, with you kept as its author, and it
arrives here in the next release; your pull request is closed with a link to that release.

## The bar for a change

- **Language changes start in the Language Reference.** If a change alters what Fortis means (its syntax, its
  rules or what a program does), change `docs/Fortis_Language_Reference.md` first, with the rule and its
  diagnostic codes, and then the checkers, the backends and the documentation to match. The reference is the
  source of truth; an implementation that disagrees with it is a bug in the implementation.
- **Every change passes the gate.** That includes the two checkers agreeing on every fixture, and the
  interpreter, the VM and native agreeing on what each program prints.
- **Every documentation example is checked.** A `fortis` block in the README, the guide (`docs/guide`) or the
  agent mode (`docs/agent`) is a test: both checkers judge it, and it runs on every backend against the output the
  page shows. If you add or change an example, the gate tells you whether it holds.
- **Test what you fix.** A bug fix comes with unit tests that failed before it and pass after it; add a program
  in `conformance/` when the bug concerns end-to-end behaviour or interactions.

## Pull requests

Keep a pull request to one change, and say what it changes and why. If it changes the language, say which rules
of the Language Reference it touches. Small pull requests are reviewed sooner.

If you are not sure whether something is a bug or how to approach a change, open an issue and ask. Questions are
welcome.

Security problems are different: please report them privately, as [SECURITY.md](SECURITY.md) explains.

## Licence

By contributing, you agree that your contribution is released under the [MIT License](LICENSE), like the rest of
Fortis.
