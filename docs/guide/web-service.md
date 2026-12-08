# Build a web service

<!-- covers: LR 4.3, LR 11.6, LR 11.8, LR 13, LR 14, LR 16 -->
*Human mode. Agent mode: [Web services, by rule](../agent/web-service.md). Source of truth: LR 16 and the
[Platform Specification](../Fortis_Platform_Specification.md), sections 2.3, 4, 6, 8 and 10.1.*

This chapter builds a small JSON web service: an orders service that places orders and reads them back, checks who
is asking, keeps its secrets out of every log, and reports its health and its counts. It is the v0.3.0 showcase,
pinned as [`examples/showcase/v0.3.0-orders-service`](../../examples/showcase/v0.3.0-orders-service/), and every
file of it is shown here whole. The release check serves it on the interpreter, the VM and natively and sends it
real requests.

Continue with [Keep a service's data](data.md) for v0.3.1's SQLite models, connection calls and transactions
(Platform 5). That chapter marks the database execution still pending runtime integration.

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
schemas `/metrics` counts. Nothing answers a request that the head's `routes:` does not reach by following
declarations. The head elaborates to a class, `Orders`, with `run` and `start`; `fortisc elaborate` shows it.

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

Every request writes one access record, a JSON line on standard error, and the order's own record carries the same
request ID:

```text
{"fields": {"account": "1", "id": "1", "quantity": "2"}, "function": "placeOrder", "kind": "log", "level": "info", "message": "order placed", "request": "order-7", "route": "/orders", "rule": "LANG-13-04"}
{"duration": "0.000065", "kind": "access", "method": "POST", "request": "order-7", "route": "/orders", "rule": "PLAT-04-06", "status": 201}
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

The list has limits to know about:

- **Over plain `http`, nothing proves who answers.** A false DNS answer can send an allowed name to another machine.
  Over `https` the certificate check refuses that machine, so use `https` for any host that matters.
- **The system decides what a name means.** Where the system's resolver has search domains, a listed name that it cannot
  find may be looked up inside one of them. The certificate check covers this too.
- **The list is the program's own rule, not a sandbox.** It governs what Fortis code reaches through this `Network`.
  The operating system enforces nothing, so keep the firewall or network policy you would have had. Traces go to the
  collector that the operator's `OTEL_` settings name, whatever the list says.
- **A narrowed `Network` has the same type as a full one**, so a signature does not say which a function was given. A
  reviewer reads where it is narrowed: do it once, in `main`, and hand out only the result.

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

## Where to look next

- The [core library](library.md) lists every operation of `fortis.http.server`, `fortis.http.client`,
  `fortis.runtime`, `fortis.security` and `fortis.config`, with its effects and contract (LR 15).
- The [Platform Specification](../Fortis_Platform_Specification.md) states the host (Platform 2.3), the HTTP kit
  (Platform 4), telemetry (Platform 6), security (Platform 8) and configuration (Platform 10.1).
- [Known limitations](known-limitations.md) lists what this release does not do yet, each with its recorded workaround where there is one.
