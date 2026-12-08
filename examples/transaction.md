# Work that has to be finished

Forget to commit, and this program does not check. A `Tx` cannot simply be dropped: success has to commit it, and a failure abandons it on the way out.

`transaction.ft`, from `docs/guide/12-async.md#10`:

```fortis
import fortis.host { Console }

export error Odd {
  code: "demo.odd"
}

export class Tx implements Abandonable {
  witness: Must
  export console: Shared[Console]
  export func begin(console: Shared[Console]) Tx {
    console.print("begin")
    return Tx(witness: Must.create(), console: console.retain())
  }
  export func commit(owned self) {
    self.console.print("commit")
    let Tx(witness: w, console: c) = move self
    Must.discharge(move w)
  }
  func abandon(owned self) {
    self.console.print("abandon")
    let Tx(witness: w, console: c) = move self
    Must.discharge(move w)
  }
}

try func step(console: Shared[Console], n: Int) Int {
  console.print("step ${n}")
  if n % 2 == 1 {
    fail Odd()
  }
  return n
}

try func work(console: Shared[Console], n: Int) Int {
  let tx = Tx.begin(console)
  let v = step(console, n) or fail
  move tx.commit()
  return v
}

try func main(out: Console) {
  let console = Shared.create(move out)
  discard work(console, 2) or fail
  discard work(console, 1) or fail
}
```

Expected output:

```
begin
step 2
commit
begin
step 1
abandon
```

The program ends with status 1.

Review notes:

1. **It cannot be dropped**: The `Must` field makes every `Tx` an obligation. Letting one go out of scope is an error. (line 8)
2. **What a failure does**: `abandon` runs when the work is left by a failure, or cancelled. (lines 7, 19–23)
3. **Commit uses it up**: `owned self` takes the transaction, so it cannot be committed twice. (lines 14–18)
4. **It may fail here**: `tx` is open when `step` fails. The failure goes up, and `abandon` runs first. (line 36)
5. **It must succeed here**: Leave this line out, and the checker refuses `work` with `E-OBL-001`. (line 37)
6. **The second call fails**: `main` passes the failure on, so the program ends with status 1, after `abandon`. (line 44)

The chapter that teaches it: [Cleanup, async and concurrency](/docs/guide/12-async.md#cancellation).
