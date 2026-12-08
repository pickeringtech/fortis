# A JSON web service

The routes, who may call them, which failure gives which status, the log line and the counter all stand beside the handler.

`main.ft`, from `docs/guide/web-service.md#4`:

```fortis
import fortis.config { Config }
import fortis.host { Clock, Environment, FileSystem, Network }
import fortis.http.server { PublicApi, RequestContext, get, operations, post }
import fortis.security { Algorithm, ApiKeys, Authenticators, Jwt }
import showcase.orders.access { Caller, OrderAccess }
import showcase.orders.orders { NewOrder, NoSuchOrder, Order, OrderCount, TooMany }
import showcase.orders.settings { OrdersConfig, listener }

observation OrderPlaced {
  large: Bool
}

export class OrderBook {
  maxQuantity: Int<1..1000>
  orders: Mutex[Map[Int, Order]]

  export func create(maxQuantity: Int<1..1000>) OrderBook => OrderBook(maxQuantity: maxQuantity, orders: Mutex.create(Map.default()))

  export func loaded(self) Bool => true

  @get("/orders/{id}", auth: OrderAccess.Read, failures: { NoSuchOrder: 404 })
  export PublicApi try func getOrder(self, who: Caller, id: Int<1..>) Order {
    let guard = self.orders.lockBlocking() or fail
    let orders = guard.get()
    let order = orders.get(id) or fail NoSuchOrder(id: id)
    return copy order
  }

  @get("/orders", auth: OrderAccess.Read)
  export PublicApi try func countOrders(self, who: Caller) OrderCount {
    let guard = self.orders.lockBlocking() or fail
    return OrderCount(count: guard.get().count())
  }

  @post("/orders", status: 201, auth: OrderAccess.Write, failures: { TooMany: 422 })
  export PublicApi try func placeOrder(self, who: Caller, request: RequestContext, order: NewOrder) Order {
    if order.quantity > self.maxQuantity {
      fail TooMany(limit: self.maxQuantity)
    }
    let guard = self.orders.lockBlocking() or fail
    let mut orders = guard.get()
    let next = orders.count() + 1 or fail
    let id = next as Int<1..> or fail
    let placed = Order(id: id, item: copy order.item, quantity: order.quantity, account: who.account)
    orders.set(id, copy placed)
    guard.set(move orders)
    request.log.info("order placed", id: id, quantity: order.quantity, account: who.account)
    record OrderPlaced(large: order.quantity > 10)
    return placed
  }
}

export application Orders {
  state: OrderBook
  caller: Caller
  routes: [OrderBook.getOrder, OrderBook.countOrders, OrderBook.placeOrder, operations]
  readiness: [OrderBook.loaded]
  metrics: [OrderPlaced]
  shutdownDeadline: 10s
}

try func main(network: Network, clock: Clock, environment: Environment, files: FileSystem, args: List[String]) {
  let config: OrdersConfig = Config.load(environment, files, args) or fail
  let jwt = Jwt.verifier(key: config.jwtKey, algorithm: RS256, issuer: config.issuer, audience: "orders", identify: Caller.fromClaims) or fail
  let keys = ApiKeys.header("X-Api-Key", key: config.apiKey, caller: Caller.service())
  let authenticate = Authenticators.of(move jwt, move keys)
  let tls = listener(files, config.tlsDirectory) or fail
  Orders.run(network, clock, port: config.port, tls: move tls, authenticate: move authenticate, state: OrderBook.create(config.maxQuantity)) or fail
}
```

`orders.ft`, from `docs/guide/web-service.md#1`:

```fortis
export error NoSuchOrder {
  code: "orders.no_such_order"
  payload { id: Int }
}

export error TooMany {
  code: "orders.too_many"
  payload { limit: Int }
}

export class NewOrder derive Codec {
  export item: String<scalars: 1..40>
  export quantity: Int<1..1000>
}

export class Order derive Codec {
  export id: Int<1..>
  export item: String
  export quantity: Int
  export account: Int
}

export class OrderCount derive Codec {
  export count: Int
}
```

Requests that its tests make (`docs/guide/web-service.md#5`), and the answers they require:

```
POST /orders {"item":"tea","quantity":2}
201 {"id":1,"item":"tea","quantity":2,"account":1}
POST /orders {"item":"tea","quantity":"two"}
422
GET /orders/9
404
```

Review notes:

1. **State behind a lock**: The orders sit in a `Mutex`, which a request holds while it reads or changes them. (lines 15, 23, 40)
2. **Who may call it**: `auth:` names a rule. A request with no valid caller never reaches the handler. (lines 21, 29, 35)
3. **Failures become statuses**: `NoSuchOrder: 404` is part of the route, and the handler only says `fail`. (lines 21, 25, 35, 38)
4. **Checked before it arrives**: `NewOrder` is what a body may hold. An unknown key or a value of the wrong type is answered with 422 before the handler runs. (orders.ft, lines 11–14)
5. **The log line and the counter**: `request.log` writes a line for this request, and `record` adds one to a counter in `/metrics`. (lines 47–48)
6. **The application in one block**: `operations` adds `/health`, `/ready` and `/metrics` to the routes. (lines 53–60)
7. **Everything it may touch**: `main` is given the network, the clock, the environment and the files, and passes on what each part needs. (line 62)

The chapter that teaches it: [Build a web service](/docs/guide/web-service.md#the-service).
