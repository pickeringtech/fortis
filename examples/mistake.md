# A mistake, caught and explained

This program uses a list after giving it away. The checker refuses it before it runs, and says which line, which value and which rule.

`basket.ft`, from `docs/guide/errors.md#1`:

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

`fortis check --format text basket.ft` says:

```
basket.ft:8:11: error E-OWN-020 [LANG-07-04] (Ownership, violated): `items` was moved and is used again (read)
    conflict: "use after move"
    loan_region: ""
    place: "items"
    spans: "items"
```

Review notes:

1. **Given away**: `owned` says that `total` takes the list for good. (line 3)
2. **Moved, in writing**: `move items` hands the list over. The name `items` holds nothing after this line. (line 7)
3. **Refused**: Reading `items` again is an error now, not a crash later. The record below gives the line, the column, the code and the reason. (line 8)
4. **Held to it**: `// reject:` is the documentation's own mark. Both checkers must report exactly this code on this line, or the documentation check fails. (lines 1, 8)

The chapter that teaches it: [Error codes, explained](/docs/guide/errors.md#reading-a-record-lr-74).
