# A database and a transaction

One declaration is the table and the type. Taking the last item happens in a transaction, and the test runs it all against a real SQLite file.

`shop.ft`, from `docs/guide/data.md#1`:

```fortis
import fortis.data { BadRow, Busy, Conflict, Database, Unavailable }
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem, Network }
import fortis.http.server { PublicApi, get, operations, post }

export type ItemId = Int<1..>

export model Item {
  table: "items"
  key id: ItemId
  name: String<scalars: 1..80>
  stock: Int<0..> = 0

  export pure func inStock(self) Bool => self.stock > 0
}

export error NoSuchItem {
  code: "shop.no_such_item"
  payload { id: ItemId }
}

export error OutOfStock {
  code: "shop.out_of_stock"
  payload { id: ItemId }
}

export class Shop {
  database: Database

  export func create(database: owned Database) Shop => Shop(database: move database)
  export func databaseUp(self) Bool => self.database.reachable()

  @get("/items/{id}", failures: { NoSuchItem: 404, Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func getItem(self, id: ItemId) Item {
    let db = self.database.connect() or fail
    let found = Item.find(db, id) or fail
    return move found or fail NoSuchItem(id: id)
  }

  @post("/items/{id}/take", failures: { NoSuchItem: 404, OutOfStock: 409, Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func takeItem(self, id: ItemId) Item {
    let db = self.database.connect() or fail
    let mut tx = db.transaction() or fail
    let found = Item.find(tx, id) or fail
    let mut item = move found or fail NoSuchItem(id: id)
    if item.stock == 0 {
      fail OutOfStock(id: id)
    }
    item.stock = item.stock - 1
    item.save(editable tx) or fail
    move tx.commit() or fail
    return item
  }
}

export application Shopfront {
  state: Shop
  routes: [Shop.getItem, Shop.takeItem, operations]
  readiness: [Shop.databaseUp]
}

export try func openShop(files: FileSystem) Shop {
  let database = Sqlite.open(files, "shop.db") or fail
  let mut db = database.connect() or fail
  Item.createTable(editable db) or fail
  return Shop.create(move database)
}

test "a model's default and method are ordinary values" {
  let item = Item(id: ItemId(1), name: "tea")
  expect item.stock == 0
  expect !item.inStock()
}

test "a route reads and changes a stored item" (files: FileSystem, network: Network) {
  let shop = openShop(files)
  let database = Sqlite.open(files, "shop.db")
  let mut db = database.connect()
  let made = Item.create(editable db, name: "tea", stock: 1)
  let server = Shopfront.start(network, state: move shop)
  let client = server.client()
  expect client.get("/ready").status == 200
  let read = client.get("/items/1")
  expect read.status == 200
  expect Item.fromText(read.body) == made
  expect client.post("/items/1/take", json: "{}").status == 200
  expect client.post("/items/1/take", json: "{}").status == 409
  let remaining = Item.fromText(client.get("/items/1").body)
  expect remaining.stock == 0
}
```

`fortis test shop.ft` runs its tests, and they pass.

Review notes:

1. **One declaration, one table**: `model` gives `Item` its columns, their checked types and its queries. (lines 8–15)
2. **Queries have types**: `Item.find` gives an `Item` or null. There is no SQL text to build, and every value is bound as a parameter. (lines 36, 44)
3. **A transaction is an obligation**: Success has to commit `tx`. If anything fails first, it is rolled back. (lines 43, 51)
4. **Stock cannot go below zero**: `stock` is `Int<0..>`. Taking 1 away is accepted because the lines above rule out 0. (lines 12, 46–49)
5. **Writes are marked**: `editable tx` shows the call that changes the database. (line 50)
6. **A busy database has a status**: `Busy: 503` says what a client is told. (lines 33, 40)
7. **Tested over HTTP**: The test starts the service on loopback and takes the only item. The second request gets 409. (lines 75–90)

The chapter that teaches it: [Keep a service's data](/docs/guide/data.md).
