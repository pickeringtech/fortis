# Briefing AI agents

<!-- covers: LR 4.1 -->
*Human mode. Agent mode: [Working at scale, by rule](../agent/scale.md#brief-an-agent). Source of truth: the
[Platform Specification](../Fortis_Platform_Specification.md) 11.4 and 9.3 (X-1416, for review).*

An AI agent that starts work in a package reads its `AGENTS.md` first, whoever made the agent. Fortis can keep part of
that file for you: a briefing generated from the checked code that says what the package is, the authority it takes, its
routes and who may call them, the coercions at its boundaries, its jobs and schedules, its errors and their codes, its
modules, its architecture and its metrics, and the commands to run after a change. `fortis agents` writes it and keeps
it current; the rest of the file stays yours (Platform 11.4).

## What the part is

The part sits between two lines, after your own text:

```markdown
# Working in this package

Your instructions: how to work here, what never to do.

<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code
...
<!-- END fortis agents -->
```

Inside, a summary of a few lines comes first, then one table per subject: Commands, Routes, Boundaries (the parameters a
coercion turns into another type), Jobs (each job and schedule: when it runs, its payload, how often it is tried and how
it fails), Errors, Modules, Architecture, Metrics, and a closing table of the commands that give the rest. A section
appears only when the package has what it describes, so a command-line program has no Routes and a package without an
`architecture:` block has no Architecture. Every fact in it is one another tool already states, read from the same
derivation: the errors and modules from `fortis doc --model`, the routes from the route table `fortis openapi`
describes, the jobs from the head's `jobs:`, whose runs `fortis metrics --definitions` counts, the architecture from
`fortis view --architecture`, the counted schemas from what `fortis metrics --definitions` lists (Platform 11.4).

The part is small by rule, because an agent reads the file in every session. Each table stops at its cap (30 routes,
errors or modules) with a line naming the command that lists the rest, a summary in a cell is cut at 200 characters,
and the whole part never passes 16 KiB. It holds nothing that changes on a routine edit: no line numbers, no counts of
tests, no effects of single functions, no versions and no dates. A body you rewrite or a test you add leaves it as it
was; a route, an error or a module that you add, remove or document again changes it, unless it is a row past its
table's cap, which the part does not hold: `fortis agents . --section routes` gives the table whole.

## Add one, and keep it current

Every package `fortis new` starts has the part already. For a package that has none, run this in its folder:

```sh
fortis agents --write .
```

It appends the part to `AGENTS.md`, after your text and one blank line, or makes the file when there is none
(Platform 11.4). Run it again whenever the code's facts change; it rewrites only the lines between the markers, keeps
every other byte of the file as you wrote it, and says `AGENTS.md: generated part unchanged` when there is nothing to
do.

To see whether the file has fallen behind, run the check, which writes nothing:

```sh
fortis agents --check .
```

It exits with status 0 when the part is current, and 1 with the lines that differ when it is out of date, when the
file has no part, or when its markers cannot be read (a second `BEGIN` line, an `END` line with no `BEGIN`). Put it in
your CI beside `fortis fmt --check .`, and the build fails as soon as a change leaves the briefing behind. The new
packages list it among the commands to run after each change, so an agent runs it too.

`fortis agents .` prints the part as the code stands now, and `fortis agents . --section routes` one section whole,
past its cap. An agent host that starts `fortis mcp .` has the same as the tool `agents`, which also says whether the
file's part is current.

## Who writes it

The agent reads and checks the part; you write it (Platform 11.4). The part is in the file that instructs the agent, and
it quotes the code's documentation, which the agent also edits, so an agent that could run `--write` could change a
comment and rewrite its own instructions from it in one session. The `fortis-code` skill therefore names
`fortis agents`, `--section` and `--check`, never `--write`: when the check fails, the agent finishes its change and
asks you to run `fortis agents --write .`. You then see the new lines of `AGENTS.md` in the commit, beside the code that
brought them.

The part states facts, not instructions, and its first lines say so. A module's or an error's summary appears only
quoted, on one line, in a table cell, so nothing in a comment can end the part or add a section to it. That does not
stop an agent from reading an instruction someone wrote into a summary: read the part's changes in review as you read
the comments that caused them.

## Merges, other agents and larger repositories

A merge conflict inside the part needs no thought: take either side, then run `fortis agents --write .` once the
merged code checks (Platform 11.4).

An agent whose maker reads only its own file finds the part through a one-line file of that name. Claude Code reads
`CLAUDE.md`, so this one is enough:

```text
@AGENTS.md
```

A package that declares several `application` heads gets a part for one of them, which you name as you name it to
`fortis openapi`: `fortis agents --write . --application Orders`. The part's commands then carry the option, and its
summary names the other heads (Platform 11.4).

The part is always the `AGENTS.md` beside the package's `project.yaml`. Agents read the nearest `AGENTS.md` to the
files they work on, so a package in a folder of a larger repository has its own, and the repository's own
`AGENTS.md` can link to it in its text.

A package whose `AGENTS.md` has no `BEGIN fortis agents` line is never touched: `fortis check`, `test`, `run`, `build`
and `fmt` never read the file, with a part or without one.
