# Error codes, explained

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md), the same codes in one line each. Source of truth: the
section of the [Language Reference](../Fortis_Language_Reference.md) (LR) or of the
[Platform Specification](../Fortis_Platform_Specification.md) that each entry names.*

When Fortis refuses a program, it says why with a code such as `E-OWN-020` (LR 7.4). Every code that the tools can report
has an entry here. The entry says what the code means and why the rule exists. It shows a small program that gives the
code and the same program put right, and it names the codes that are easily confused with it.

To look a code up, find it in the tables below, or type it into the search box of the documentation site. The classes most
people meet first come first.

## Reading a record (LR 7.4)

What you see in the terminal is one record for each finding. Take this program:

```fortis
// reject: E-OWN-020
// file: basket.ft
func total(items: owned List[Int]) Int => items.count()

func main() {
  let items = List.of(1, 2, 3)
  discard total(move items)
  discard items.count()           // reject: E-OWN-020
}
```

```output
basket.ft:8:11: error E-OWN-020 [LANG-07-04] (Ownership, violated): `items` was moved and is used again (read)
    conflict: "use after move"
    loan_region: ""
    place: "items"
    spans: "items"
```

The first line has the file, the line and the column, then whether it is an error or a warning. The code comes next, with
the rule that it enforces in square brackets and the class in round ones. After the colon the message says what is wrong
here. The word after the class is `violated` when the rule is certainly broken, and `unproved` when the checker could not
show that it holds. The indented lines give the details that the class always has. Where there is one edit that puts the
program right, a `correction` shows it.

That is the form for people, `fortis check --format text basket.ft`. An agent or another tool reads the same record as one
line of JSON, with `--format json`:

```json
{"class":"Ownership","code":"E-OWN-020","column":11,"fields":{"conflict":"use after move","loan_region":"","place":"items","spans":"items"},"file":"basket.ft","line":8,"message":"`items` was moved and is used again (read)","rule":"LANG-07-04","severity":"error","status":"violated"}
```

The line has no space after its commas and colons, which saves an agent's tokens; a program reads it as JSON and
never matches its text. Without `--format` you get text on a terminal and JSON on a pipe. `fortis check --format json
--short` saves more: it leaves out each field at the default its schema publishes, here `severity`, `status` and
the empty `loan_region`, and a reader that puts them back from `reference/schemas/diagnostic.schema.json` has the
whole record again ([short records](../agent/records.md#short-records)).

Three habits help:

- **Start with the first record of a file.** A syntax error hides everything behind it, and one wrong type can cause
  several records further down.
- **Read the message before the code.** It names your own variables. The code is for looking up the idea.
- **Do not work round a code.** Nearly every entry has a correction that makes the program clearer. Where a code seems to
  refuse something sensible, the entry says which shape to use instead.

A warning leaves the check successful. An error does not, and the program is not run. In an editor with `fortis lsp`, the
same records appear where you type ([Fortis in your editor](editors.md)).

## Ownership and closures

Who owns a value, who borrows it, and for how long. [The whole page](errors-ownership.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-OWN-001](errors-ownership.md#e-own-001-a-value-is-reused-without-saying-how-lr-75) | a value is reused without saying how | LR 7.5 |
| [E-OWN-002](errors-ownership.md#e-own-002-this-value-cannot-be-copied-lr-75) | this value cannot be copied | LR 7.5 |
| [E-OWN-010](errors-ownership.md#e-own-010-a-loan-conflicts-with-another-loan-lr-73) | a loan conflicts with another loan | LR 7.3 |
| [E-OWN-011](errors-ownership.md#e-own-011-the-owner-is-used-while-it-is-lent-lr-73) | the owner is used while it is lent | LR 7.3 |
| [E-OWN-012](errors-ownership.md#e-own-012-one-argument-takes-what-another-argument-uses-lr-57) | one argument takes what another argument uses | LR 5.7 |
| [E-OWN-020](errors-ownership.md#e-own-020-the-value-has-been-moved-away-lr-74) | the value has been moved away | LR 7.4 |
| [E-OWN-030](errors-ownership.md#e-own-030-a-trivial-class-holds-a-field-that-is-not-trivial-lr-611) | a trivial class holds a field that is not trivial | LR 6.11 |
| [E-OWN-040](errors-ownership.md#e-own-040-part-of-a-value-cannot-be-moved-out-lr-72) | part of a value cannot be moved out | LR 7.2 |
| [E-OWN-050](errors-ownership.md#e-own-050-a-returned-loan-comes-from-the-wrong-parameter-lr-76) | a returned loan comes from the wrong parameter | LR 7.6 |
| [E-OWN-051](errors-ownership.md#e-own-051-a-loan-would-outlive-its-owner-lr-76) | a loan would outlive its owner | LR 7.6 |
| [E-OWN-052](errors-ownership.md#e-own-052-a-defer-uses-a-loan-that-has-already-ended-lr-121) | a `defer` uses a loan that has already ended | LR 12.1 |
| [E-OWN-053](errors-ownership.md#e-own-053-a-loan-cannot-be-stored-lr-77) | a loan cannot be stored | LR 7.7 |
| [E-OWN-090](errors-ownership.md#e-own-090-a-shape-that-has-no-safe-form-lr-710) | a shape that has no safe form | LR 7.10 |
| [E-FUN-010](errors-ownership.md#e-fun-010-the-closure-does-more-than-its-kind-allows-lr-82) | the closure does more than its kind allows | LR 8.2 |
| [E-FUN-011](errors-ownership.md#e-fun-011-a-closure-uses-a-name-it-did-not-capture-lr-83) | a closure uses a name it did not capture | LR 8.3 |

## Types

A value, a call or a declaration is not what its place expects. [The whole page](errors-types.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-TYP-010](errors-types.md#e-typ-010-a-condition-is-not-a-bool-lr-52) | a condition is not a `Bool` | LR 5.2 |
| [E-TYP-020](errors-types.md#e-typ-020-this-type-cannot-be-refined-that-way-lr-63) | this type cannot be refined that way | LR 6.3 |
| [E-TYP-030](errors-types.md#e-typ-030-an-exported-signature-shows-a-type-that-others-cannot-name-lr-44) | an exported signature shows a type that others cannot name | LR 4.4 |
| [E-TYP-040](errors-types.md#e-typ-040-the-types-do-not-match-lr-61) | the types do not match | LR 6.1 |
| [E-TYP-050](errors-types.md#e-typ-050-something-required-was-left-out-lr-58) | something required was left out | LR 5.8 |
| [E-TYP-060](errors-types.md#e-typ-060-two-interfaces-require-each-other-lr-95) | two interfaces require each other | LR 9.5 |
| [E-TYP-070](errors-types.md#e-typ-070-a-name-is-declared-twice-in-one-type-lr-91) | a name is declared twice in one type | LR 9.1 |
| [E-TYP-080](errors-types.md#e-typ-080-a-type-does-not-keep-its-interfaces-promise-lr-95) | a type does not keep its interface's promise | LR 9.5 |
| [E-TYP-090](errors-types.md#e-typ-090-a-type-lacks-an-interface-that-this-use-needs-lr-610) | a type lacks an interface that this use needs | LR 6.10 |
| [E-TYP-100](errors-types.md#e-typ-100-an-implementation-is-in-the-wrong-place-or-there-are-two-lr-95) | an implementation is in the wrong place, or there are two | LR 9.5 |
| [E-TYP-110](errors-types.md#e-typ-110-the-function-can-end-without-a-result-lr-54) | the function can end without a result | LR 5.4 |
| [E-TYP-120](errors-types.md#e-typ-120-a-statement-is-outside-the-construct-it-belongs-to-lr-54) | a statement is outside the construct it belongs to | LR 5.4 |
| [E-TYP-130](errors-types.md#e-typ-130-an-argument-does-not-belong-to-this-call-lr-58) | an argument does not belong to this call | LR 5.8 |
| [E-TYP-140](errors-types.md#e-typ-140-a-result-is-thrown-away-without-saying-so-lr-55) | a result is thrown away without saying so | LR 5.5 |
| [E-TYP-150](errors-types.md#e-typ-150-an-aspect-does-not-fit-what-it-is-applied-to-lr-118) | an aspect does not fit what it is applied to | LR 11.8 |
| [E-TYP-160](errors-types.md#e-typ-160-the-checker-cannot-tell-which-type-you-mean-lr-610) | the checker cannot tell which type you mean | LR 6.10 |
| [E-TYP-170](errors-types.md#e-typ-170-a-type-parameter-has-no-functions-of-its-own-to-call-lr-610) | a type parameter has no functions of its own to call | LR 6.10 |
| [E-TYP-171](errors-types.md#e-typ-171-an-interface-cannot-be-implemented-for-this-type-lr-95) | an interface cannot be implemented for this type | LR 9.5 |
| [E-TYP-172](errors-types.md#e-typ-172-this-interface-cannot-be-used-with-dynamic-lr-95) | this interface cannot be used with `dynamic` | LR 9.5 |
| [E-TYP-180](errors-types.md#e-typ-180-there-is-no-conversion-between-these-types-lr-613) | there is no conversion between these types | LR 6.13 |
| [E-TYP-181](errors-types.md#e-typ-181-the-value-already-has-this-type-lr-613) | the value already has this type | LR 6.13 |
| [E-TYP-182](errors-types.md#e-typ-182-one-conversion-is-declared-twice-lr-613) | one conversion is declared twice | LR 6.13 |
| [E-TYP-183](errors-types.md#e-typ-183-this-conversion-already-exists-lr-613) | this conversion already exists | LR 6.13 |
| [E-TYP-184](errors-types.md#e-typ-184-a-conversion-cannot-be-declared-for-this-kind-of-type-lr-613) | a conversion cannot be declared for this kind of type | LR 6.13 |
| [E-TYP-185](errors-types.md#e-typ-185-this-function-cannot-be-a-coercion-lr-85) | this function cannot be a coercion | LR 8.5 |
| [E-TYP-186](errors-types.md#e-typ-186-this-parameter-cannot-be-coerced-by-that-name-lr-85) | this parameter cannot be coerced by that name | LR 8.5 |
| [E-TYP-187](errors-types.md#e-typ-187-a-programs-function-cannot-be-variadic-lr-62) | a program's function cannot be variadic | LR 6.2 |
| [E-TYP-190](errors-types.md#e-typ-190-this-type-cannot-be-extended-lr-99) | this type cannot be extended | LR 9.9 |
| [E-TYP-191](errors-types.md#e-typ-191-an-extension-adds-methods-only-lr-99) | an extension adds methods only | LR 9.9 |
| [E-MIX-001](errors-types.md#e-mix-001-two-sources-give-one-method-lr-96) | two sources give one method | LR 9.6 |

## Ranges and patterns

Numbers that must stay in range, and a `match` that must cover every case. [The whole page](errors-refinements.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-REF-001](errors-refinements.md#e-ref-001-the-value-may-be-outside-the-allowed-range-lr-63) | the value may be outside the allowed range | LR 6.3 |
| [E-REF-002](errors-refinements.md#e-ref-002-the-checker-cannot-show-that-this-is-safe-lr-64) | the checker cannot show that this is safe | LR 6.4 |
| [E-REF-003](errors-refinements.md#e-ref-003-a-list-with-a-promised-length-cannot-be-changed-lr-63) | a list with a promised length cannot be changed | LR 6.3 |
| [E-REF-004](errors-refinements.md#e-ref-004-the-checker-already-proves-this-cannot-fail-lr-64) | the checker already proves this cannot fail | LR 6.4 |
| [E-MAT-001](errors-refinements.md#e-mat-001-the-match-does-not-cover-every-case-lr-98) | the `match` does not cover every case | LR 9.8 |
| [E-MAT-002](errors-refinements.md#e-mat-002-a-catch-all-hides-cases-that-can-be-listed-lr-98) | a catch-all hides cases that can be listed | LR 9.8 |
| [E-MAT-003](errors-refinements.md#e-mat-003-alternatives-in-one-arm-bind-a-name-or-have-a-guard-lr-98) | alternatives in one arm bind a name or have a guard | LR 9.8 |
| [E-MAT-004](errors-refinements.md#e-mat-004-a-let-pattern-might-not-match-lr-51) | a `let` pattern might not match | LR 5.1 |
| [E-MAT-005](errors-refinements.md#e-mat-005-a-range-pattern-has-no-valid-range-lr-98) | a range pattern has no valid range | LR 9.8 |
| [E-MAT-006](errors-refinements.md#e-mat-006-an-if-let-pattern-is-not-presentname-lr-52) | an `if let` pattern is not `present(name)` | LR 5.2 |

## Outcomes and obligations

Failures and other things that must be dealt with exactly once. [The whole page](errors-outcomes.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-OBL-001](errors-outcomes.md#e-obl-001-something-that-must-be-handled-is-dropped-lr-101) | something that must be handled is dropped | LR 10.1 |
| [E-OBL-002](errors-outcomes.md#e-obl-002-a-catch-block-ends-without-deciding-lr-104) | a `catch` block ends without deciding | LR 10.4 |
| [E-OBL-003](errors-outcomes.md#e-obl-003-generic-code-would-lose-an-obligation-lr-107) | generic code would lose an obligation | LR 10.7 |
| [E-OBL-005](errors-outcomes.md#e-obl-005-an-obligation-could-be-lost-half-way-lr-124) | an obligation could be lost half way | LR 12.4 |
| [E-OBL-006](errors-outcomes.md#e-obl-006-a-closure-that-can-run-twice-holds-an-obligation-lr-83) | a closure that can run twice holds an obligation | LR 8.3 |
| [E-OBL-007](errors-outcomes.md#e-obl-007-building-one-value-from-another-loses-an-obligation-lr-92) | building one value from another loses an obligation | LR 9.2 |
| [E-OBL-008](errors-outcomes.md#e-obl-008-an-aspect-could-fail-while-it-holds-an-obligation-lr-118) | an aspect could fail while it holds an obligation | LR 11.8 |
| [E-ERR-001](errors-outcomes.md#e-err-001-this-function-may-not-fail-lr-54) | this function may not fail | LR 5.4 |

## Names, modules and packages

What a name means, who may use it, and how files and packages fit together. [The whole page](errors-names.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-NAM-001](errors-names.md#e-nam-001-a-name-leads-nowhere-lr-45-51) | a name leads nowhere | LR 4.5, 5.1 |
| [E-NAM-002](errors-names.md#e-nam-002-this-binding-cannot-be-assigned-lr-51) | this binding cannot be assigned | LR 5.1 |
| [E-NAM-003](errors-names.md#e-nam-003-the-name-is-already-in-use-here-lr-45) | the name is already in use here | LR 4.5 |
| [E-NAM-004](errors-names.md#e-nam-004-the-name-exists-but-it-is-private-lr-44) | the name exists, but it is private | LR 4.4 |
| [E-NAM-005](errors-names.md#e-nam-005-main-asks-for-something-the-runtime-cannot-give-lr-46) | `main` asks for something the runtime cannot give | LR 4.6 |
| [E-NAM-006](errors-names.md#e-nam-006-main-asks-for-the-same-thing-twice-lr-46) | `main` asks for the same thing twice | LR 4.6 |
| [E-NAM-007](errors-names.md#e-nam-007-an-import-is-not-used-lr-43) | an import is not used | LR 4.3 |
| [E-NAM-008](errors-names.md#e-nam-008-a-source-file-is-ignored-lr-42) | a source file is ignored | LR 4.2 |
| [E-NAM-010](errors-names.md#e-nam-010-an-import-path-could-mean-two-packages-lr-43) | an import path could mean two packages | LR 4.3 |
| [E-NAM-011](errors-names.md#e-nam-011-two-files-are-the-same-module-lr-42) | two files are the same module | LR 4.2 |
| [E-NAM-012](errors-names.md#e-nam-012-two-errors-have-the-same-code-lr-103) | two errors have the same code | LR 10.3 |
| [E-NAM-013](errors-names.md#e-nam-013-an-errors-code-is-empty-lr-103) | an error's code is empty | LR 10.3 |
| [E-NAM-014](errors-names.md#e-nam-014-a-backslash-that-is-not-an-escape-lr-36) | a backslash that is not an escape | LR 3.6 |
| [E-NAM-020](errors-names.md#e-nam-020-the-lockfile-and-the-manifests-disagree-lr-41) | the lockfile and the manifests disagree | LR 4.1 |
| [E-NAM-021](errors-names.md#e-nam-021-something-the-lockfile-pins-has-changed-lr-41) | something the lockfile pins has changed | LR 4.1 |
| [E-NAM-030](errors-names.md#e-nam-030-the-target-does-not-have-this-module-lr-41) | the target does not have this module | LR 4.1 |
| [E-NAM-031](errors-names.md#e-nam-031-a-standard-package-at-a-version-that-does-not-exist-lr-41) | a standard package at a version that does not exist | LR 4.1 |
| [E-NAM-032](errors-names.md#e-nam-032-a-package-brings-a-build-script-lr-41) | a package brings a build script | LR 4.1 |
| [E-NAM-034](errors-names.md#e-nam-034-a-declaration-needs-a-kit-that-is-not-installed-lr-16) | a declaration needs a kit that is not installed | LR 16 |
| [E-ARC-001](errors-names.md#e-arc-001-an-inner-layer-imports-an-outer-one-lr-47) | an inner layer imports an outer one | LR 4.7 |
| [E-ARC-002](errors-names.md#e-arc-002-an-inner-layer-imports-a-platform-kit-lr-47) | an inner layer imports a platform kit | LR 4.7 |
| [E-ARC-003](errors-names.md#e-arc-003-an-inner-layer-holds-authority-lr-47) | an inner layer holds authority | LR 4.7 |
| [E-ARC-004](errors-names.md#e-arc-004-the-architecture-itself-is-not-right-lr-47) | the architecture itself is not right | LR 4.7 |

## Effects and capabilities

What a call may do, as its head says. [The whole page](errors-effects.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-EFF-001](errors-effects.md#e-eff-001-the-body-does-more-than-the-head-allows-lr-111) | the body does more than the head allows | LR 11.1 |
| [E-EFF-010](errors-effects.md#e-eff-010-the-function-has-no-right-to-do-this-lr-116) | the function has no right to do this | LR 11.6 |
| [E-EFF-020](errors-effects.md#e-eff-020-this-would-block-the-thread-that-everything-waits-on-lr-111) | this would block the thread that everything waits on | LR 11.1 |
| [E-EFF-030](errors-effects.md#e-eff-030-observing-the-function-would-break-its-noalloc-lr-114) | observing the function would break its `noalloc` | LR 11.4 |
| [E-EFF-040](errors-effects.md#e-eff-040-a-change-takes-a-promise-away-from-callers-lr-113) | a change takes a promise away from callers | LR 11.3 |
| [E-EFF-050](errors-effects.md#e-eff-050-a-contract-contradicts-itself-lr-115) | a contract contradicts itself | LR 11.5 |
| [E-EFF-060](errors-effects.md#e-eff-060-a-failure-escapes-that-the-fails-list-does-not-name-lr-81) | a failure escapes that the `fails` list does not name | LR 8.1 |
| [E-EFF-070](errors-effects.md#e-eff-070-an-exported-function-could-promise-more-lr-113) | an exported function could promise more | LR 11.3 |
| [E-EFF-080](errors-effects.md#e-eff-080-a-let-mut-where-a-team-has-chosen-to-avoid-them-lr-112) | a `let mut`, where a team has chosen to avoid them | LR 11.2 |

## `defer`, async and tasks

Work that runs later, or beside the code that started it. [The whole page](errors-async.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-DEF-001](errors-async.md#e-def-001-a-defer-tries-to-leave-the-function-lr-121) | a `defer` tries to leave the function | LR 12.1 |
| [E-DEF-002](errors-async.md#e-def-002-a-defer-needs-a-value-that-is-moved-away-lr-121) | a `defer` needs a value that is moved away | LR 12.1 |
| [E-ASY-001](errors-async.md#e-asy-001-a-task-leaves-the-scope-that-started-it-lr-123) | a task leaves the scope that started it | LR 12.3 |
| [E-ASY-002](errors-async.md#e-asy-002-a-lock-is-held-while-the-task-waits-lr-123) | a lock is held while the task waits | LR 12.3 |
| [E-ASY-003](errors-async.md#e-asy-003-a-task-takes-something-that-is-not-safe-to-take-lr-127) | a task takes something that is not safe to take | LR 12.7 |

## Syntax and embedded HTML

The text is not Fortis yet, or a block's HTML is not sound. [The whole page](errors-syntax.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-SYN-000](errors-syntax.md#e-syn-000-this-is-not-a-fortis-sentence-lr-32) | this is not a Fortis sentence | LR 3.2 |
| [E-SYN-001](errors-syntax.md#e-syn-001-there-are-no-semicolons-lr-32) | there are no semicolons | LR 3.2 |
| [E-SYN-002](errors-syntax.md#e-syn-002-this-name-is-a-keyword-lr-34) | this name is a keyword | LR 3.4 |
| [E-SYN-004](errors-syntax.md#e-syn-004-mixed-operators-need-brackets-lr-56) | mixed operators need brackets | LR 5.6 |
| [E-SYN-010](errors-syntax.md#e-syn-010-a-fenced-block-has-no-tag-or-no-end-lr-38) | a fenced block has no tag, or no end | LR 3.8 |
| [E-SYN-011](errors-syntax.md#e-syn-011-a-line-of-a-block-is-not-indented-far-enough-lr-38) | a line of a block is not indented far enough | LR 3.8 |
| [E-SYN-012](errors-syntax.md#e-syn-012-the-start-of-a-block-is-malformed-lr-38) | the start of a block is malformed | LR 3.8 |
| [E-SYN-013](errors-syntax.md#e-syn-013-a-hole-has-no-proper-expression-lr-38) | a hole has no proper expression | LR 3.8 |
| [E-SYN-014](errors-syntax.md#e-syn-014-the-words-of-a-head-are-in-the-wrong-order-lr-81) | the words of a head are in the wrong order | LR 8.1 |
| [E-EMB-001](errors-syntax.md#e-emb-001-the-blocks-language-is-not-imported-lr-38) | the block's language is not imported | LR 3.8 |
| [E-EMB-002](errors-syntax.md#e-emb-002-the-html-is-not-well-formed-lr-161) | the HTML is not well formed | LR 16.1 |
| [E-EMB-003](errors-syntax.md#e-emb-003-a-hole-is-in-a-place-that-cannot-be-made-safe-lr-161) | a hole is in a place that cannot be made safe | LR 16.1 |
| [E-EMB-004](errors-syntax.md#e-emb-004-the-value-does-not-fit-the-hole-lr-161) | the value does not fit the hole | LR 16.1 |

## Observation and tests

What records must hold, and what a test may use. [The whole page](errors-testing.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-OBS-001](errors-testing.md#e-obs-001-a-required-field-may-be-missing-from-the-record-lr-13) | a required field may be missing from the record | LR 13 |
| [E-OBS-010](errors-testing.md#e-obs-010-a-field-is-captured-twice-lr-13) | a field is captured twice | LR 13 |
| [E-OBS-011](errors-testing.md#e-obs-011-a-capture-is-inside-a-loop-lr-13) | a `capture` is inside a loop | LR 13 |
| [E-OBS-012](errors-testing.md#e-obs-012-this-cannot-be-captured-here-lr-13) | this cannot be captured here | LR 13 |
| [E-TST-001](errors-testing.md#e-tst-001-the-test-tool-cannot-invent-values-of-this-type-lr-14) | the test tool cannot invent values of this type | LR 14 |
| [E-TST-002](errors-testing.md#e-tst-002-a-test-asks-for-a-capability-that-it-cannot-have-lr-14) | a test asks for a capability that it cannot have | LR 14 |
| [E-TST-003](errors-testing.md#e-tst-003-a-snapshot-has-no-single-file-of-its-own-lr-14) | a snapshot has no single file of its own | LR 14 |

## Kits

Web services, background jobs, stored data, dependency injection and telemetry plans. [The whole page](errors-kits.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-HTTP-001](errors-kits.md#e-http-001-two-routes-match-the-same-request-platform-41) | two routes match the same request | Platform 4.1 |
| [E-HTTP-002](errors-kits.md#e-http-002-a-request-or-response-type-has-no-wire-form-platform-41) | a request or response type has no wire form | Platform 4.1 |
| [E-HTTP-003](errors-kits.md#e-http-003-the-routes-path-template-is-not-valid-platform-41) | the route's path template is not valid | Platform 4.1 |
| [E-HTTP-004](errors-kits.md#e-http-004-the-path-names-a-value-that-only-the-server-supplies-platform-41) | the path names a value that only the server supplies | Platform 4.1 |
| [E-HTTP-005](errors-kits.md#e-http-005-a-routes-limit-is-not-a-usable-constant-platform-41) | a route's limit is not a usable constant | Platform 4.1 |
| [E-HTTP-006](errors-kits.md#e-http-006-the-openapi-document-cannot-describe-a-route-platform-44) | the OpenAPI document cannot describe a route | Platform 4.4 |
| [E-APP-001](errors-kits.md#e-app-001-the-application-block-is-not-well-formed-platform-23) | the `application` block is not well formed | Platform 2.3 |
| [E-APP-002](errors-kits.md#e-app-002-an-application-entry-names-the-wrong-kind-of-thing-platform-23) | an `application` entry names the wrong kind of thing | Platform 2.3 |
| [E-APP-003](errors-kits.md#e-app-003-a-readiness-check-has-the-wrong-shape-platform-23) | a readiness check has the wrong shape | Platform 2.3 |
| [E-APP-004](errors-kits.md#e-app-004-a-counted-schema-has-a-label-with-too-many-values-platform-23) | a counted schema has a label with too many values | Platform 2.3 |
| [E-APP-005](errors-kits.md#e-app-005-a-queue-names-no-job-the-application-runs-platform-23) | a queue names no job the application runs | Platform 2.3 |
| [E-JOB-001](errors-kits.md#e-job-001-a-jobs-or-schedules-value-is-not-usable-platform-55) | a job's or schedule's value is not usable | Platform 5.5 |
| [E-JOB-002](errors-kits.md#e-job-002-a-job-takes-or-returns-the-wrong-things-platform-55) | a job takes or returns the wrong things | Platform 5.5 |
| [E-FORM-001](errors-kits.md#e-form-001-a-form-field-must-be-named-by-a-literal-platform-41) | a form field must be named by a literal | Platform 4.1 |
| [E-DATA-001](errors-kits.md#e-data-001-the-models-table-is-missing-or-badly-named-platform-51) | the model's table is missing or badly named | Platform 5.1 |
| [E-DATA-002](errors-kits.md#e-data-002-the-models-key-is-missing-repeated-or-optional-platform-51) | the model's key is missing, repeated or optional | Platform 5.1 |
| [E-DATA-003](errors-kits.md#e-data-003-the-columns-type-cannot-be-stored-platform-51) | the column's type cannot be stored | Platform 5.1 |
| [E-DATA-004](errors-kits.md#e-data-004-the-columns-default-does-not-fit-the-column-platform-51) | the column's default does not fit the column | Platform 5.1 |
| [E-DATA-005](errors-kits.md#e-data-005-two-names-in-the-model-collide-platform-51) | two names in the model collide | Platform 5.1 |
| [E-DATA-006](errors-kits.md#e-data-006-a-where-argument-is-not-a-column-it-can-compare-platform-51) | a `where` argument is not a column it can compare | Platform 5.1 |
| [E-DATA-007](errors-kits.md#e-data-007-a-models-key-cannot-change-platform-51) | a model's key cannot change | Platform 5.1 |
| [E-DI-001](errors-kits.md#e-di-001-nothing-provides-what-a-class-asks-for-platform-33) | nothing provides what a class asks for | Platform 3.3 |
| [E-DI-002](errors-kits.md#e-di-002-two-bindings-fit-equally-well-platform-33) | two bindings fit equally well | Platform 3.3 |
| [E-DI-003](errors-kits.md#e-di-003-a-child-binding-must-say-that-it-replaces-its-parents-platform-33) | a child binding must say that it replaces its parent's | Platform 3.3 |
| [E-DI-004](errors-kits.md#e-di-004-replaces-has-nothing-to-replace-platform-33) | `replaces` has nothing to replace | Platform 3.3 |
| [E-DI-005](errors-kits.md#e-di-005-a-long-lived-value-depends-on-a-short-lived-one-platform-32) | a long-lived value depends on a short-lived one | Platform 3.2 |
| [E-DI-006](errors-kits.md#e-di-006-the-classes-need-each-other-to-be-built-platform-34) | the classes need each other to be built | Platform 3.4 |
| [E-DI-008](errors-kits.md#e-di-008-an-unknown-lifetime-or-parent-platform-35) | an unknown lifetime or parent | Platform 3.5 |
| [E-DI-009](errors-kits.md#e-di-009-the-context-cannot-build-this-class-platform-31) | the context cannot build this class | Platform 3.1 |
| [E-DI-010](errors-kits.md#e-di-010-the-contexts-body-is-not-valid-platform-31) | the context's body is not valid | Platform 3.1 |
| [E-DI-011](errors-kits.md#e-di-011-lazy-injection-is-not-available-platform-34) | lazy injection is not available | Platform 3.4 |
| [E-TEL-001](errors-kits.md#e-tel-001-a-plans-value-does-not-fit-the-field-platform-64) | a plan's value does not fit the field | Platform 6.4 |
| [E-TEL-002](errors-kits.md#e-tel-002-the-plan-names-a-schema-or-field-that-does-not-exist-platform-64) | the plan names a schema or field that does not exist | Platform 6.4 |
| [E-TEL-003](errors-kits.md#e-tel-003-an-up-down-metric-does-not-say-when-things-start-and-end-platform-64) | an up-down metric does not say when things start and end | Platform 6.4 |
| [E-TEL-004](errors-kits.md#e-tel-004-the-plan-itself-is-not-well-formed-platform-64) | the plan itself is not well formed | Platform 6.4 |
| [E-TEL-005](errors-kits.md#e-tel-005-the-plan-uses-a-field-that-its-privacy-rules-hide-platform-64) | the plan uses a field that its privacy rules hide | Platform 6.4 |
| [E-TEL-006](errors-kits.md#e-tel-006-a-changed-metric-keeps-its-old-name-platform-64) | a changed metric keeps its old name | Platform 6.4 |
| [E-TEL-007](errors-kits.md#e-tel-007-a-fields-privacy-rule-changed-after-records-were-taken-platform-64) | a field's privacy rule changed after records were taken | Platform 6.4 |
| [E-TEL-008](errors-kits.md#e-tel-008-a-query-names-a-metric-the-program-does-not-have-platform-68) | a query names a metric the program does not have | Platform 6.8 |
| [E-TEL-009](errors-kits.md#e-tel-009-a-query-names-a-label-its-metric-does-not-have-platform-68) | a query names a label its metric does not have | Platform 6.8 |
| [E-TEL-010](errors-kits.md#e-tel-010-a-query-names-a-value-its-label-never-takes-platform-68) | a query names a value its label never takes | Platform 6.8 |
| [E-TEL-011](errors-kits.md#e-tel-011-the-query-or-the-file-cannot-be-read-platform-68) | the query or the file cannot be read | Platform 6.8 |
| [E-TEL-012](errors-kits.md#e-tel-012-a-generated-file-is-out-of-date-platform-68) | a generated file is out of date | Platform 6.8 |
| [E-TEL-013](errors-kits.md#e-tel-013-the-program-serves-nothing-to-watch-platform-68) | the program serves nothing to watch | Platform 6.8 |

## Limits, tracing and the toolchain

Inputs that are too large, links to a specification, documentation that no longer fits its code, and faults of the
toolchain itself. [The whole page](errors-tools.md).

| Code | What went wrong | Rule |
|---|---|---|
| [E-TRC-001](errors-tools.md#e-trc-001-a-link-names-an-item-that-does-not-exist-lr-41) | a link names an item that does not exist | LR 4.1 |
| [E-TRC-002](errors-tools.md#e-trc-002-nothing-implements-this-item-lr-41) | nothing implements this item | LR 4.1 |
| [E-TRC-003](errors-tools.md#e-trc-003-this-exported-declaration-implements-nothing-lr-41) | this exported declaration implements nothing | LR 4.1 |
| [E-TRC-004](errors-tools.md#e-trc-004-a-link-or-a-feature-is-in-the-wrong-place-lr-41) | a link or a feature is in the wrong place | LR 4.1 |
| [E-DOC-001](errors-tools.md#e-doc-001-a-name-in-the-documentation-names-nothing-lr-37) | a name in the documentation names nothing | LR 3.7 |
| [E-DOC-002](errors-tools.md#e-doc-002-the-documentation-claims-a-failure-the-function-cannot-have-lr-37) | the documentation claims a failure the function cannot have | LR 3.7 |
| [E-DOC-003](errors-tools.md#e-doc-003-a-fortis-block-in-the-documentation-does-not-parse-lr-37) | a `fortis` block in the documentation does not parse | LR 3.7 |
| [E-DOC-004](errors-tools.md#e-doc-004-a-word-in-backticks-names-nothing-lr-37) | a word in backticks names nothing | LR 3.7 |
| [E-LIM-001](errors-tools.md#e-lim-001-a-generic-function-never-stops-growing-lr-610) | a generic function never stops growing | LR 6.10 |
| [E-LIM-002](errors-tools.md#e-lim-002-a-source-file-is-too-large-or-too-deeply-nested-lr-31) | a source file is too large or too deeply nested | LR 3.1 |
| [E-LIM-003](errors-tools.md#e-lim-003-the-manifest-is-too-large-lr-41) | the manifest is too large | LR 4.1 |
| [E-LIM-004](errors-tools.md#e-lim-004-the-lockfile-is-too-large-lr-41) | the lockfile is too large | LR 4.1 |
| [E-LIM-005](errors-tools.md#e-lim-005-a-json-file-for-the-toolchain-is-too-large-lr-41) | a JSON file for the toolchain is too large | LR 4.1 |
| [E-INT-001](errors-tools.md#e-int-001-the-toolchain-met-a-defect-of-its-own-lr-41) | the toolchain met a defect of its own | LR 4.1 |
| [E-INT-002](errors-tools.md#e-int-002-the-generated-rust-does-not-compile-lr-41) | the generated Rust does not compile | LR 4.1 |
| [E-INT-003](errors-tools.md#e-int-003-the-native-build-cannot-find-a-tool-lr-41) | the native build cannot find a tool | LR 4.1 |
| [E-INT-004](errors-tools.md#e-int-004-pool-work-runs-on-the-schedulers-thread-lr-41-125) | pool work runs on the scheduler's thread | LR 4.1, 12.5 |

## Codes that no tool reports yet (Platform 4.5, Platform 5.1)

The Platform Specification names two warnings for features that have not shipped. No version up to 1.0 reports them, so
they have no entry. Every other code of the Language Reference and the Platform Specification is in the tables above.

| Code | What it will be for | Rule |
|---|---|---|
| W-DATA-001 | a loop that loads a model's related rows one at a time; relations between models are planned for v1.3 | Platform 5.1 |
| W-HTTP-002 | a request parameter with the name of a model's key, timestamp or foreign key, in a handler that writes the model | Platform 4.5 |
