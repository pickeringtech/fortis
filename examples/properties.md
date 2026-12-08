# Tests beside the code

One file holds an order's rules, its price and the tests for both. The property is tried on orders that the runner makes from the types.

`orders.ft`, from `examples/showcase/v0.2.0-orders.ft`:

```fortis
import fortis.host { Console }

const maxQuantity = 20
enum Size derive Equatable, convert from String {
  Small
  Large
}
class Order {
  export size: Size
  export quantity: Int<1..maxQuantity>
}
error BadLine {
  code: "orders.separator"
}
error Closed {
  code: "orders.closed"
}
error SoldOut {
  code: "orders.sold_out"
}

try func parse(line: StringView) Order {
  let (size, text) = line.splitOnce(",") or fail BadLine()
  return Order(size: size as Size or fail, quantity: text as Int<1..maxQuantity> or fail)
}
examples {
  test "a readable order" {
    let order = parse("large,2")
    expect order.size == Large
    expect order.quantity == 2
  }
  test "a missing separator fails" {
    expect parse("large") fails BadLine
  }
  test "a quantity outside the domain fails" {
    expect "21" as Int<1..maxQuantity> fails
  }
}

pure func price(order: Order) Int {
  let unitPrice = if order.size == Large { give 350 } else { give 250 }
  return order.quantity * unitPrice
}

pure try func reserve(order: Order, open: Bool) Int fails Closed, SoldOut {
  if !open { fail Closed() }
  if order.quantity > 8 { fail SoldOut() }
  return price(order)
}

pure recovers func quoted(order: Order, open: Bool) Int {
  return reserve(order, open) catch problem {
    recover match move problem {
      is Closed => 0
      is SoldOut => -1
    }
  }
}

func customer() String => "Ann"

try recovers func main(console: Console) {
  let order = parse("large,2") or fail
  let orders = List.of(Order(size: Small, quantity: 1), Order(size: Large, quantity: 2))
  let total = orders.sumOf(fn(item) => price(item)) or fail
  let large = orders.countBy(fn(item) => item.size == Large)
  let missing: String? = null
  console.print("${customer()}: ${price(order)}p")
  console.print("basket ${total}p, large ${large}, guest ${missing ?? "nobody"}")
  console.print("closed ${quoted(order, false)}, open ${quoted(order, true)}")
}

property "domain orders have bounded prices" forall (order: Order) {
  expect price(order) >= 250
  expect price(order) <= 7000
}

test "each declared reservation failure is reachable" {
  expect reserve(Order(size: Small, quantity: 1), false) fails Closed
  expect reserve(Order(size: Large, quantity: 9), true) fails SoldOut
}
```

Expected output:

```
Ann: 700p
basket 950p, large 1, guest nobody
closed 0, open 700
```

Review notes:

1. **The rule is the type**: A quantity is 1 to 20, and `"21"` cannot become one. (lines 3, 10, 35–37)
2. **Text becomes a value once**: `as Size` and `as Int<1..maxQuantity>` read and check in one step. `or fail` passes a bad line up. (lines 22–25)
3. **Examples that run**: They stand under `parse`, where a reader looks, and they are tests. (lines 26–38)
4. **Every way it can fail**: `fails Closed, SoldOut` is the whole list, so the `match` needs no case for anything else. (lines 45, 53–56)
5. **True for every order**: The runner makes 100 orders from the fields' types and checks the price of each one. (lines 73–76)
6. **Both failures can happen**: This test makes `reserve` fail in each of the two ways it declares. (lines 78–81)

The chapter that teaches it: [Tests](/docs/guide/14-tests.md#properties).
