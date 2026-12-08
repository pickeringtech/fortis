# An architecture that is checked

The layers are declared in the package's manifest. If the domain reaches for the database, the package does not check, whoever wrote the change.

`project.yaml`, from `examples/showcase/v0.6.0-orders/orders/project.yaml`:

```yaml
schema: fortis.project/v1
name: orders
version: 0.6.0
entry: main
exports: []
dependencies:
  fortis: "1.0"
  pricing: "1.0.0"
architecture:
  style: hexagonal
  domain: [orders.domain, pricing]
  application: [orders.application]
  adapters: [orders.adapters]
```

`domain.ft`, from `examples/showcase/v0.6.0-orders/orders/src/domain.ft`:

```fortis
export class Order {
  export pence: Int
}

export interface OrderStore {
  try func save(self, order: Order)
}
```

`application.ft`, from `examples/showcase/v0.6.0-orders/orders/src/application.ft`:

```fortis
import orders.domain { Order, OrderStore }
import pricing.prices { total }

export try func place(store: dynamic OrderStore, pence: Int<0..10000>, quantity: Int<1..100>) Order {
  let order = Order(pence: total(pence, quantity))
  store.save(order) or fail
  return order
}
```

`adapters.ft`, from `examples/showcase/v0.6.0-orders/orders/src/adapters.ft`:

```fortis
import fortis.data { Database }
import orders.domain { Order, OrderStore }

model StoredOrder {
  table: "orders"
  key id: Int
  pence: Int
}

export class DatabaseOrders implements OrderStore {
  database: Database

  export func create(database: owned Database) DatabaseOrders => DatabaseOrders(database: move database)

  export try func save(self, order: Order) {
    let mut db = self.database.connect() or fail
    StoredOrder.createTable(editable db) or fail
    discard StoredOrder.create(editable db, id: 1, pence: order.pence) or fail
    let found = StoredOrder.find(db, 1) or fail
    let stored = move found or fail MissingOrder()
    if stored.pence != order.pence {
      fail MissingOrder()
    }
    move stored.delete(editable db) or fail
  }
}

error MissingOrder {
  code: "orders.missing_order"
}
```

Expected output:

```
orders  (hexagonal, checked)
  domain       domain                       no authority
    port OrderStore <- adapters.DatabaseOrders (holds Database, Db)
  domain       pricing.prices               no authority
  application  application                  no authority
  adapters     adapters                     holds Database, Db
  root         main
```

Review notes:

1. **The layers**: Each module belongs to one layer, and imports may point inward only. (lines 9–13)
2. **The domain says what it needs**: `OrderStore` is a port: something that can save an order, and nothing about how. (domain.ft, lines 5–7)
3. **The use case has no authority**: `place` works with any `OrderStore`, so a test can hand it a fake one. (application.ft, lines 4–8)
4. **The database stays at the edge**: The domain and the application may not import `fortis.data` or hold a `Database`. (adapters.ft, lines 1, 11)
5. **The adapter fills the port**: `implements OrderStore` is checked, so the two cannot drift apart. (adapters.ft, lines 10, 15)

The chapter that teaches it: [Modules and packages](/docs/guide/04-modules.md#checked-architecture).
