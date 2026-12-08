# Web services, by rule

<!-- covers: LR 4.3, LR 11.8, LR 14, LR 16 -->
*Agent mode. Human mode: [Build a web service](../guide/web-service.md). Source of truth: LR 16 and the Platform
Specification (Platform 2.3, 4, 6.6, 8, 10.1); the codes are in [codes.md](codes.md) (`E-APP`, `E-HTTP`).*

The v0.3.0 showcase, `examples/showcase/v0.3.0-orders-service`, is the reference program: one package, every form
below, served on all three backends by the release check.

For v0.3.1's database state, connection calls and model operations, continue with [Data, by rule](data.md)
(LR 11.6, LR 16; Platform 5). Its execution boundary is stated there.

## Connections

Every connection is a declaration or a call (Platform 2.3). Nothing is registered by name or convention.

| Connection | Form | Source |
|---|---|---|
| kit imports | `import fortis.http.server { PublicApi, RequestContext, get, post, operations }`, `fortis.http.client`, `fortis.runtime`, `fortis.security`, `fortis.config`, `fortis.codec.json`; a package imports them with no manifest entry | LR 4.3 |
| entry | `main` takes its capabilities, calls `Config.load`, builds the authenticator and the state, calls `App.run(network, clock, port:, tls:, authenticate:, state:)` | LR 4.6; Platform 2.3 |
| head | `application App { state: S  caller: C  routes: [...]  readiness: [...]  metrics: [...]  shutdownDeadline: 10s }`; `state:` and `routes:` required | LR 16; Platform 2.3 |
| state to handler | an endpoint is a method of `S` taking `self` (a read loan); writes go through `Mutex`, `Shared` or atomics in `S`'s fields | Platform 2.3; LR 12.7 |
| caller to handler | the parameter whose type implements `Identity` (`who: C`), bound only with `auth:`; its type is the head's `caller:` | Platform 2.3, 8.2 |
| rule | `auth: Rule.Variant`, a value of a type implementing `Authorisation[C]` with `pure func grantedTo(self, who: C) Bool` | Platform 4.1, 8.2 |
| logger | a parameter `request: RequestContext`; `request.log.info(message, name: value, ...)` | LR 13; Platform 6.6 |
| custom metric | `observation Schema { label: Bool }`, listed in `metrics:`, counted by `record Schema(label: ...)` | LR 13; Platform 6.6 |
| operational routes | `operations` (`/health`, `/ready`, `/metrics`) listed in `routes:`; `Routes.of(...)` groups routes | Platform 2.3, 4.1 |
| test | `test "..." (network: Network) { let server = App.start(network, state: ...)  let client = server.client() ... }` | LR 14; Platform 2.3 |

## Endpoints

| Fact | Source |
|---|---|
| An endpoint carries `@get`, `@post`, `@put`, `@patch` or `@delete` (path first), writes `PublicApi`, and is listed in the head's `routes:` directly or through a group. | LR 11.8; Platform 4.1 |
| Properties: `status:` (200 to 299, the success status), `failures: { Error: 404 }` (400 to 599), `auth:`, `lenient: { param: true }`, `responses:` for an envelope enum, one status from 100 to 599 per variant. | Platform 4.1 |
| Each parameter binds from one place: a `{name}` of the path, the query string (`GET`, `DELETE`), the JSON body (other methods), the request's context (`RequestContext`, `Logger`) or the caller (`Identity`). Refinements and constructors run before the body. | Platform 4.1 |
| A body or query value of the wrong type, a refinement it fails, or a key its class does not declare (without `lenient`) is a 422 problem, `codec.invalid` or `codec.unknown_field`, naming the parameter. | Platform 4.1, 4.5 |
| The handler's result is its body type, written as JSON (Platform 4.5's table). A declared error in `failures:` is that status; any other failure is 500. | Platform 4.1, 4.5 |
| A problem is `application/problem+json`: `type`, `title`, `status`, `code` (the failure code) and `requestId`, never a payload value. | Platform 4.1 |
| `who` without `auth:`, a `who` whose type is not the head's `caller:`, and an endpoint taking `editable self` or `owned self` are refused. | Platform 2.3, 4.1 |

## Host and lifecycle

| Fact | Source |
|---|---|
| `run` listens on `127.0.0.1` only, on its port (default 8080), unless `address:` names another: an IPv4 or IPv6 literal, `"0.0.0.0"` or `"::"` for every interface, as a container passes; an address that is not one, or that cannot be bound, is `runtime.port_unavailable`. `start` takes the same `address:`, port 0 meaning one the system chooses, and returns a `RunningServer` that stops when destroyed; with a test's `Network` it listens on loopback whatever the address. | Platform 2.3, 10.1 |
| Each request is a task on a bounded pool of host threads (at least 4 workers, a queue of 16 each); past it, a 503 problem `http.overloaded`. A synchronous handler runs to completion; an `async` or `async try` handler runs as the request's task and may await and own scopes. | Platform 2.3 |
| One request is evaluated at a time, so a request a handler sends to its own server is answered only after the handler returns: it waits out the client's 30 s and fails `http.timeout` on every backend, and the handler answers 500 unless it handles that failure. A test or `main` may send its running server requests. | Platform 2.3 |
| SIGTERM or SIGINT (on Windows, Ctrl-C or Ctrl-Break to the program's process group; X-1232): `/ready` answers 503, intake stops, requests in flight finish within `shutdownDeadline` (default 30 s), exit 0. A request still running at the deadline is reported by ID and route, and the process exits 1 (`runtime.shutdown_deadline`). Destroying a server `start` started stops it the same way: a request still running at its deadline ends the process with exit 1 at once (X-960). | Platform 2.3 |
| A startup failure (a configuration key, `runtime.port_unavailable`, `http.bad_identity` from `Tls.load`) disposes what was built, reports once and exits 1, before the port is bound. | Platform 2.3, 10.1 |
| `tls: Tls.load(files, chain, key)` serves HTTPS only (TLS 1.2, 1.3). | Platform 2.3, 8.3 |
| Every request has one access record (`kind: access`: `request`, `method`, `route` template, `status`, `duration`, `failure`); `X-Request-Id` of 1 to 64 visible ASCII characters is kept and echoed, otherwise 32 hex digits are drawn. | Platform 6.6 |
| `/metrics` is Prometheus text: `http_requests_total`, `http_request_duration_seconds`, `http_requests_in_flight`, `http_request_failures_total`, and `<schema>_total` for each schema in `metrics:`; labels are route templates, never paths. | Platform 6.6 |

## Async handlers (v0.7; Platform 2.3, Platform 4.1)

- Use `async` for `await`, `scope`, timers and async mutex acquisition; add `try` to propagate failures.
- Client and database calls remain synchronous (X-1117). Fan out with `scope` and `launchBlocking`, launch both
  before awaiting, return `Outcome` from each synchronous closure and consume it with `await task or fail`.
- Bind `let prices = copy self.client`, then capture `copy prices` and owned URLs explicitly. Do not carry a
  receiver loan or `Db`/`Tx` across the pool boundary (LR 12.5, LR 12.7; X-1125).
- Open, use and commit a transaction inside one blocking closure that captures the `Database` handle. A `Tx`
  returned to the handler cannot be committed there (`E-EFF-020`: `commit` blocks) nor moved into another
  `launchBlocking` (`E-ASY-003`: a `Tx` is not `Shareable`) (D-1835).
- A route's `limits: { timeout }` overrides the server default. Expiry answers 503 `http.timeout` once, cancels
  the request task and discards its late response. At the next cancellation point, scopes cancel and join,
  deferred blocks run and live `Tx` values are abandoned and roll back (X-1120).
- Blocking work observes cancellation at `checkpoint()`, directly or in a synchronous helper; consume linear
  outcomes before it. Natively, a `noalloc` recursive helper on that path is refused at build time (D-1563).
  Synchronous calls already in progress are not interrupted by a source checkpoint.
- Native code runs these blocking tasks on the blocking pool's OS threads, so the calls overlap; the interpreter
  and the VM run them one after another (LR 12.5; D-1526). The [quotes showcase](../../examples/showcase/v0.7.0-quotes/) tests both responses,
  timeout and atomic counting on all backends, and requires the overlap natively.

The complete checked service below tests its counter route. The showcase supplies both loopback upstreams to
exercise the async route too.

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

## The client and the hosts it reaches

| Fact | Source |
|---|---|
| `Client.create(network)`: 30 s a call, 8 MiB a body, 5 redirects, certificates verified; each call is `try` and blocks. `withTimeout`, `withMaxBody`, `withMaxRedirects`, `trusting(pem)` give a client with the same reach. | Platform 4.6, 8.3 |
| `let payments = network.allowHosts(List.of("api.example.com")) or fail`, then `Client.create(payments)`: reaches the listed hosts and nothing else. `try`; the parameter is a `List[String]`. Narrow once, in `main`, and pass on only the result. | Platform 2.2 |
| An entry is a whole name or an IP address, any port, case and a final dot ignored: no wildcard, subdomain, URL, port or path. A bad entry fails `network.bad_host` with its `index`. A name never permits an address, nor an address a name. | Platform 2.2 |
| A host outside the list, a redirect's included, fails `network.not_allowed` before any lookup. `network.resolve` obeys the list. Serving does not read it; `server.client()` keeps the list of the `Network` the server was started with. | Platform 2.2, 2.3 |
| Narrowing twice keeps the hosts in both lists; `List.of()` reaches none; nothing widens. A test's `Network` stays on loopback, so a listed outside host fails `network.unreachable` there. | Platform 2.2; LR 14 |
| Not covered: over plain `http` a false DNS answer can send a listed name elsewhere (use `https`); it is no operating-system sandbox; a narrowed `Network` has the same type as a full one. | Platform 2.2 |
| A program cannot make a `Network`: `Network()` is `E-EFF-010`, its own `class Network` is another type, and no request supplies one. | LR 11.6; Platform 4.1 |

## Configuration, secrets and authentication

| Fact | Source |
|---|---|
| `let config: C = Config.load(environment, files, args) or fail`; layers: field initialisers, `config/base.yaml`, `config/<stage>.yaml`, `.env` (development and test), `APP__FIELD_NAME`, `--field-name=value`. | Platform 10.1 |
| A `Secret[String]` field is set only from `.env` or the environment; a string field named like a credential (`key`, `token`, `password`, `secret`) must be a `Secret`. | Platform 10.1 |
| A secret is never encodable, a log field, a metric label or captured; interpolated, it shows a fingerprint. | LR 15; Platform 8.1 |
| `Jwt.verifier(key:, algorithm:, issuer:, audience:, identify: C.fromClaims)` (HS256, RS256, ES256, EdDSA), `ApiKeys.header(name, key:, caller:)`, `Bearer.token(key:, caller:)`, `Authenticators.of(first, then)`. | Platform 8.2 |
| A refused credential is a 401 problem `http.unauthorized` with `WWW-Authenticate: Bearer` and no reason; the reason (`auth.expired`, `auth.signature`, `auth.algorithm`, `auth.missing`, `auth.unknown_key`, ...) is logged with the request's ID. A denied rule is a 403, `http.forbidden`. | Platform 4.1, 8.2 |

## Tests

| Fact | Source |
|---|---|
| A test's `Network` reaches loopback only; `App.start(network, ...)` listens on `127.0.0.1`; `server.client()` sends real requests (`get`, `post(path, json:)`, `send(method, path, headers, body)`). | LR 14; Platform 2.3 |
| A test holds a `Secret` as `main` does: it writes `.env` into its own `FileSystem`, which only its owner can enter, and calls `Config.load` (X-943; D-1058 fixed). | LR 14; Platform 10.1 |
| Each test activation starts with an empty metric registry, so `/metrics` counts only that test's requests (X-947; D-1060 fixed). | LR 14; Platform 6.6 |
| The state's type and its endpoints may be declared in any module of the package; the head's `routes:` names them through its imports (D-1056, fixed). | Platform 2.3 |

## Correction: a route that writes the state

A route reads the state through `self`; a request that writes it does so through a `Mutex` the state holds
(Platform 2.3, LR 12.7).

```fortis
// reject: E-APP-002
import fortis.http.server { PublicApi, post }

export class Tally {
  hits: Int

  @post("/hits")
  export PublicApi func hit(editable self) Int {
    self.hits = Int.wrappingAdd(self.hits, 1)
    return self.hits
  }
}

application Counter {
  state: Tally
  routes: [Tally.hit]      // reject: E-APP-002
}
```

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, post }

export class Tally {
  hits: Mutex[Int]

  @post("/hits")
  export PublicApi try func hit(self) Int {
    let guard = self.hits.lockBlocking() or fail
    let now = guard.get() + 1 or fail
    guard.set(now)
    return now
  }
}

application Counter {
  state: Tally
  routes: [Tally.hit]
}

test "each request adds one under the lock" (network: Network) {
  let server = Counter.start(network, state: Tally(hits: Mutex.create(0)))
  let client = server.client()
  expect client.post("/hits", json: "{}").text() == "1"
  expect client.post("/hits", json: "{}").text() == "2"
}
```
