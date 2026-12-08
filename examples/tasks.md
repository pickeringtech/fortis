# Tasks that end with their scope

Concurrent work lives inside a block. When the block has ended, each of its tasks has finished or been cancelled, and none is left running.

`batches.ft`, from `docs/guide/worked-examples.md#5`:

```fortis
import fortis.host { Console }

export error Empty {
  code: "stats.empty"
}

async try func total(readings: owned List[Int]) Int {
  if readings.isEmpty() {
    fail Empty()
  }
  let mut sum = 0
  for r in readings {
    sum = sum + r or fail
  }
  return sum
}

async func peak(readings: owned List[Int]) Int? {
  let mut best: Int? = null
  for r in readings {
    let current = best ?? r
    if r >= current {
      best = r
    }
  }
  return best
}

async try func sumAll(console: Console, a: owned List[Int], b: owned List[Int]) Int {
  scope tasks {
    let first = tasks.launch(total(move a))
    let second = tasks.launch(total(move b))
    let x = await first or fail
    let y = await second or fail
    console.print("batch totals ${x} and ${y}")
    return x + y or fail
  }
}

async try func main(console: Console) {
  defer {
    console.print("finished")
  }
  let all = await sumAll(console, List.of(3, 5, 8), List.of(13, 21)) or fail
  console.print("grand total ${all}")

  let peaks = await join(peak(List.of(4, 9, 2)), peak(List.default()))
  console.print("peaks ${peaks.0 ?? -1} and ${peaks.1 ?? -1}")

  let empty = await sumAll(console, List.of(1), List.default()) catch f {
    console.print("could not sum: ${f.code}")
    report f
    recover 0
  }
  console.print("after the failure: ${empty}")
}
```

Expected output:

```
batch totals 16 and 34
grand total 50
peaks 9 and -1
could not sum: stats.empty
after the failure: 0
finished
```

Review notes:

1. **A block that owns its tasks**: `scope` starts two sums, and neither task can leave it. (lines 30–32)
2. **Each task has its own data**: `move a` gives the batch to its task, so no two tasks share one. (lines 31–32)
3. **Waiting and failing show**: `await first or fail` takes the result or leaves, and leaving cancels what is still running. (lines 33–34)
4. **Two futures, no scope**: `join` waits for both and gives both results. (line 47)
5. **A batch with nothing in it**: The failure from inside the scope arrives here. It is reported, and the program goes on. (lines 50–54)
6. **Always last**: `defer` prints `finished` whichever way `main` ends. (lines 41–43)

The chapter that teaches it: [Cleanup, async and concurrency](/docs/guide/12-async.md#structured-scopes-and-launch).
