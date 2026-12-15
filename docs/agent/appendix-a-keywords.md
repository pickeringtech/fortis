# Keyword inventory (LR A)

<!-- covers: LR A -->
*Agent mode. Human mode: [Keywords](../guide/appendix-a-keywords.md). Source of truth: LR A, LR 3.4.*

## Rules

| Rule | Statement | LR |
|---|---|---|
| LANG-03-04 | Every word below is reserved in every declaration and binding position (variable, parameter, field, type, declaration name), except the name of a method or associated function; after `.` every word is a member name (`memberName`). The lexer never reclassifies a keyword. | LR 3.4, LR A |

## Inventory

| Group | Words | LR |
|---|---|---|
| Declarations | `func` `fn` `let` `mut` `const` `type` `alias` `class` `trivial` `enum` `error` `interface` `mixin` `implement` `implements` `with` `derive` `requires` `forbids` `excludes` `contract` `aspect` `needs` `before` `after` `on` `metadata` `lifetime` `from` `where` `export` `import` `as` | LR A |
| Modifiers | `pure` `noalloc` `async` `try` `recovers` `editable` `owned` `dynamic` `linear` `trusted` `once` | LR A |
| Ownership | `copy` `move` | LR A |
| Control | `if` `else` `while` `for` `in` `loop` `break` `continue` `return` `fail` `give` `recover` `match` `when` `otherwise` `is` `or` `catch` `discard` `defer` `await` `scope` | LR A |
| Values | `true` `false` `null` `present` `success` `failure` `self` `Self` | LR A |
| Observation | `capture` `record` `report` `observation` `required` `version` `encoding` | LR A |
| Testing | `test` `cases` `property` `forall` `fuzz` `bench` `expect` | LR A |
| Kit heads (reserved by the core) | `application` `context` `model` `component` `view` `explore`; in head bodies `inject` `provide` `action` `resource` | LR A, LR 16 |
| Contextual, not reserved | `launch` `launchParallel` `launchBlocking` `detach` `retain` `validate` `checkpoint` `join` `annotate` `cleanup` `capability` `lazy` `state`; the head prefixes `server` `client` `hybrid` (LR 16); `api`, kept free for a later version's API contracts head (an ordinary name in 1.x; `api Name {` at a module's top level is rejected; X-1344); `log` (the log statements `log.info`/`log.warn`/`log.error`, LR 13) | LR A |

## Diagnostics

| Code | Trigger | Correction | LR |
|---|---|---|---|
| E-SYN-002 | a keyword in a declaration or binding position (`let match`, a field `from`, a parameter `type`) | rename (`pattern`, `start`, `kind`); a method may keep the keyword name | LR 3.4 |

Tool behaviour: one check gives an `E-SYN-002` record for every keyword used as a name in a module, in source order
(up to 100), then the `E-SYN-000` of the first other syntax error past them, if any. Two limits: a keyword whose
statement still fails when it is read as a name (`let model = = 1`, a parameter list over several lines with another
mistake) gets that statement's `E-SYN-000` at the keyword instead; and a keyword inside a string's interpolation hole is
judged once no other is left, the first such hole only, so fix and check again (D-2975). The rule itself is LR 3.4.

## Correction patterns

### E-SYN-002: keyword as a binding (LR 3.4)

```fortis
// reject: E-SYN-002
pure func span(start: Int, end: Int) Int {
  let match = end            // reject: E-SYN-002
  return match               // reject: E-SYN-002
}

test "span" {
  expect span(1, 4) == 4
}
```

```fortis
// accept
pure func span(start: Int, end: Int) Int {
  let last = end
  return last
}

test "span" {
  expect span(1, 4) == 4
}
```

### E-SYN-002: keyword as a field; keep it as a method (LR 3.4, LR A)

```fortis
// reject: E-SYN-002
class Span {
  export from: Int           // reject: E-SYN-002
}

test "span" {
  expect Span(from: 1).from == 1   // reject: E-SYN-002
}
```

```fortis
// accept
class Span {
  export start: Int
  export pure func from(start: Int) Span => Span(start)
  export pure func where(self, n: Int) Int => n
}

test "span" {
  let s = Span.from(1)
  expect s.start == 1
  expect s.where(4) == 4
}
```
