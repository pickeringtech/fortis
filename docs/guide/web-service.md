# Build a web service

<!-- covers: LR 4.3, LR 11.6, LR 11.8, LR 13, LR 14, LR 16 -->
*Human mode. Agent mode: [Web services, by rule](../agent/web-service.md). Source of truth: LR 16 and the
[Platform Specification](../Fortis_Platform_Specification.md), sections 2.3, 4, 5.5, 6, 8 and 10.1.*

This chapter builds a small JSON web service: an orders service that places orders and reads them back, checks who
is asking, keeps its secrets out of every log, and reports its health and its counts. It is the v0.3.0 showcase,
pinned as [`examples/showcase/v0.3.0-orders-service`](../../examples/showcase/v0.3.0-orders-service/), and every
file of it is shown here whole. The release check serves it on the interpreter, the VM and natively and sends it
real requests.

Continue with [Keep a service's data](data.md) for v0.3.1's SQLite models, connection calls and transactions
(Platform 5). That chapter marks the database execution still pending runtime integration.

To start a service of your own, run `fortis new NAME --web`. It writes a smaller one, two endpoints in one module with
tests and a Dockerfile, and this chapter explains its parts.

Fortis has one rule for how the parts of a service meet: every connection is a declaration or a call you can follow
(Platform 2.3). Nothing is registered by a naming convention, discovered by scanning, or injected behind your back.
`main` takes its capabilities, loads the configuration, builds the authenticator and the state, and starts the
host with a call. The `application` head names the state's type, the caller's type and the routes. A handler
reaches the shared state through `self`, the caller through `who`, the request's logger through `request`, and
its rule through `auth:`. Each of those is a word you can look up.

## The package

A service is one package (LR 4.1): a manifest, its modules under `src/` and its tests under `tests/`. Its entry
module is `main`. The kits it uses ship with the toolchain as modules of the standard package, so the manifest names
no dependency for them: a module imports `fortis.http.server` as it imports `fortis.host` (LR 4.3).

```yaml
# file: showcase.orders/project.yaml
schema: fortis.project/v1
name: showcase.orders
version: 0.3.0
entry: main
exports: [access, orders, settings]
dependencies:
  fortis: "1.0"
```

## What it reads and writes

The service's request and response bodies are ordinary classes that derive `Codec`, so the JSON codec reads and
writes them (LR 6.10, Platform 4.5). A body binds to the one parameter of its type, and the binding runs the type's
refinements before the handler does: a quantity of `0`, a quantity written as text, or a key the class does not
declare is a 422 problem, and the handler never sees it (Platform 4.1). The errors an endpoint maps to statuses are
ordinary declared errors (LR 10.1).

```fortis
// accept
// file: showcase.orders/src/orders.ft
// What the service reads and writes: the body of `POST /orders`, the order it answers with, and the failures an
// endpoint maps to statuses (v0.3 R5, R7). Each class derives `Codec`, so the JSON codec reads and writes it; a body
// with an unknown key, or a value of the wrong type, is a 422 problem before the handler runs.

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

## Who may call it

An application declares its caller type, a class implementing `Identity`, and the rules its endpoints name, each a
type implementing `Authorisation[Caller]` with a pure `grantedTo` (Platform 8.2). Here a token's claims become a
`Caller` through `fromClaims`, which `main` gives the token verifier, and an API key stands for another service,
`Caller.service()`. `OrderAccess.Read` and `OrderAccess.Write` are the two rules; an object or tenant check would
be an ordinary line in the handler's body (Platform 8.2).

```fortis
// accept
// file: showcase.orders/src/access.ft
// Who calls the service, and what each endpoint lets them do (v0.3 R19, R20). A token's claims become a `Caller`
// through `fromClaims`, which `main` hands to the JWT verifier; an endpoint's `auth:` names one of the rules below.
import fortis.security { Authorisation, Claims, Identity }

export error BadSubject {
  code: "orders.bad_subject"
}

export class Caller implements Identity {
  export account: Int<1..>
  export reads: Bool
  export writes: Bool

  export try func fromClaims(claims: Claims) Caller {
    let subject = claims.subject() or fail BadSubject()
    let account = subject as Int<1..> or fail
    let scopes = claims.text("scope") ?? ""
    return Caller(account, reads: scopes.contains("orders:read"), writes: scopes.contains("orders:write"))
  }

  // the caller an API key stands for: another service, which may read and place orders
  export func service() Caller => Caller(account: 1, reads: true, writes: true)
}

export enum OrderAccess implements Authorisation[Caller] {
  Read
  Write

  export pure func grantedTo(self, who: Caller) Bool => match self {
    Read => who.reads
    Write => who.writes
  }
}
```

## Configuration and secrets

The configuration is an ordinary class, loaded in one call, `Config.load(environment, files, args)`, from its layers
in order: the field initialisers, `config/base.yaml`, `config/<stage>.yaml`, `.env` (in development and test
only), the `APP__` environment variables and the command-line arguments (Platform 10.1). `APP__MAX_QUANTITY=50`
sets `maxQuantity`, and so does `--max-quantity=50`. A field's refinement is checked as it loads: `maxQuantity` is
`Int<1..1000>`, so `APP__MAX_QUANTITY=5000` stops startup with one report naming the key, before the port is bound.
So does a required field that no layer sets (Platform 10.1).

A `Secret[String]` field takes its value only from `.env` or the environment, never from a file or an argument. A
secret has no codec, cannot be a log field or a metric label, and shows only as a fingerprint when it is
interpolated, so no byte of it reaches a log, a response or a problem (LR 15, Platform 8.1). The one way to its
value is `reveal` with the `SecretAccess` capability, which this service never takes: its verifiers read the keys
themselves.

`tlsDirectory` is optional. When it is set, `listener` reads the certificate chain and private key there with
`Tls.load`, and the service serves HTTPS only (Platform 2.3, 8.3).

```fortis
// accept
// file: showcase.orders/src/settings.ft
// What the service is configured with (v0.3 R8, R9, X-942). `main` loads `OrdersConfig` with `Config.load` from its
// layers, each over the one before: the field initialisers, config/base.yaml, config/<stage>.yaml, `.env`
// (development and test only), the APP__ variables and the arguments. The keys are secrets, so only `.env` and the
// environment may set them, and a log or a response shows a secret only as its fingerprint.
import fortis.host { FileSystem, Path, Secret }
import fortis.runtime { Tls }

export class OrdersConfig {
  export port: Int<1..65535> = 8080
  export maxQuantity: Int<1..1000> = 100
  export issuer: String<scalars: 1..200> = "https://id.example"
  export jwtKey: Secret[String]
  export apiKey: Secret[String]
  // with a directory, the service serves HTTPS with the certificate chain and private key it holds
  export tlsDirectory: String<scalars: 1..200>? = null
}

// The listener's identity, `server.pem` and `server.key` in the directory the configuration names, or none (HTTP).
export try func listener(files: FileSystem, directory: String?) Tls? {
  match directory {
    present(named) => {
      let chain = Path.parse("${named}/server.pem") or fail
      let identity = Path.parse("${named}/server.key") or fail
      return Tls.load(files, chain, identity) or fail
    }
    null => {
      return null
    }
  }
}
```

## The service

The main module holds the state, its endpoints, the head and `main`. Read it from the bottom up.

**`main`** is the entry, as in any program (LR 4.6). It takes the capabilities it uses as parameters, loads the
configuration, builds the authenticator from the configuration's keys with calls, `Jwt.verifier` for RS256 tokens
and `ApiKeys.header` for the `X-Api-Key` header, tried in that order by `Authenticators.of`, and starts the host
with `Orders.run`, passing the state, the port, the TLS identity and the authenticator as arguments (Platform 2.3,
8.2). `run` serves until SIGTERM or SIGINT (on Windows, Ctrl-C or Ctrl-Break): intake stops, `/ready` answers 503,
the requests in flight finish within the head's `shutdownDeadline`, and the process exits 0 (Platform 2.3). A key in the configuration that fails
to load, or a port that cannot be bound, stops startup with one report and exit status 1.

**The head**, `application Orders`, is a declaration of the runtime kit (LR 16, Platform 2.3). `state:` names the
type every request shares; `caller:` names the caller type the authenticator gives; `routes:` lists the endpoints
and route groups the service answers, here three methods of the state and the kit's `operations`, the group of
`/health`, `/ready` and `/metrics`; `readiness:` names the checks `/ready` runs; `metrics:` names the observation
schemas `/metrics` counts. A head may also name a folder of files to serve (`files:`, [Serve a folder of
files](web-apps.md#serve-a-folder-of-files)); this one does not. Nothing answers a request that the head does not
reach by following its declarations. The head elaborates to a class, `Orders`, with `run` and `start`; `fortisc elaborate` shows it.
A module declares one head at most, and a package may declare several, one in each of their modules: the class whose
`run` or `start` `main` calls serves its own head's routes and files, and no other's.

**The endpoints** are methods of the state's type, so `self` is the state every request shares. Each carries an
aspect of the HTTP kit, `@get` or `@post`, with its path, its status, its `auth:` rule and its `failures:` map, and
writes `PublicApi`, the contract that marks it as part of the service's public surface (LR 11.8, Platform 4.1). A
handler here is synchronous. The host runs each request as a task on a pool of threads; an `async` handler
can also await futures and own a scope inside that request (Platform 2.3). A handler returns its body type, and a declared error in
its `failures:` map becomes that status as a problem, `application/problem+json`, with the failure's code and the
request's ID and no payload (Platform 4.1). Any other failure is a 500 problem.

**Shared state** goes through `Mutex`: `self.orders.lockBlocking()` gives a guard, which the request holds while it
reads or changes the map (LR 12.7). The checkers refuse an endpoint that takes `editable self`, and a state type
that is not `Shareable`, so no two requests can race on a value (Platform 2.3, LR 12.7).

**`who`** is the caller the authenticator gave for this request. It is bound only for an endpoint with `auth:`, and
only after the rule's `grantedTo` has said yes: a request with no credential, or one the authenticator refuses, is a
401 problem with `WWW-Authenticate: Bearer` that never says why, and a caller the rule refuses is a 403 problem
(Platform 4.1, 8.2). The reason for a 401 goes to the log, with the request's ID.

**`request.log`** is the request's own logger. A handler that takes `request: RequestContext` logs through it, and
every record it writes carries the request's ID and route, beside the access record the host writes for every
request (LR 13, Platform 6.6). Named fields follow the message, each `Encodable` and never a secret (LR 13).

**`record OrderPlaced(...)`** counts one event of an observation schema (LR 13). The head lists the schema under
`metrics:`, so `/metrics` serves the count under its label, `order_placed_total{large="true"}`, beside the host's
own counts of requests, latencies, requests in flight and failures by code (Platform 6.6).

```fortis
// accept (exit status 1)
// file: showcase.orders/src/main.ft
// The v0.3.0 showcase: a small JSON orders service (v0.3 R2, R4, R5, R8, R10 to R12, R19, R20). Every connection is
// a declaration or a call: `main` takes its capabilities, loads the configuration, builds the authenticator and the
// state, and starts the host; the head names the state's type, the caller's type, the routes, the readiness check
// and the metrics; a handler reaches the state through `self`, the caller through `who`, the request's logger
// through `request`, and its rule through `auth:`.
import fortis.config { Config }
import fortis.host { Clock, Environment, FileSystem, Network }
import fortis.http.server { PublicApi, RequestContext, get, operations, post }
import fortis.security { Algorithm, ApiKeys, Authenticators, Jwt }
import showcase.orders.access { Caller, OrderAccess }
import showcase.orders.orders { NewOrder, NoSuchOrder, Order, OrderCount, TooMany }
import showcase.orders.settings { OrdersConfig, listener }

// one event per order placed; the head lists it under `metrics:`, so `/metrics` counts it by its label
observation OrderPlaced {
  large: Bool
}

// The state every request shares. Its endpoints are its methods, so `self` is the shared state; the orders sit behind
// a `Mutex`, which a request holds while it reads or changes them.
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

Run without its keys, as the documentation's check runs it, the service stops before it binds its port, with one
report on standard error naming the missing key, `jwtKey`, and exit status 1. With its keys in the environment it
serves on port 8080 of `127.0.0.1`, and on every interface when `main` passes `run` an `address:` of `"0.0.0.0"`, as a
container needs (Platform 2.3) (the [showcase's README](../../examples/showcase/README.md) shows how to start it with the
test keys and send it an order):

```sh
export APP__JWT_KEY="$(cat orders-public-key.pem)"
export APP__API_KEY=change-me
fortis run examples/showcase/v0.3.0-orders-service
```

While you write a service, let it start again at each change you save: `fortis run --watch DIR`, or
`fortis run --vm --watch DIR`, whose check is faster. A mistake in the new text does not take the service down: the old
one answers until the new text passes its checks. Then the old one stops as it does for an operator (Platform 2.3), with
three seconds for the requests in flight instead of the head's `shutdownDeadline`, and the new one takes its port. The
new one starts with an empty memory, so orders kept in a `Mutex` are gone. A database file is kept only where
`FORTIS_DEV_ROOT` names the directory that holds it, as without `--watch`: each start has a fresh, empty one otherwise
(X-1370).

To see what the service is doing while you write it, run `fortis metrics` in its folder, in a second terminal: it
reads the service's `/metrics` every 2 seconds and shows each route's requests, server errors and p50 and p95
duration, readiness and the counted events, notes each restart `--watch` makes, and shows last any series the
saved source does not define ([production](production.md#watch-it-while-it-runs); Platform 6.8).

Every request writes one access record, a JSON line on standard error, and the order's own record carries the same
request ID:

```text
{"fields":{"account":"1","id":"1","quantity":"2"},"function":"placeOrder","kind":"log","level":"info","message":"order placed","request":"order-7","route":"/orders","rule":"LANG-13-04"}
{"duration":"0.000065","kind":"access","method":"POST","request":"order-7","route":"/orders","rule":"PLAT-04-06","status":201}
```

## Tests over loopback

A test starts the application with the same call `main` makes, on the `Network` the runner gives it, which reaches
loopback only, and asks the running server for a client (LR 14). The client sends real HTTP requests, and the
server stops when it is destroyed, at the end of the test at the latest. The tests run on all three backends:
`fortis test`, `fortisc test` and `fortisc native --tests`.

A test may hold a secret as `main` does. Its `FileSystem` is a fresh directory only its owner can enter, so a `.env`
it writes there is not readable by every user, and `Config.load` reads the key from it as a `Secret` (LR 14,
Platform 10.1). `serviceKey` below builds an API-key authenticator that way, and the first two tests place, read and
count orders with it: the statuses and JSON bodies, the 404, and the 422 problems.

```fortis
// accept
// file: showcase.orders/tests/service.ft
// The service's tests: each starts it on the loopback `Network` the runner gives a test, with the call `main` makes,
// and sends it real HTTP requests through the running server's client (v0.3 R13).
import fortis.config { Config }
import fortis.host { Environment, FileSystem, Network, Path, Secret }
import fortis.http.client { Header }
import fortis.security { ApiKeys, Authenticator }
import showcase.orders.access { Caller }
import showcase.orders.main { OrderBook, Orders }

// The key a test's requests carry. A test writes it into `.env` in its own file system, which only its owner can
// enter, and loads it as `main` loads its configuration, so it is a `Secret` like the service's own keys.
export class TestKeys {
  export apiKey: Secret[String]
}

try func serviceKey(environment: Environment, files: FileSystem) Authenticator[Caller] {
  files.writeAll(Path.parse(".env") or fail, "APP__API_KEY=test-key-0123456789\n") or fail
  let keys: TestKeys = Config.load(environment, files, List.of()) or fail
  return ApiKeys.header("X-Api-Key", key: keys.apiKey, caller: Caller.service())
}

test "an order is placed, read back and counted with a valid key" (network: Network, environment: Environment, files: FileSystem) {
  let server = Orders.start(network, authenticate: serviceKey(environment, files), state: OrderBook.create(20))
  let client = server.client()
  let key = List.of(Header.of("X-Api-Key", "test-key-0123456789"), Header.of("Content-Type", "application/json"))
  let placed = client.send("POST", "/orders", key, "{\"item\":\"tea\",\"quantity\":2}")
  expect placed.status == 201
  expect placed.body == "{\"id\":1,\"item\":\"tea\",\"quantity\":2,\"account\":1}"
  let read = client.send("GET", "/orders/1", key, "")
  expect read.status == 200
  expect read.body == placed.body
  expect client.send("GET", "/orders", key, "").body == "{\"count\":1}"
}

test "a missing order and a bad body are problems" (network: Network, environment: Environment, files: FileSystem) {
  let server = Orders.start(network, authenticate: serviceKey(environment, files), state: OrderBook.create(20))
  let client = server.client()
  let key = List.of(Header.of("X-Api-Key", "test-key-0123456789"), Header.of("Content-Type", "application/json"))
  let missing = client.send("GET", "/orders/9", key, "")
  expect missing.status == 404
  expect missing.header("content-type") == "application/problem+json"
  expect missing.body.contains("\"code\":\"orders.no_such_order\"")
  expect client.send("POST", "/orders", key, "{\"item\":\"tea\",\"quantity\":\"two\"}").status == 422
  expect client.send("POST", "/orders", key, "{\"item\":\"tea\",\"quantity\":2,\"note\":1}").status == 422
  expect client.send("POST", "/orders", key, "{\"item\":\"tea\",\"quantity\":50}").body.contains("\"code\":\"orders.too_many\"")
  expect client.send("GET", "/orders", List.of(Header.of("X-Api-Key", "another-key")), "").status == 401
}

test "the operational routes answer" (network: Network) {
  let server = Orders.start(network, state: OrderBook.create(100))
  let client = server.client()
  let health = client.get("/health")
  expect health.status == 200
  expect health.body == "\"ok\""
  let ready = client.get("/ready")
  expect ready.status == 200
  expect ready.body == "\"ready\""
}

test "an endpoint with auth: refuses a request with no credential" (network: Network) {
  let server = Orders.start(network, state: OrderBook.create(100))
  let client = server.client()
  let read = client.get("/orders/1")
  expect read.status == 401
  expect read.header("content-type") == "application/problem+json"
  expect read.header("www-authenticate") == "Bearer"
  expect client.post("/orders", json: "{\"item\":\"tea\",\"quantity\":2}").status == 401
  expect client.get("/orders").status == 401
}

test "the response echoes the request ID it was sent" (network: Network) {
  let server = Orders.start(network, state: OrderBook.create(100))
  let client = server.client()
  let sent = client.send("GET", "/health", List.of(Header.of("X-Request-Id", "showcase-1")), "")
  expect sent.header("x-request-id") == "showcase-1"
  let drawn = client.get("/health").header("x-request-id") ?? ""
  expect drawn.scalarCount() == 32
}

test "an unknown route and an unknown method are problems" (network: Network) {
  let server = Orders.start(network, state: OrderBook.create(100))
  let client = server.client()
  expect client.get("/stock").status == 404
  expect client.delete("/orders/1").status == 405
}

// The count /metrics gives a series, or 0 before its first request. Each test starts with an empty registry (X-947);
// comparing the counts before and after keeps the test to the requests it sends itself.
try func counted(metrics: StringView, series: StringView) Int {
  for line in metrics.split("\n") {
    match line.splitOnce(" ") {
      present((name, value)) => {
        if name == series {
          return value as Int or fail
        }
      }
      null => {
      }
    }
  }
  return 0
}

test "/metrics counts the requests it was sent" (network: Network) {
  let server = Orders.start(network, state: OrderBook.create(100))
  let client = server.client()
  let health = "http_requests_total{method=\"GET\",route=\"/health\",status=\"200\"}"
  let refused = "http_requests_total{method=\"GET\",route=\"/orders\",status=\"401\"}"
  let earlier = client.get("/metrics").text()
  expect client.get("/health").status == 200
  expect client.get("/health").status == 200
  expect client.get("/orders").status == 401
  let later = client.get("/metrics").text()
  expect counted(later, health) == counted(earlier, health) + 2
  expect counted(later, refused) == counted(earlier, refused) + 1
}
```

Each test starts with an empty metric registry, so `/metrics` counts only the requests of the test that reads it
(LR 14). One thing a handler cannot do is send a request to the server that is running it: one request is evaluated
at a time, so the server answers it only after the handler returns, and it waits out the client's 30 seconds and
fails `http.timeout` on every backend (Platform 2.3). The release check covers what tests cannot see:
[`conformance/tools/service_check.py`](../../conformance/tools/service_check.py) serves the package on each backend
with its keys in the environment, and checks valid and refused tokens and keys over HTTP and HTTPS, a burst of
concurrent orders, SIGTERM with a request in flight, the startup failures, and that no byte the program writes holds
a secret (Platform 2.3, 8.1).

## The client

`fortis.http.client` sends requests too, from a program that is not a server: `Client.create(network)` is a client
with Platform 8.3's limits (30 seconds a call, 8 MiB a body, 5 redirects), and HTTPS through the system's
certificate authorities (Platform 4.6). Each call is a `try` call that blocks its thread; it fails with a code,
such as `network.unreachable` or `http.timeout`, and never with a header or a body's text. In a test, the network
reaches loopback only:

```fortis
// accept
import fortis.host { Network }
import fortis.http.client { Client }
import fortis.http.server { PublicApi, get, operations }

export class Greeter {
  @get("/hello")
  export PublicApi func hello(self) String => "hello"
}

application Hello {
  state: Greeter
  routes: [Greeter.hello, operations]
}

test "a client the network builds reaches a started server" (network: Network) {
  let server = Hello.start(network, state: Greeter())
  let client = Client.create(network).withTimeout(Duration.seconds(5))
  let answer = client.get("http://127.0.0.1:${server.port()}/hello")
  expect answer.status == 200
  expect answer.text() == "\"hello\""
  expect client.get("http://example.invalid/hello") fails
}
```

A connection serves later requests to the same host (Platform 4.6.1). On the VM and natively, a service that calls one
supplier a thousand times opens a handful of connections and pays for TLS once per connection, not once per call;
copies of a client share them, because the connections are the runtime's, not the value's. The interpreter gives the
same results and closes each connection after its response. `withMaxConnections(4)` bounds the connections open to one
host at once (64 unless you say otherwise), and a request that finds them all busy waits for one within its timeout;
`withIdleTimeout(timeout)` says how long an idle connection is kept (30 seconds), and zero keeps none, writing
`Connection: close` on every request as Fortis 1.0 did. A server may close an idle connection just as a request is sent
on it: the client sends a `GET`, `HEAD`, `OPTIONS`, `PUT` or `DELETE` once more on a new connection, but a `POST` it
may have acted on fails `http.bad_response` instead. If a server does that often, set `withIdleTimeout` below its own
idle limit. `http_client_connections_opened_total` against the request histogram's count shows how often a request
found a connection ([production](production.md)).

### Reach only the hosts you name

A function reaches the network only through a `Network`, or a client made from one, that it was handed.
`network.allowHosts(hosts)` gives a `Network` that reaches the hosts it names and nothing else, so that is what to
hand over (Platform 2.2):

```fortis
// accept
import fortis.host { Console, Network }
import fortis.http.client { Client }

/// What a request gives: the answer's status, or the code it fails with.
recovers func asked(client: Client, target: StringView) String {
  let answer = client.get(target) catch e {
    return "${e.code}"
  }
  return "${answer.status}"
}

try recovers func main(network: Network, console: Console) {
  let payments = network.allowHosts(List.of("api.example.com")) or fail
  let client = Client.create(payments)          // reaches api.example.com and nothing else
  console.print(asked(client, "https://example.com/"))
  console.print(asked(client, "https://v1.api.example.com/"))
}

test "the payments client reaches no other host" (network: Network) {
  let payments = network.allowHosts(List.of("api.example.com"))
  let client = Client.create(payments).withTimeout(Duration.seconds(5))
  expect asked(client, "https://example.com/") == "network.not_allowed"
  expect asked(client, "https://api.example.com/") == "network.unreachable"         // listed, but a test reaches loopback only
  expect network.allowHosts(List.of("https://api.example.com")) fails               // a URL is no host
}
```

```output
network.not_allowed
network.not_allowed
```

Each entry is one host, a name or an IP address, matched whole on any port: there are no wildcards, and a subdomain
is another host. An entry that is no host fails `network.bad_host`. Narrowing again keeps only the hosts in both
lists, and nothing gives the wider `Network` back. The client checks the host before it looks anything up, on every
request and on every redirect; a host outside the list fails `network.not_allowed`, and nothing is sent to it
(Platform 2.2, Platform 4.6). A program cannot make a `Network` of its own either: only the entry `main` and a test are
given one (LR 11.6).

The addresses a listed name resolves to are checked too (Platform 2.2). A listed name never reaches a link-local
address, such as 169.254.169.254, where clouds serve instance credentials, in any spelling (a NAT64, 6to4 or Teredo
address that carries it, say), another cloud's metadata address (`fd00:ec2::254`, `100.100.100.200`), or an address no machine
answers on (`0.0.0.0`, multicast); and it keeps the scopes of its first usable answer in the process, so a public name
that a later answer points at a private or loopback address is refused, and so are the private addresses that come
beside a public one. Either way the call fails `network.not_allowed` and nothing is sent. A program that means to
reach the metadata service lists its address, `allowHosts(List.of("169.254.169.254"))`. A `Network` that was never
narrowed reaches every address. A PostgreSQL database is reached by the same rules (Platform 5.2).

The list has limits to know about:

- **Over plain `http`, nothing proves who answers.** A false DNS answer can still send an allowed name to another
  machine in the same scope, another public address say. Over `https` the certificate check refuses that machine, so
  use `https` for any host that matters.
- **The system decides what a name means.** Where the system's resolver has search domains, a listed name that it cannot
  find may be looked up inside one of them. The certificate check covers this too.
- **The list is the program's own rule, not a sandbox.** It governs what Fortis code reaches through this `Network`.
  The operating system enforces nothing, so keep the firewall or network policy you would have had. Traces go to the
  collector that the operator's `OTEL_` settings name, whatever the list says.
- **A narrowed `Network` has the same type as a full one**, so a signature does not say which a function was given. A
  reviewer reads where it is narrowed: do it once, in `main`, and hand out only the result.
- **A local-use NAT64 network is refused by name.** A translator of the local-use prefix `64:ff9b:1::/48` may map an
  address under it to any IPv4 address, so the address does not say where it goes, and a listed name that resolves
  there is refused (Platform 2.2). List the address itself, or use the well-known prefix `64:ff9b::/96`.
- **A translator of your own is not seen through.** An operator's own translation prefix, outside `64:ff9b::/96` and
  `64:ff9b:1::/48`, is scoped as ordinary IPv6, so narrowing judges its addresses as IPv6 addresses, not as the IPv4
  addresses they reach.

## Tokens from an identity provider

> Preview: tokens from an identity provider (`fortis.security.issuers`, `scopes:` on the HTTP aspect, `Claims.texts`, `Claims.scopes`, `ApiKeys.scoped`, `Bearer.scoped`, and `fortis.security.testing`'s issuer; X-1417) are a preview in 1.1, by the owner's decision of 10 December: they may change in a 1.x release without waiting for a new edition (LR 4.8).

The service above checks tokens against one public key pasted into its configuration, and is redeployed when the
issuer rotates it. An identity provider (Entra ID, Auth0, Okta, Keycloak, Cognito, any OpenID Connect issuer)
publishes its keys instead, and `fortis.security.issuers` follows them: `Issuer.create(client, url)` finds the
issuer's metadata and its key set when the service starts, and `issuer.verifier(audience, identify)` checks each
token against the set it holds, fetching it again when it expires and when a token names a key it does not hold
(Platform 8.2). The client's `Network` is narrowed to the issuer's hosts first, so the service reaches nothing else,
and a list that forgets the host of the key set stops the start, before any request.

What a token was granted is its scopes, which an endpoint states with `scopes:` beside the rule on who the caller
is: the credential must hold every one, compared whole, or the answer is 403 with
`WWW-Authenticate: Bearer error="insufficient_scope", scope="orders:write"`, before the rule runs (Platform 4.1). An
API key holds the scopes `ApiKeys.scoped` gives it. `claims.texts("roles")` reads an array claim, empty when it is
absent, so a rule that looks for a role fails closed. A test signs its own tokens with an issuer of its own on its
loopback network, `fortis.security.testing`, on every backend:

```fortis
// accept (exit status 1)
// An API whose tokens come from an identity provider (X-1417): the issuer's published keys, kept fresh; the scopes
// each endpoint needs, written on the endpoint; and a test that signs its own tokens. Run without its configuration,
// `main` stops at `Config.load`, before any request.
import fortis.config { Config }
import fortis.host { Clock, Environment, FileSystem, Network }
import fortis.http.client { Client, Header }
import fortis.http.server { PublicApi, get, post }
import fortis.security { Authorisation, Claims, Identity }
import fortis.security.issuers { Issuer }
import fortis.security.testing { TestClaims, TestIssuer }

export error BadSubject {
  code: "orders.bad_subject"
}

export class Caller implements Identity {
  export account: Int<1..>
  export admin: Bool

  export try func fromClaims(claims: Claims) Caller {
    let subject = claims.subject() or fail BadSubject()
    return Caller(account: subject as Int<1..> or fail, admin: claims.texts("roles").contains("admin"))
  }
}

export enum Staff implements Authorisation[Caller] {
  Admin

  export pure func grantedTo(self, who: Caller) Bool => who.admin
}

export class Ledger {
  count: Int

  @get("/orders", scopes: ["orders:read"])
  export PublicApi func orders(self, who: Caller) Int => self.count

  @post("/orders", status: 201, scopes: ["orders:write"])
  export PublicApi func place(self, who: Caller) Int => who.account

  @get("/audit", scopes: ["orders:read"], auth: Staff.Admin)
  export PublicApi func audit(self, who: Caller) Int => self.count
}

application Orders {
  state: Ledger
  caller: Caller
  routes: [Ledger.orders, Ledger.place, Ledger.audit]
}

export class LedgerConfig {
  export port: Int<1..65535> = 8080
  export issuer: String<scalars: 1..255>
  export issuerHost: String<scalars: 1..255>
}

try func main(network: Network, clock: Clock, environment: Environment, files: FileSystem, args: List[String]) {
  let config: LedgerConfig = Config.load(environment, files, args) or fail
  let idp = network.allowHosts([copy config.issuerHost]) or fail
  let issuer = Issuer.create(Client.create(idp), url: config.issuer) or fail
  let tokens = issuer.verifier(audience: "orders", identify: Caller.fromClaims) or fail
  Orders.run(network, clock, port: config.port, authenticate: move tokens, state: Ledger(count: 0)) or fail
}

test "a token without the endpoint's scope is refused, naming the scope" (network: Network, clock: Clock) {
  let local = TestIssuer.start(network, clock)
  let issuer = Issuer.create(Client.create(network), url: local.url)
  let server = Orders.start(network, clock, authenticate: issuer.verifier(audience: "orders", identify: Caller.fromClaims), state: Ledger(count: 3))
  let reader = local.token(TestClaims.of(subject: "7", audience: "orders").scopes(["orders:read"]))
  let bearer = [Header.of("Authorization", "Bearer ${reader}")]
  expect server.client().send("GET", "/orders", bearer, "").status == 200
  let refused = server.client().send("POST", "/orders", bearer, "")
  expect refused.status == 403
  expect refused.header("www-authenticate") == "Bearer error=\"insufficient_scope\", scope=\"orders:write\""
}
```

`audience` is required: an issuer signs tokens for every application it serves, and the API's own identifier at the
issuer keeps the others' tokens out, ID tokens included, whose audience is a client. The test passes `clock` to both
the issuer and the server, so the token's times and the check's agree, and `local.rotate()` between two requests shows
a rotation needs nothing from the service. A refused token is a 401 with no reason; the reason is in the request's
`warn` record. An issuer that cannot be reached is no reason to refuse a good token: the held set is used for a day
past its expiry, and after that the answer is 503, `auth.keys_unavailable`.

## Async handlers and fan-out

Make a handler `async` when it needs `await`, a scope of child tasks, a timer or `await mutex.lock()`.
Add `try` when it propagates failures. A synchronous handler still runs as before; adding `async` alone does
not make its calls asynchronous (Platform 2.3, Platform 4.1; X-1117).

The HTTP client and database operations are synchronous calls. To run independent calls as child tasks,
use `scope` and `launchBlocking`: each closure explicitly captures owned shareable values and returns an
`Outcome`. Launch both before awaiting either, then consume each result with `await task or fail`.
Copy a client's field into a local first, and capture that local, so the pool work borrows no part of `self`
(LR 12.5, LR 12.7; X-1125).

This is the handler in the [quotes showcase](../../examples/showcase/v0.7.0-quotes/). Its two responses become
one JSON object, and `AtomicInt` counts requests including ones that time out. The test below runs the counter
route; the showcase's loopback harness supplies both upstreams and tests the quotes and the slow path on every
backend. Native code runs the two blocking tasks on the blocking pool's OS threads, so the two calls overlap and
the handler waits for the slower one only; the interpreter and the VM run them one after another (LR 12.5; D-1526).
Every backend gives the same responses.

```fortis
// accept
import fortis.host { Network }
import fortis.http.client { Client, Response }
import fortis.http.server { PublicApi, get, operations }

export class QuotePair derive Codec {
  export north: String
  export south: String
}

export class Quotes {
  client: Client
  north: String
  south: String
  requests: AtomicInt

  export func create(client: owned Client, north: String, south: String) Quotes {
    return Quotes(client: move client, north: copy north, south: copy south, requests: AtomicInt.create(0))
  }

  @get("/quotes/{kind}", limits: { timeout: 2s })
  export PublicApi async try func both(self, kind: String) QuotePair {
    discard self.requests.fetchAdd(1)
    let prices = copy self.client
    let first = "${self.north}/${kind}"
    let second = "${self.south}/${kind}"
    scope calls {
      let a = calls.launchBlocking(fn once[copy prices, copy first]() Outcome[Response] {
        checkpoint()
        return prices.get(first)
      })
      let b = calls.launchBlocking(fn once[copy prices, copy second]() Outcome[Response] {
        checkpoint()
        return prices.get(second)
      })
      let ra = await a or fail
      let rb = await b or fail
      return QuotePair(north: copy ra.body, south: copy rb.body)
    }
  }

  @get("/requests")
  export PublicApi func count(self) Int => self.requests.load()
}

export application QuoteService {
  state: Quotes
  routes: [Quotes.both, Quotes.count, operations]
}

test "the async service starts with an empty counter" (network: Network) {
  let server = QuoteService.start(network, state: Quotes.create(Client.create(network), "http://127.0.0.1:1", "http://127.0.0.1:1"))
  expect server.client().get("/requests").body == "0"
}
```

The route's two-second deadline overrides the server default. When it expires, the host answers one 503
problem with code `http.timeout`, signals cancellation and discards any late response. Cancellation is observed
at the handler's next cancellation point: its scopes cancel and join children, deferred blocks run, and live
`Abandonable` values are abandoned. A live database `Tx` rolls back; a successful path must still commit
explicitly (LR 12.4; Platform 2.3, Platform 4.1; X-1120).

A blocking body observes cancellation at `checkpoint()`. Put checkpoints in long-running blocking work,
with no live linear value across them except `Abandonable`; consume any `Outcome` first. The calls above also
inherit the request deadline through the HTTP client. A checkpoint does not interrupt an arbitrary synchronous
operation already in progress. A synchronous helper that reaches `checkpoint()` is cancelled there too, on
every backend; natively, a `noalloc` recursive helper on that path is refused at build time (D-1563). Database calls have no new awaited API: pass a shareable `Database`
handle to blocking work and obtain a connection there, rather than capturing a `Db` or `Tx` (LR 12.7). Open, use
and commit a transaction inside that one blocking closure. A `Tx` it returns to the handler cannot be committed
there, since `commit` blocks and an `async` function may not (`E-EFF-020`, LR 11.1), and it cannot be moved into a
second `launchBlocking` either, since a `Tx` is not `Shareable` (`E-ASY-003`, LR 12.7; D-1835).

## From the wire to the domain

A request's body is a contract with the service's clients: its fields are named as the clients name them, it changes
only when they agree, and the OpenAPI document publishes it. The service's own types are named and shaped for its
work instead, and they may hold what no request carries: an `Item` rather than a SKU, a quantity already within what
one order may hold. A handler can take the domain type and name, in its head, the function that makes it from the
wire type: a parameter coercion (LR 8.5, Platform 4.1).

```fortis
// accept
// The body of `POST /orders` arrives as the partners' published form and is coerced into the shop's own order request,
// which the handler works on (LR 8.5, Platform 4.1). The coercion is tested on its own, and the route over loopback.
import fortis.host { Network }
import fortis.http.client { Header }
import fortis.http.server { PublicApi, operations, post }

const maxQuantity = 20

export error UnknownItem {
  code: "orders.unknown_item"
}

export error TooMany {
  code: "orders.too_many"
}

export enum Item derive Equatable {
  Tea
  Coffee
}

// The body of `POST /orders` as partners send it: the published contract, in the partners' words.
export class OrderForm derive Codec {
  export sku: String<scalars: 1..40>
  export quantity: Int<1..1000>
  export giftNote: String<scalars: 1..200>?
}

// An order as the shop works with it.
export class OrderRequest {
  export item: Item
  export quantity: Int<1..maxQuantity>
  export gift: Bool
}

// The item a SKU names, if any.
pure func itemOf(sku: StringView) Item? {
  if sku == "TEA-01" {
    return Item.Tea
  }
  if sku == "COF-01" {
    return Item.Coffee
  }
  return null
}

// An order request from the published form: the SKU must name an item, the quantity fit one order.
export try coercion func orderRequest(form: OrderForm) OrderRequest {
  let item = itemOf(form.sku) or fail UnknownItem()
  if form.quantity > maxQuantity {
    fail TooMany()
  }
  return OrderRequest(item, quantity: form.quantity, gift: form.giftNote != null)
}

export class Shop {
  @post("/orders", status: 201)
  export PublicApi try func placeOrder(self, order: OrderRequest coerced by orderRequest) Int => order.quantity
}

export application Orders {
  state: Shop
  routes: [Shop.placeOrder, operations]
}

test "a known SKU becomes an order request" {
  let order = orderRequest(OrderForm(sku: "TEA-01", quantity: 2, giftNote: null)) or fail
  expect order.item == Item.Tea
  expect !order.gift
}

test "an unknown SKU is refused" {
  expect orderRequest(OrderForm(sku: "XYZ-99", quantity: 2, giftNote: null)) fails UnknownItem
}

test "POST /orders with an unknown SKU is a 422 naming the parameter" (network: Network) {
  let server = Orders.start(network, state: Shop())
  let client = server.client()
  let json = List.of(Header.of("Content-Type", "application/json"))
  let placed = client.send("POST", "/orders", json, "{\"sku\":\"TEA-01\",\"quantity\":2}")
  expect placed.status == 201
  let refused = client.send("POST", "/orders", json, "{\"sku\":\"XYZ-99\",\"quantity\":2}")
  expect refused.status == 422
  expect refused.body.contains("\"code\":\"orders.unknown_item\"")
  expect refused.body.contains("\"parameter\":\"order\"")
}
```

`orderRequest` is an ordinary function marked `coercion`: the tests call it directly, other code may call it, and an
editor's "go to definition" on its name after `coerced by` opens it. `placeOrder`'s parameter reads "`order` is an
`OrderRequest`, coerced by `orderRequest`". For each request to `POST /orders`, the kit does three things in turn:

1. It decodes the body as `OrderForm`, the coercion's parameter type, which the parameter *accepts*. A body that does
   not decode is a 422 problem with the codec's code (`codec.invalid`, `codec.unknown_field`), as for any parameter.
2. It calls `orderRequest` with the form. A failure is a 422 problem with the failure's code and the parameter's name,
   `{"type":"about:blank","title":"Unprocessable Content","status":422,"code":"orders.unknown_item","requestId":"…","parameter":"order"}`,
   and never the failure's payload. The handler does not run, and a `fallback:` never sees the failure. When the
   route's `failures:` maps the error, its status answers instead: `failures: { TooMany: 409 }` answers too many items
   with 409, still naming the parameter.
3. It runs the handler, whose body sees `order: OrderRequest`. A failure of the handler's own is answered as before:
   the status `failures:` gives it, or 500.

The coercion runs once per request, after `auth:` and before the handler's aspects. `OrderRequest` needs no `Codec`,
since no request is ever decoded into it: only the accepted type must be `Decodable`, and the type the body sees may
even be a `model` type. A query parameter and a path parameter are coerced the same way, from the text the request carries:
`limit: Int<1..10> coerced by searchLimit`, with `searchLimit(n: Int<1..10>?)`, reads `?limit=` as an optional
`Int<1..10>`, so a request without it is coerced from `null`, and `?limit=50` is refused as `refinement.out_of_range`
before the coercion runs. A coercion over a `StringView`, such as `Text.lower` or `Text.trim`, cannot coerce a
parameter that a request supplies, since no request decodes into a view: write one that takes a `String`. `fortis
openapi` describes the accepted type, `OrderForm`, and lists the coercion's failure codes among the route's 422
answers.

Name a coercion at a boundary like this one, where the mapping from the wire to the domain deserves a name, a head and
tests of its own, or where several functions share it. A one-off clamp or default used by one handler stays in the
body: `let n = limit ?? 1` is shorter than a coercion and reads as plainly.

## Publish the API

A client in another language, an API gateway or another team calls the service by its OpenAPI document. `fortis
openapi` writes it (v1.1; Platform 4.4). It checks the program first, as `fortis build` does, and then reads the route
table that the interpreter, the VM and native code serve, so the document describes the service that runs:

```sh
fortis openapi examples/showcase/v0.3.0-orders-service --out openapi.json
```

The document is OpenAPI 3.1.1, in JSON. Each route is an operation, named by its handler (`OrderBook.getOrder`), with
its path and query parameters, its body and every answer it can give. For `GET /orders/{id}` that is 200 with an
`Order`, 404 with the `orders.no_such_order` problem that `failures:` declares, 401 and 403 for its `auth:`, and the
answers the host gives itself once the route is matched: 400 for a malformed query, 422 for a value that does not
decode, 429 over a rate, 500 for an undeclared failure and 503 at a deadline. Each problem's `code` lists the codes
answered at that status. The host's answers before any route is matched (a malformed request, 404 for a path no route
takes, 405 for a method it does not) are listed once, under `x-fortis-host-responses`. An `auth:` endpoint names the
schemes of the authenticators `main` builds: here a bearer JWT and the `X-Api-Key` header. An endpoint with `scopes:`
lists its scopes under each scheme, `[{"bearer": ["orders:write"]}, {"apiKey.X-Api-Key": ["orders:write"]}]`, so a
client learns which scope to ask its issuer for.

The document is the same bytes on every computer, so commit it and let a check keep it current. `--check` writes
nothing and fails when the committed file is not what the code describes:

```sh
fortis openapi . --check api/openapi.json
```

Two things in the source become part of the document. The `//` lines directly above the head, each handler, each class
and each of its fields are their descriptions (LR 3.7): write them for the reader of the API, and keep a note for the
maintainer inside the body, which is never published. And a type's range is the schema's range. An `OrderId` of
`Int<1..>` can exceed 2^53 − 1, the largest integer a JavaScript client holds exactly, so the wire writes larger values
as strings of digits and the document says the field is an integer or such a string. Refine an integer to the range it
really has (`Int<1..1000000>`) and the document says `integer`, with its bounds.

`fortis check` accepts a few route tables that OpenAPI cannot describe, such as two routes whose paths differ only in a
parameter's name. `fortis openapi` refuses those with `E-HTTP-006` (Platform 4.4) rather than leave a route out; the
[error's entry](errors-kits.md#e-http-006-the-openapi-document-cannot-describe-a-route-platform-44) shows the change.

## Work in the background

Some work should not hold up the answer to a request: a receipt mailed after an order, a stock check every hour.
Write it as a job or a schedule beside the routes (Platform 5.5; X-1410). A **job** is a method marked `@job` whose one
payload parameter is a class deriving `Codec`; a handler enqueues it through a `Queue` of that payload, and the
request answers at once. A **schedule** is a method marked `@schedule(every: 1h)` or `@schedule(cron: "0 3 * * *")`,
both in UTC, which the host runs on time. The head lists both under `jobs:`, and its `run` and `start` then take the
`Clock`, since the clock decides when each run falls due.

Jobs are kept in memory, in the process. A job enqueued is run until one run succeeds or its attempts are spent,
while the process runs; a stop drops the runs still waiting and writes one record per job with how many, and a crash
loses them. Every process runs its own schedules: three replicas run each occurrence three times. A durable queue
shared by replicas is planned for v1.3.

```fortis
// accept
import fortis.host { Clock, Network }
import fortis.http.server { PublicApi, post }
import fortis.jobs { JobFull, JobOutcome, JobRun, Queue, job, schedule }

export error MailRefused {
  code: "mail.refused"
}

export class SendReceipt derive Codec {
  export order: Int<1..>
}

export class Shop {
  @post("/orders", status: 201, failures: { JobFull: 503 })
  export PublicApi try func placeOrder(self, receipts: Queue[SendReceipt], order: Int<1..>) Int {
    receipts.enqueue(SendReceipt(order: order)) or fail
    return order
  }

  @job(retry: { attempts: 3, backoff: 2s })
  export try func sendReceipt(self, receipt: SendReceipt) {
    if receipt.order > 5 {
      fail MailRefused()
    }
  }

  @schedule(every: 1h)
  export try func restock(self) {
  }
}

export application Orders {
  state: Shop
  routes: [Shop.placeOrder]
  jobs: [Shop.sendReceipt, Shop.restock]
}

func receipt(attempt: Int<1..100>, outcome: JobOutcome, code: String?) JobRun => JobRun(job: "main.Shop.sendReceipt", attempt: attempt, outcome: outcome, code: copy code)

test "a refused receipt is retried after its wait" (network: Network, clock: Clock) {
  let server = Orders.start(network, clock, state: Shop())
  expect server.client().post("/orders", json: "{\"order\":7}").status == 201
  expect server.runJobs() == List.of(receipt(1, JobOutcome.Retrying, "mail.refused"))
  expect server.advance(by: Duration.seconds(10)) == List.of(receipt(2, JobOutcome.Retrying, "mail.refused"), receipt(3, JobOutcome.Failed, "mail.refused"))
}

test "the restock runs on the hour" (network: Network, clock: Clock) {
  let server = Orders.start(network, clock, state: Shop())
  expect server.advance(by: Duration.minutes(59)) == List.of()
  expect server.advance(by: Duration.minutes(1)) == List.of(JobRun(job: "main.Shop.restock", attempt: 1, outcome: JobOutcome.Succeeded, code: null))
}
```

`main` serves it with `Orders.run(network, clock, state: Shop()) or fail`. `retry:` gives the attempts and the first
wait, which doubles after each failure up to `maxBackoff`. A server that `start` started runs no job by itself: the
test runs them with `runJobs()`, and moves the server's job time with `advance(by:)`, which starts at the clock's
`now()` and never moves by itself. So the tests above give the same runs on every backend, and run instantly. Compare
whole lists of `JobRun`, as they do: an index into a list needs a proved bound (LR 6.3).

The host writes a `job` record for each attempt (`job: main.Shop.sendReceipt attempt 1 retrying in 2s after 0.001s
failed mail.refused [run ...]`) and counts the runs in `/metrics` under `job_runs_total`, with the label `name`. A run
that takes a `TaskContext` writes through `run.log`, and its records carry the job and the run. On a stop, runs in
flight finish within the head's `shutdownDeadline`, as requests do.

## Send mail

> Preview: `fortis.mail` is a preview in 1.1.0 (the owner's decision of 10 December; X-1419). As LR 4.8 allows, it may
> change before Edition 2; each change is recorded in the stability check's exceptions under X-1419.

`fortis.mail` sends email from the service itself (Platform 4.7). `main` makes a `Mailer` once, from a `Network`, a
`Clock` and the mail server's settings, and keeps it in the state as it keeps a client. A handler builds a `Message`
(an `Address` for each party, a subject, a text body, and an HTML alternative or files when it has them) and hands it
to `mailer.send`, which submits it over SMTP with STARTTLS (TLS from the first byte with `SmtpSecurity.Tls`, port 465)
and logs in when the settings carry a login. Every header is written by the kit from these typed fields, so text a user
wrote cannot start a header of its own: a subject or a name holding a line end is refused with `mail.bad_message`
before anything is sent. A server that refuses for good fails `mail.rejected`, one that refuses for now
`mail.deferred`, and a handler maps them as it maps any failure.

A test gives the state an outbox's mailer instead: `Outbox.create()`, then `outbox.mailer(clock)`. It checks and
writes each message exactly as a server's mailer does, then keeps it, and `outbox.sent()` reads back what was sent,
with the envelope's recipients and the whole message as `data`, the same bytes on every backend.

```fortis
// accept
import fortis.host { Clock, Network }
import fortis.http.client { Header }
import fortis.http.server { PublicApi, operations, post }
import fortis.mail { Address, BadAddress, Deferred, Mailer, Message, Outbox, Rejected }

export class Receipt derive Codec {
  export email: String
  export order: Int<1..>
}

export class Receipts {
  mailer: Mailer
  shop: Address

  @post("/receipts", status: 202, failures: { BadAddress: 422, Rejected: 502, Deferred: 503 })
  export PublicApi try func send(self, receipt: Receipt) Receipt {
    let customer = Address.parse(receipt.email) or fail
    self.mailer.send(Message(sender: copy self.shop, to: List.of(move customer), subject: "Your order ${receipt.order}", text: "Thank you for your order.\n")) or fail
    return copy receipt
  }
}

application Shop {
  state: Receipts
  routes: [Receipts.send, operations]
}

test "an order sends its receipt" (network: Network, clock: Clock) {
  let outbox = Outbox.create()
  let shop = Address.parse("orders@shop.example").withName("Orders")
  let server = Shop.start(network, state: Receipts(mailer: outbox.mailer(clock), shop: move shop))
  let json = List.of(Header.of("Content-Type", "application/json"))
  expect server.client().send("POST", "/receipts", json, "{\"email\":\"ada@example.com\",\"order\":1}").status == 202
  expect server.client().send("POST", "/receipts", json, "{\"email\":\"ada\",\"order\":2}").status == 422
  let receipt = outbox.sent().at(0)
  expect outbox.sent().count() == 1
  expect receipt.recipients == List.of("ada@example.com")
  expect receipt.subject == "Your order 1"
  expect receipt.data.contains("From: Orders <orders@shop.example>\r\n")
}

test "a subject that would start a header is refused" (clock: Clock) {
  let outbox = Outbox.create()
  let shop = Address.parse("orders@shop.example")
  let customer = Address.parse("ada@example.com")
  expect outbox.mailer(clock).send(Message(sender: copy shop, to: List.of(copy customer), subject: "Hello\r\nBcc: everyone@example.com", text: "Hi")) fails
  expect outbox.sent().count() == 0
}
```

`main` reads the server's address and login from its configuration. The password is a `Secret`, and
`SmtpLogin.of(user, password, secrets)` releases it for the kit's use with `SecretAccess`, writing the same audit
record as `reveal` (Platform 8.1). The kit sends it to the server named beside it, inside TLS, and nowhere else; a
login with `SmtpSecurity.Plain` is refused when the mailer is made. Narrow the `Network` to the mail server, so the
service reaches it and nothing else. A test's `Network` reaches loopback only, so a test's mailer for a real server
sends nothing (`network.unreachable`): give the state an outbox's mailer instead.

```fortis
// accept
import fortis.config { Config }
import fortis.host { Clock, Environment, FileSystem, Network, Secret, SecretAccess }
import fortis.mail { Address, Mailer, Message, Smtp, SmtpLogin }

export class MailConfig {
  export smtpHost: String<scalars: 1..253> = "smtp.example.com"
  export smtpUser: String<scalars: 1..200> = "orders"
  export smtpPassword: Secret[String]
}

try func mailer(network: Network, clock: Clock, environment: Environment, files: FileSystem, secrets: SecretAccess) Mailer {
  let config: MailConfig = Config.load(environment, files, List.of()) or fail
  let outbound = network.allowHosts(List.of(copy config.smtpHost)) or fail
  return Mailer.create(outbound, clock, Smtp(host: copy config.smtpHost, login: SmtpLogin.of(config.smtpUser, config.smtpPassword, secrets))) or fail
}

test "a test's mailer reaches no mail server" (network: Network, clock: Clock) {
  let made = Mailer.create(network, clock, Smtp(host: "smtp.example.com"))
  let shop = Address.parse("orders@shop.example")
  expect made.send(Message(sender: copy shop, to: List.of(copy shop), subject: "Hello", text: "Hello.\n")) fails
}
```

A receipt need not hold up the answer to an order: enqueue what it is about, and let a job write the message and send
it ([Work in the background](#work-in-the-background)). The job's retries suit mail, since a server that defers asks
for minutes, not seconds: `retry: { attempts: 5, backoff: 30s, maxBackoff: 30min }` waits 30 seconds, then 1, 2 and 4
minutes. A refusal for good (`mail.rejected`), an address that is none (`mail.bad_address`) and a message the kit cannot
write (`mail.bad_message`) fail the same way every time, so the job matches them, logs once and returns, rather than
spend its attempts on them:

```fortis
// accept
import fortis.host { Clock, Network }
import fortis.http.server { PublicApi, post }
import fortis.jobs { JobFull, JobOutcome, JobRun, Queue, TaskContext, job }
import fortis.mail { Address, BadMessage, Mailer, Message, Outbox, Rejected }

export class SendReceipt derive Codec {
  export email: String
  export order: Int<1..>
}

export class Shop {
  mailer: Mailer
  shop: Address

  @post("/orders", status: 201, failures: { JobFull: 503 })
  export PublicApi try func placeOrder(self, receipts: Queue[SendReceipt], receipt: SendReceipt) Int {
    receipts.enqueue(copy receipt) or fail
    return receipt.order
  }

  @job(retry: { attempts: 5, backoff: 30s, maxBackoff: 30min })
  export try recovers func sendReceipt(self, receipt: SendReceipt, run: TaskContext) {
    let customer = Address.parse(receipt.email) catch e {
      run.log.warn("a receipt with no address", order: receipt.order)
      return
    }
    self.mailer.send(Message(sender: copy self.shop, to: List.of(move customer), subject: "Your order ${receipt.order}", text: "Thank you for your order.\n")) catch e {
      match move e {
        is Rejected(stage: stage, reply: reply) => {
          run.log.warn("a receipt refused", order: receipt.order, stage: stage, reply: reply)
          return
        }
        is BadMessage(field: field) => {
          run.log.warn("a receipt that cannot be written", order: receipt.order, field: field)
          return
        }
        otherwise(other) => {
          fail move other
        }
      }
    }
  }
}

export application Orders {
  state: Shop
  routes: [Shop.placeOrder]
  jobs: [Shop.sendReceipt]
}

func sent(attempt: Int<1..100>) JobRun => JobRun(job: "main.Shop.sendReceipt", attempt: attempt, outcome: JobOutcome.Succeeded, code: null)

test "an order's receipt is sent by its job" (network: Network, clock: Clock) {
  let outbox = Outbox.create()
  let shop = Address.parse("orders@shop.example").withName("Orders")
  let server = Orders.start(network, clock, state: Shop(mailer: outbox.mailer(clock), shop: move shop))
  expect server.client().post("/orders", json: "{\"email\":\"ada@example.com\",\"order\":1}").status == 201
  expect server.client().post("/orders", json: "{\"email\":\"ada\",\"order\":2}").status == 201
  expect outbox.sent().count() == 0
  expect server.runJobs() == List.of(sent(1), sent(1))
  expect outbox.sent().count() == 1
  expect outbox.sent().at(0).recipients == List.of("ada@example.com")
}
```

The order is answered before the receipt is written, and the test runs the job with `runJobs()`, on every backend.
Delivery is at least once, as for any job: a session whose final reply is lost is sent again, with a new message ID.
The envelope is all or nothing, so a retry never sends a second copy to a recipient the server took the first time.

What this release leaves for later: DKIM signing (a submission server that signs covers it), bounces, provider HTTP
APIs, XOAUTH2, internationalised addresses, inline images and styles, rate limits and idempotency keys, and reusing
SMTP sessions. A link in the HTML part must be absolute to work in a mail reader.

## Where to look next

- The [core library](library.md) lists every operation of `fortis.http.server`, `fortis.http.client`,
  `fortis.runtime`, `fortis.jobs`, `fortis.security` and `fortis.config`, with its effects and contract (LR 15).
- The [Platform Specification](../Fortis_Platform_Specification.md) states the host (Platform 2.3), the HTTP kit
  (Platform 4), telemetry (Platform 6), security (Platform 8) and configuration (Platform 10.1).
- [Known limitations](known-limitations.md) lists what this release does not do yet, each with its recorded workaround where there is one.
