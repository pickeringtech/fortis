# Checkout

The checkout turns the lines of a cart into an order.

## CHK-01 Pricing a cart

A line costs its unit price, in pence, times its quantity. A cart costs the sum of its lines.

## CHK-02 Discount codes

A discount code takes a percentage of the total off, from none of it to all of it. The result is rounded down
to a whole penny.

## CHK-03 An empty cart

Placing an order from an empty cart fails with `checkout.empty-cart`.

## CHK-04 The receipt

Placing an order prints a receipt line with the amount due.
