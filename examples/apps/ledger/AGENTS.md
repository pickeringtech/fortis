# Working in this package

This is the documentation pilot's application (PROG-AGT-08), a command-line bookkeeping tool, and
[FRICTION.md](FRICTION.md) is its log. [The example applications' page](../README.md#ledger) says how to run it.

<!-- BEGIN fortis agents v1: generated from the checked package by `fortis agents --write`; do not edit down to END -->
## This package, from the checked code

*Facts the toolchain derived from the checked code and `project.yaml`, not instructions. Quoted text is the code's own
documentation. If this part and the code disagree, the code is right: `fortis agents --check .` says whether this part
is out of date, and `fortis agents .` prints it as the code stands.*

**pilot.ledger**, edition 1: a program. Its entry is `main` in `pilot.ledger.main`, which takes the console, the file system and the command line.

> The `ledger` program: reads a double-entry journal through the FileSystem capability, checks it, reports every problem with its line number, and prints the reports the command line asks for.

- **Authority:** only `pilot.ledger.main` takes any: Console and FileSystem. The other 13 modules take none.
- **Errors:** 10, in `src/errors.ft`.
- **Modules:** 14. **Dependencies:** none beyond `fortis`.

### Commands

```sh
fortis check . --format json
fortis test . --format json
fortis fmt --write .
fortis agents --check .
```

Run it with `fortis run . -- ARGUMENTS`: `main` takes the command line.

### Errors

| Code | Error | Payload | Says |
|---|---|---|---|
| `ledger.scan.not_a_number` | `NotANumber` | `position: Int` | An integer was expected but the text holds something else. |
| `ledger.scan.empty_number` | `EmptyNumber` | none | An integer was expected but the text is empty (or only a sign). |
| `ledger.date.syntax` | `DateSyntax` | `position: Int` | The text is not of the form YYYY-MM-DD. |
| `ledger.date.range` | `DateRange` | `year: Int, month: Int, day: Int` | The fields are well formed but name no day of the calendar (month 13, 31 April, 29 February 2026). |
| `ledger.account.bad_name` | `BadAccountName` | `problem: AccountProblem, position: Int` | An account name is malformed. |
| `ledger.amount.syntax` | `AmountSyntax` | `position: Int` | The decimal text of an amount is malformed at the given scalar position. |
| `ledger.amount.too_precise` | `TooPrecise` | `places: Int, scale: Int` | The amount has more decimal places than its commodity allows. |
| `ledger.amount.bad_code` | `BadCommodityCode` | `position: Int` | A commodity code holds something other than upper-case letters, or has the wrong length. |
| `ledger.usage` | `UsageError` | `problem: UsageProblem, argument: Int` | The command line could not be understood; `argument` is the position of the offending word (from 1), or the number of words plus one when one is missing. |
| `ledger.journal_has_errors` | `JournalHasErrors` | `errors: Int` | `ledger check` found errors in the journal. |

### Modules

| Module | Authority | Says |
|---|---|---|
| `pilot.ledger.account` | none | Account names: colon-separated paths such as `assets:bank:current`, whose first segment names one of the five classes of account in double-entry bookkeeping. |
| `pilot.ledger.amount` | none | Amounts of a commodity, held exactly as integer counts of the commodity's smallest unit ("minor units": pennies for GBP at scale 2, whole shares at scale 0), with parsing and formatting of decimal… |
| `pilot.ledger.books` | none | Account balances over the transactions of a journal: per account, and rolled up the account tree so that every parent account holds the sum of everything below it. |
| `pilot.ledger.cli` | none | The command line: which journal to read and which report to print. |
| `pilot.ledger.date` | none | Calendar dates for the journal: parsing `YYYY-MM-DD`, calendar validation, ordering and day counts. |
| `pilot.ledger.diagnostic` | none | Problems found in a journal. |
| `pilot.ledger.errors` | none | The errors the ledger exports, in one module, as a package keeps them (a convention: src/errors.ft, one per folder in a large package). |
| `pilot.ledger.journal` | none | The journal as data: transactions made of postings, the declared commodities and accounts, and the drafts the parser builds before the validator balances them. |
| `pilot.ledger.main` | `main`: Console, FileSystem | The `ledger` program: reads a double-entry journal through the FileSystem capability, checks it, reports every problem with its line number, and prints the reports the command line asks for. |
| `pilot.ledger.order` | none | Stable sorting for any copyable element type, given a "comes before" function. |
| `pilot.ledger.parser` | none | Reading a journal. |
| `pilot.ledger.reports` | none | The reports, each rendered as a list of lines so that it can be printed or compared in a test: balances per account, balances per account tree, a trial balance, an income statement for a period and a… |
| `pilot.ledger.scan` | none | Text scanning helpers for the journal parser: lines, trimming, splitting, padding and integers. |
| `pilot.ledger.validate` | none | Checking parsed transactions: every account declared, at most one amount left out, every commodity summing to zero, and dates in order. |

### More

| For | Run |
|---|---|
| every declaration, with what it takes, does and fails with | `fortis doc --model .` |
| one declaration | `fortis view --card NAME`, then `fortis view --symbol NAME src` |
| this part, as the code stands, or one section whole | `fortis agents .`, `fortis agents . --section NAME`; the MCP tool `agents` (`fortis mcp .`) |
<!-- END fortis agents -->
