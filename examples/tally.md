# Maps, lists and closures

A program that counts words: state behind methods, a map, two kinds of closure and an answer that may be missing.

`tally.ft`, from `docs/guide/worked-examples.md#1`:

```fortis
import fortis.host { Console }
import fortis.text { Text, Builder }

class Entry {
  export word: String
  export count: Int
}

class Tally {
  counts: Map[String, Int]
  order: List[String]

  export pure func empty() Tally => Tally(counts: Map.default(), order: List.default())

  export func add(editable self, word: StringView) {
    let seen = self.counts.get(word) ?? 0
    if seen == 0 {
      self.order.push(word as String)
    }
    self.counts.set(word as String, Int.saturatingAdd(seen, 1))
  }

  export pure func entries(self) List[Entry] {
    let mut out: List[Entry] = List.default()
    for word in self.order {
      let n = self.counts.get(word) ?? 0
      out.push(Entry(word: copy word, count: n))
    }
    return out
  }
}

pure func mostFrequent(entries: ListView[Entry]) Entry? {
  let mut best: Entry? = null
  let mut bestCount = 0
  for entry in entries {
    if entry.count > bestCount {
      best = Entry(word: copy entry.word, count: entry.count)
      bestCount = entry.count
    }
  }
  return best
}

func main(console: Console) {
  let mut tally = Tally.empty()
  for word in Text.words("the cat and the hat and the bat") {
    tally.add(word)
  }
  let entries = tally.entries()
  for entry in entries {
    console.print("${entry.word}: ${entry.count}")
  }

  let threshold = 2
  let repeated = entries.countWhere(fn[threshold](e: Entry) Bool => e.count >= threshold)
  console.print("${repeated} words occur at least ${threshold} times")

  let mut summary = Builder.create()
  {
    let mut describe = fn mut[editable summary](e: Entry) Void {
      summary.append("[${e.word} ${e.count}]")
    }
    for entry in entries {
      describe(entry)
    }
  }
  console.print(summary.finish())

  match mostFrequent(entries) {
    present(top) => console.print("most frequent: ${top.word}")
    null => console.print("no words")
  }
}
```

Expected output:

```
the: 3
cat: 1
and: 2
hat: 1
bat: 1
2 words occur at least 2 times
[the 3][cat 1][and 2][hat 1][bat 1]
most frequent: the
```

Review notes:

1. **State behind methods**: The fields are not exported, so other modules can change a `Tally` only through `add`. (lines 10–11, 15)
2. **A missing key has an answer**: `get` gives null for a word not seen yet, and `?? 0` says what that means. (lines 16, 26)
3. **A copy is always written**: `copy word` allocates, so it is never done behind your back. (lines 27, 38)
4. **Perhaps nothing**: `Entry?` says that there may be no entry, and the `match` has to deal with null. (lines 33, 70–73)
5. **What a closure takes**: `fn[threshold]` lists what it uses from around it. `fn mut[editable summary]` says that it changes something. (lines 56, 61)
6. **The loan ends at the brace**: `describe` holds `summary` until the block ends. After it, `summary` is free again. (lines 60–68)

The chapter that teaches it: [Worked examples](/docs/guide/worked-examples.md#a-word-tally).
