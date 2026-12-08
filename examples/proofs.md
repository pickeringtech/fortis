# Indexes proved before it runs

`xs[i]` is accepted only where the checker can prove that `i` is inside the list. No bounds error is left to happen at run time.

`positives.ft`, from `docs/guide/06-proofs.md#10`:

```fortis
import fortis.host { Console }

pure func positives(xs: List[Int]) Int {
  let mut found: Int<0..1000000> = 0
  for i in 0..<xs.count() {
    if xs[i] > 0 && found < 1000000 {
      found = found + 1
    }
  }
  return found
}

pure func itemOr(xs: List[Int], i: Int, fallback: Int) Int {
  if i >= 0 && i < xs.count() {
    return xs[i]
  }
  return fallback
}

func main(console: Console) {
  let xs = List.of(3, -1, 4, -1, 5)
  console.print("${positives(xs)} positive; xs[2] = ${itemOr(xs, 2, 0)}; xs[9] = ${itemOr(xs, 9, 0)}")
}
```

Expected output:

```
3 positive; xs[2] = 4; xs[9] = 0
```

Review notes:

1. **A range in the type**: `found` may hold 0 to 1,000,000, and everything assigned to it has to fit. (line 4)
2. **Proved by the loop**: `0..<xs.count()` keeps `i` inside the list, so `xs[i]` needs no check of its own. (lines 5–6)
3. **Proved by the test**: `found < 1000000` holds on this line, so adding 1 still fits. Without the test, the addition is refused. (lines 6–7)
4. **An index from outside**: Nothing is known about this `i`, so both comparisons are needed. Leave one out, and `xs[i]` is refused. (lines 14–15)

The chapter that teaches it: [Proving arithmetic and indexing](/docs/guide/06-proofs.md#indexing).
