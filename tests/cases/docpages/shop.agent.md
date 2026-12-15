# `shop` 1.2.0

*Agent mode. Made by `fortis doc` from the package `shop` 1.2.0, its declarations, their documentation comments and their attached `examples` (LR 3.7, 14); do not edit. The same facts, every field, are in `model.jsonl`; the human mode is `index.html`.*

Each row is a documented declaration: its head; the authority it takes (LR 11.6); its effects, with the claims it writes (LR 11.1); the failures that can leave it, `open` when others can (LR 8.1, 10.3); its cost (`alloc`, `block`, `suspend`, and a complexity its comment states, marked `stated`); and its contract, the whole comment, with its examples named. Read an example with `fortis view --symbol NAME`.

Prices a cart of lines, in pence.

## `shop.errors` (errors)

The errors the shop's operations fail with.

| Declaration | Authority | Effects | Fails | Cost | Contract |
|---|---|---|---|---|---|
| `export error EmptyCart` | none | none | `shop.empty_cart` | none | A cart with no lines has no total. |

## `shop.orders`

Carts and their totals.

| Declaration | Authority | Effects | Fails | Cost | Contract |
|---|---|---|---|---|---|
| `export class Line derive Equatable` | none | none | none | none | One line of a cart: a price in pence and a quantity. Its price is `linePrice`. |
| `export Line.pence: Int<0..1000000>` | none | none | none | none | The price of one, in pence. |
| `export Line.quantity: Int<1..100>` | none | none | none | none |  |
| `export pure try func total(lines: ListView[Line]) Int` | none | pure | EmptyCart | O(n) stated | The total of a cart's `lines`, in pence; see `linePrice` for one line. Fails `EmptyCart` for an empty cart. O(n) in the number of lines. Examples: “two lines”, “an empty cart”. |
| `export pure func linePrice(line: Line) Int` | none | pure | none | none | A line's price, in pence: its `line`'s price times its quantity. |
| `export try func printReceipt(console: Console, lines: ListView[Line])` | Console (console) | io | EmptyCart, open | alloc, block | Prints the receipt through `console`. |
