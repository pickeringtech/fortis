# Code that cannot allocate

`noalloc` is a promise that the compiler checks, and the capacity is part of the type. It suits code that must not touch the heap.

`readings.ft`, from `docs/guide/06-types.md#22`:

```fortis
import fortis.host { Console }

noalloc try func remember(recent: editable FixedList[Int, 3], reading: Int) {
  recent.push(reading) or fail
}

try recovers func main(console: Console) {
  let mut recent: FixedList[Int, 3] = FixedList.default()
  for reading in List.of(12, 15, 11) {
    remember(editable recent, reading) or fail
  }
  remember(editable recent, 19) catch e {
    console.print("a fourth reading: ${e.code}")
    report e
    recover Void
  }
  console.print("${recent}: ${recent.count()} kept, first ${recent.first() ?? 0}")
  let mut codes: FixedMap[String, Int, 2] = FixedMap.default()
  codes.set("ok", 200) or fail
  codes.set("missing", 404) or fail
  codes.set("ok", 204) or fail
  console.print("${codes}, ok is ${codes.get("ok") ?? 0}")
}
```

Expected output:

```
a fourth reading: collection.full
[12, 15, 11]: 3 kept, first 12
{ok: 204, missing: 404}, ok is 204
```

Review notes:

1. **No allocation, checked**: A `noalloc` function that allocates, or calls one that does, is refused. (line 3)
2. **The size is in the type**: `FixedList[Int, 3]` holds up to three items, stored in place. (lines 3, 8)
3. **Changed where you can see it**: `editable recent` at the call says that `remember` changes the list. (lines 10, 12)
4. **Full is a failure**: A fourth reading fails with `collection.full`, and the list stays as it was. (lines 12–16)
5. **Maps work the same way**: Setting `ok` again replaces its value, which needs no more room. (lines 18–21)

The chapter that teaches it: [Types](/docs/guide/06-types.md#fixed-capacity-lists-and-maps).
