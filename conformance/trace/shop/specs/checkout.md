# Checkout

The checkout turns a cart into an order.

## SHOP-CHK-01 Placing an order

A customer places an order from a non-empty cart. Its total is each line's price times its quantity, summed.

## SHOP-CHK-02 An empty cart

Placing an order from an empty cart fails with `shop.empty-cart`.

### Notes

The failure names nothing else.

## SHOP-CHK-03 Discount codes

A valid discount code reduces the total by its percentage.
