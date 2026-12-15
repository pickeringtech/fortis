# Web services, by rule

<!-- covers: LR 4.3, LR 11.8, LR 14, LR 16 -->
*Agent mode. Human mode: [Build a web service](../guide/web-service.md). Source of truth: LR 16 and the Platform
Specification (Platform 2.3, 4, 6.6, 8, 10.1); the codes are in [codes.md](codes.md) (`E-APP`, `E-HTTP`).*

The v0.3.0 showcase, `examples/showcase/v0.3.0-orders-service`, is the reference program: one package, every form
below, served on all three backends by the release check.

`fortis new NAME --web` starts a service: two endpoints over a `Mutex`, `Config.load`, `operations`, tests and a
Dockerfile (Platform 2.3).

For v0.3.1's database state, connection calls and model operations, continue with [Data, by rule](data.md)
(LR 11.6, LR 16; Platform 5). Its execution boundary is stated there.

## Connections

Every connection is a declaration or a call (Platform 2.3). Nothing is registered by name or convention.

| Connection | Form | Source |
|---|---|---|
| kit imports | `import fortis.http.server { PublicApi, RequestContext, get, post, operations }`, `fortis.http.client`, `fortis.mail`, `fortis.runtime`, `fortis.security`, `fortis.config`, `fortis.codec.json`; a package imports them with no manifest entry | LR 4.3 |
| entry | `main` takes its capabilities, calls `Config.load`, builds the authenticator and the state, calls `App.run(network, clock, port:, tls:, authenticate:, state:)` | LR 4.6; Platform 2.3 |
| head | `application App { state: S  caller: C  routes: [...]  readiness: [...]  metrics: [...]  jobs: [...]  shutdownDeadline: 10s  files: "public" }`; `state:` and `routes:` required; with `jobs:`, `run` and `start` take the `Clock` with no default | LR 16; Platform 2.3 |
| job | `import fortis.jobs { Queue, TaskContext, job, schedule }`; `@job(retry: { attempts: 5, backoff: 2s })` on a method of `S` taking `self` and one `derive Codec` payload (and at most one `run: TaskContext`), returning nothing; listed in `jobs:` | Platform 5.5 |
| enqueue | a route or job takes `receipts: Queue[Payload]` and calls `receipts.enqueue(Payload(...)) or fail` (`job.full`, `job.stopping`); a listed job's payload must be `Payload` (E-APP-005) | Platform 5.5 |
| schedule | `@schedule(every: 1h)` or `@schedule(cron: "0 3 * * *")`, UTC, no payload; listed in `jobs:` | Platform 5.5 |
| state to handler | an endpoint is a method of `S` taking `self` (a read loan); writes go through `Mutex`, `Shared` or atomics in `S`'s fields | Platform 2.3; LR 12.7 |
| caller to handler | the parameter whose type implements `Identity` (`who: C`), bound only with `auth:` or `scopes:`; its type is the head's `caller:` | Platform 2.3, 8.2 |
| rule | `auth: Rule.Variant`, a value of a type implementing `Authorisation[C]` with `pure func grantedTo(self, who: C) Bool` | Platform 4.1, 8.2 |
| logger | a parameter `request: RequestContext`; `request.log.info(message, name: value, ...)` | LR 13; Platform 6.6 |
| custom metric | `observation Schema { label: Bool }`, listed in `metrics:`, counted by `record Schema(label: ...)` | LR 13; Platform 6.6 |
| operational routes | `operations` (`/health`, `/ready`, `/metrics`) listed in `routes:`; `Routes.of(...)` groups routes | Platform 2.3, 4.1 |
| test | `test "..." (network: Network) { let server = App.start(network, state: ...)  let client = server.client() ... }` | LR 14; Platform 2.3 |

## Endpoints

| Fact | Source |
|---|---|
| An endpoint carries `@get`, `@post`, `@put`, `@patch` or `@delete` (path first), writes `PublicApi`, and is listed in the head's `routes:` directly or through a group. | LR 11.8; Platform 4.1 |
| Properties: `status:` (200 to 299, the success status), `failures: { Error: 404 }` (400 to 599), `auth:`, `scopes: ["orders:write"]` (string literals, each a scope token, none twice; all must be held), `lenient: { param: true }`, `responses:` for an envelope enum, one status from 100 to 599 per variant. | Platform 4.1, 8.2 (X-1417) |
| Each parameter binds from one place: a `{name}` of the path, the query string (`GET`, `DELETE`), the JSON body (other methods), the request's context (`RequestContext`, `Logger`) or the caller (`Identity`). Refinements and constructors run before the body. | Platform 4.1 |
| A body or query value of the wrong type, a refinement it fails, or a key its class does not declare (without `lenient`) is a 422 problem, `codec.invalid` or `codec.unknown_field`, naming the parameter. | Platform 4.1, 4.5 |
| A `model` is never a body or query parameter, nor anywhere inside one (a field of a request class, `List[Item]`, a type argument, an optional, a payload), an optional one included (`E-HTTP-002`; D-3001): take a class of the request's own fields (`derive Codec`) and make the model from it in the handler, or name a coercion that makes it (`item: Item coerced by newItem`), so a request never sets a column the handler did not take, its key included (D-2326). | Platform 4.1 |
| An endpoint never takes a capability (`network: Network`, `clock: Clock`, any `fortis.host` capability, optional or `Shared` included): `E-HTTP-002`. A capability enters only through `main`: hold it, or what `main` makes from it (a `Client` from the `Network`), in the state and reach it through `self` (D-2332). Nor a `Database`, `Db` or `Tx`: hold the `Database` in the state and obtain a `Db` or `Tx` from it with a call. A newtype over any of these, or over a `model`, is the same parameter. | LR 11.6; Platform 4.1, 5.2 |
| A coerced parameter (`order: OrderRequest coerced by orderRequest`) binds from its place as its coercion's parameter type, the accepted type, which must be `Decodable` (the path-type domain in a path; `E-HTTP-002`, `E-HTTP-003`); the coercion then runs, once, before the handler. Its failure is a 422 problem with its code and `"parameter"`, or the status `failures:` maps the error to; the handler never runs. A coercion over a `StringView` (`Text.lower`) or a context or caller type cannot coerce such a parameter (`E-HTTP-002`). The body type needs no `Codec`. | LR 8.5; Platform 4.1 |
| The handler's result is its body type, written as JSON (Platform 4.5's table). A declared error in `failures:` is that status; any other failure is 500. | Platform 4.1, 4.5 |
| A problem is `application/problem+json`: `type`, `title`, `status`, `code` (the failure code) and `requestId`, never a payload value. | Platform 4.1 |
| `who` without `auth:` or `scopes:`, a `who` whose type is not the head's `caller:`, `scopes:` on a page, two callers with `scopes:` alone, and an endpoint taking `editable self` or `owned self` are refused (`E-TYP-150`). | Platform 2.3, 4.1 |
| `who` is never `coerced by` (`E-TYP-186`): the authenticator's `identify:` makes the caller from the claims, before `scopes:` and `auth:`. | LR 8.5; Platform 4.1 (X-1417) |

## Host and lifecycle

| Fact | Source |
|---|---|
| `run` listens on `127.0.0.1` only, on its port (default 8080), unless `address:` names another: an IPv4 or IPv6 literal, `"0.0.0.0"` or `"::"` for every interface, as a container passes; an address that is not one, or that cannot be bound, is `runtime.port_unavailable`. `start` takes the same `address:`, port 0 meaning one the system chooses, and returns a `RunningServer` that stops when destroyed; with a test's `Network` it listens on loopback whatever the address. | Platform 2.3, 10.1 |
| Each request is a task on a bounded pool of host threads (at least 4 workers, a queue of 16 each); past it, a 503 problem `http.overloaded`. A synchronous handler runs to completion; an `async` or `async try` handler runs as the request's task and may await and own scopes. | Platform 2.3 |
| One request is evaluated at a time, so a request a handler sends to its own server is answered only after the handler returns: it waits out the client's 30 s and fails `http.timeout` on every backend, and the handler answers 500 unless it handles that failure. A test or `main` may send its running server requests. | Platform 2.3 |
| SIGTERM or SIGINT (on Windows, Ctrl-C or Ctrl-Break to the program's process group; X-1232): `/ready` answers 503, intake stops, requests in flight finish within `shutdownDeadline` (default 30 s), exit 0. A request still running at the deadline, its answer still being sent included (D-2402), is reported by ID and route, and the process exits 1 (`runtime.shutdown_deadline`). Destroying a server `start` started stops it the same way: a request still running at its deadline ends the process with exit 1 at once (X-960). | Platform 2.3 |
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
| Connections are kept on the VM and natively, one pool per process shared by every client with the same origin, trust, `Network` rules and settings; the interpreter closes each after its response. `withMaxConnections(count)` (64; `Int<1..1024>`, a request waits within its timeout) and `withIdleTimeout(timeout)` (30 s; zero or less keeps none and writes `Connection: close`). A stale kept connection: `GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE` (or a request nothing of which was written) sent once more on a new one; a `POST` fails `http.bad_response`. | Platform 4.6.1; X-1420 |
| `let payments = network.allowHosts(List.of("api.example.com")) or fail`, then `Client.create(payments)`: reaches the listed hosts and nothing else. `try`; the parameter is a `List[String]`. Narrow once, in `main`, and pass on only the result. | Platform 2.2 |
| An entry is a whole name or an IP address, any port, case and a final dot ignored: no wildcard, subdomain, URL, port or path. A bad entry fails `network.bad_host` with its `index`. A name never permits an address, nor an address a name. | Platform 2.2 |
| A host outside the list, a redirect's included, fails `network.not_allowed` before any lookup. `network.resolve` obeys the list. Serving does not read it; `server.client()` keeps the list of the `Network` the server was started with. | Platform 2.2, 2.3 |
| Narrowing twice keeps the hosts in both lists; `List.of()` reaches none; nothing widens. A test's `Network` stays on loopback, so a listed outside host fails `network.unreachable` there. | Platform 2.2; LR 14 |
| A listed name's addresses are checked (X-1420), the HTTP client's, the mailer's and PostgreSQL's alike: never a link-local one (169.254.169.254, also as NAT64, 6to4, Teredo or IPv4-compatible IPv6), a cloud's metadata address (`fd00:ec2::254`, `100.100.100.200`) or one of scope none (`0.0.0.0`, multicast, a Teredo address whose two IPv4 readings disagree, D-3133, and every address under the local-use NAT64 prefix `64:ff9b:1::/48`, whose translator may map it anywhere, X-1460; an operator's own translation prefix is scoped as ordinary IPv6, so narrowing cannot see through it), and only the scopes of its first answer in the process (its first answer with a usable address; public alone when that answer had a public address); none left fails `network.not_allowed`, nothing sent. List the address itself to reach it. A `Network` never narrowed reaches every address. | Platform 2.2 |
| Lookups: an address, `localhost` and a name under `.localhost` need none; any other name goes to the system's resolver on a helper thread within the call's deadline (`http.timeout` past it; `network.resolve`: 10 s, `network.unreachable`); no cache of Fortis's own; the addresses are raced 250 ms apart (happy eyeballs). `network.resolve(host)` gives the first permitted address as text. | Platform 2.2 |
| Not covered: over plain `http` a false DNS answer can send a listed name to another address in the same scope (use `https`); it is no operating-system sandbox; a narrowed `Network` has the same type as a full one. | Platform 2.2 |
| A program cannot make a `Network`: `Network()` is `E-EFF-010`, its own `class Network` is another type, and no request supplies one. | LR 11.6; Platform 4.1 |

## Mail

> Preview: `fortis.mail` is a preview in 1.1.0 (the owner's decision of 10 December; X-1419): it may change before
> Edition 2 (LR 4.8), each change recorded in the stability check's exceptions under X-1419.

| Fact | Source |
|---|---|
| `import fortis.mail { Address, Mailer, Message, Outbox, Smtp, SmtpLogin }`. `Mailer.create(network, clock, Smtp(host: ..., login: ...)) or fail` once in `main`; keep it in the state like a client; it keeps the `Network`'s and the `Clock`'s authority, so `mailer.send(message) or fail` is `io`, `nondet` and blocks, and needs no authority parameter. | Platform 4.7; LR 11.6 |
| `Smtp`: `port` 587, `security` `SmtpSecurity.StartTls` (or `Tls`, port 465, or `Plain` for a relay), `login: SmtpLogin.of(user, password, secrets)` (a `Secret[String]` and `SecretAccess`; writes the `secret.reveal` audit record), `hello` `localhost`. `Plain` with a login, a host that is no host and a bad `hello` fail `mail.bad_settings` with `field`. `withTimeout` (60 s), `withMaxSize` (10 MiB), `trusting(pem)`. | Platform 4.7, 8.1 |
| `Address.parse(text) or fail` (ASCII `local@domain` only, else `mail.bad_address`, no payload), `.withName(name)`. `Message(sender:, to:, subject:, text:)` with `cc`, `bcc`, `replyTo`, `html: Html[Flow]`, `attachments: List.of(Attachment(name:, contentType:, content: bytes))` and `headers` when needed. | Platform 4.7 |
| Before anything is sent: 1 to 100 recipients, no control character in a subject, a name or a file name, a `type/subtype` content type, no header the kit writes itself; else `mail.bad_message` with `field` (`recipients`, `subject`, `to[1].name`, `headers[0]`, ...). Then `mail.too_large` with `limit`. | Platform 4.7 |
| The session fails `mail.rejected` or `mail.deferred` (`stage`, `reply`, `status`), `mail.login_failed` (`reply`), `mail.insecure`, `mail.untrusted_certificate`, `mail.timeout`, `mail.bad_reply`, or the client's `network.not_allowed` and `network.unreachable`. Map them in `failures:` (`Rejected: 502, Deferred: 503`); a job that should stop retrying matches `Rejected`, `BadAddress`, `BadMessage` and returns. | Platform 4.7 |
| Send from a job, not the handler: the route enqueues what the message is about (`receipts.enqueue(SendReceipt(...)) or fail`), and a `try recovers` job with `retry: { attempts: 5, backoff: 30s, maxBackoff: 30min }` writes and sends it, ending `send(...) catch e { match move e { is Rejected(stage: stage) => { run.log.warn("refused", stage: stage); return } otherwise(other) => fail other } }`. A run's `timeout:` bounds the session as a route's deadline does; delivery is at least once, the envelope all or nothing. A test runs it with `server.runJobs()` against an outbox's mailer. | Platform 4.7, 5.5 |
| In a test: `let outbox = Outbox.create()`, give the state `outbox.mailer(clock)`, then read `outbox.sent()`: each `Sent` has `sender`, `recipients`, `subject`, `text`, `html`, `attachments` (names) and `data` (the whole message, CR LF line ends), the same bytes on every backend. | Platform 4.7; LR 14 |

## Configuration, secrets and authentication

> Preview: tokens from an identity provider (`fortis.security.issuers`, `scopes:` on the HTTP aspect, `Claims.texts`, `Claims.scopes`, `ApiKeys.scoped`, `Bearer.scoped`, and `fortis.security.testing`'s issuer; X-1417) are a preview in 1.1, by the owner's decision of 10 December: they may change in a 1.x release without waiting for a new edition (LR 4.8).

| Fact | Source |
|---|---|
| `let config: C = Config.load(environment, files, args) or fail`; layers: field initialisers, `config/base.yaml`, `config/<stage>.yaml`, `.env` (development and test), `APP__FIELD_NAME`, `--field-name=value`. | Platform 10.1 |
| A `Secret[String]` field is set only from `.env` or the environment; a string field named like a credential (`key`, `token`, `password`, `secret`) must be a `Secret`. | Platform 10.1 |
| A secret is never encodable, a log field, a metric label or captured; interpolated, it shows a fingerprint. | LR 15; Platform 8.1 |
| `Jwt.verifier(key:, algorithm:, issuer:, audience:, identify: C.fromClaims)` (HS256, RS256, ES256, EdDSA), `ApiKeys.header(name, key:, caller:)`, `Bearer.token(key:, caller:)`, `Authenticators.of(first, then)`. | Platform 8.2 |
| Tokens from an issuer: `let issuer = Issuer.create(Client.create(network.allowHosts([...]) or fail), url: config.issuer) or fail` (`fortis.security.issuers`; discovery and the key set, fetched at start, kept fresh through rotation), then `issuer.verifier(audience: "orders", identify: C.fromClaims) or fail` (RS256 unless `algorithms:` lists PS256, ES256, EdDSA). The egress list names every host the issuer's metadata and keys are on. | Platform 8.2 (X-1417) |
| Scopes: a token's `scope` and `scp` claims; a key's from `ApiKeys.scoped(name, key:, caller:, scopes: [...])` or `Bearer.scoped(key:, caller:, scopes: [...])`; a session's none. `claims.scopes()`, and `claims.texts("roles")` for an array claim (empty for anything else). | Platform 8.2 (X-1417) |
| A refused credential is a 401 problem `http.unauthorized` with `WWW-Authenticate: Bearer` and no reason; the reason (`auth.expired`, `auth.signature`, `auth.algorithm`, `auth.key_unknown`, `auth.missing`, `auth.unknown_key`, ...) is logged with the request's ID. A credential without every `scopes:` scope is a 403, `http.forbidden`, with `WWW-Authenticate: Bearer error="insufficient_scope", scope="..."`, before the rule runs; a denied rule is a 403 without it. An issuer whose keys cannot be had is a 503, `auth.keys_unavailable`. | Platform 4.1, 8.2 |

## The OpenAPI document (v1.1)

| Fact | Source |
|---|---|
| `fortis openapi DIR\|FILE.ft [--application NAME] [--out FILE \| --check FILE]` checks the program, then writes the OpenAPI 3.1.1 document of its `application` head: JSON, two-space indentation, the same bytes on every host. Several heads: name one with `--application`, else exit 2. A check error: its records, exit 1, no document. | Platform 4.4 |
| `--check FILE` writes nothing: exit 0 when FILE is exactly the document, else 1 with the command that brings it up to date. Records go to standard error; standard output holds only a document. | Platform 4.4 |
| One operation per route, `operationId` its declaration (`OrderBook.getOrder`; `health`, `ready`, `metrics`). Path then query parameters in the handler's order; `who` and server-context parameters are never parameters. One class body parameter is the whole body; other body parameters are members of one object; `Form[T]` is `application/x-www-form-urlencoded`. | Platform 4.1, 4.4 |
| `responses` lists every status the route can answer: its success, its envelope's variants, `failures:` as problems whose `code` is narrowed to the codes at that status (`x-fortis-errors` maps each to its error type), and the host's answers after the route is matched (400, 401, 403, 413, 415, 422, 429, 500, 503). The host's answers before matching are `components.responses` `host.NNN`, listed by `x-fortis-host-responses`. | Platform 4.4, 6.6 |
| A schema is the JSON wire text's: an integer beyond ±(2^53 − 1) is an integer or a digit string, exact bounds in `x-fortis-integer`; a class, an enum and a newtype are components named by the type (module-qualified on a clash), each with `x-fortis-type`; a `lenient` parameter's copy is `Name-lenient`. | Platform 4.4, 4.5 |
| `auth:` and `scopes:` endpoints list a scheme per builder `main` calls: `Jwt.verifier`, an issuer's `verifier` and `Bearer.token` are `bearer`, `ApiKeys.header(NAME, ...)` and `ApiKeys.scoped(NAME, ...)` are `apiKey.NAME`, `Sessions.cookie` is `session`; none called gives `bearer`. `x-fortis-auth` is the rule as written. | Platform 4.4, 8.2 |
| With `scopes:`, each alternative lists the endpoint's scopes (`[{"bearer": ["orders:write"]}]`), a session is not offered, and the 403 names `WWW-Authenticate`; an issuer's verifier adds `auth.keys_unavailable` to the 503. | Platform 4.4 (X-1417) |
| The `//` run above the head, a handler, a type, a field or a payload variant is its `description`: it is published. | LR 3.7; Platform 4.4 |
| A coerced parameter is described by its accepted type, the coercion's parameter type; the 422's `x-fortis-coercion` names each coerced parameter's coercion; the coercion's failure codes are the 422's, except those `failures:` maps, which are under their own status. The body type never appears. | LR 8.5; Platform 4.1, 4.4 |
| `E-HTTP-006` (`fortis openapi` only): paths that differ only in parameter names, or one method on two templates OpenAPI counts as one; an `ApiKeys.header` or `ApiKeys.scoped` name that is not a literal or `const`. `fortis check` accepts both. | Platform 4.4 |

## Tests

| Fact | Source |
|---|---|
| A test's `Network` reaches loopback only; `App.start(network, ...)` listens on `127.0.0.1`; `server.client()` sends real requests (`get`, `post(path, json:)`, `send(method, path, headers, body)`). | LR 14; Platform 2.3 |
| A test holds a `Secret` as `main` does: it writes `.env` into its own `FileSystem`, which only its owner can enter, and calls `Config.load` (X-943; D-1058 fixed). | LR 14; Platform 10.1 |
| A test signs its own tokens: `let local = TestIssuer.start(network, clock)` (`fortis.security.testing`, test code only, `E-TYP-120` elsewhere), `Issuer.create(Client.create(network), url: local.url)`, `local.token(TestClaims.of(subject: "7", audience: "orders").scopes(["orders:write"]))`; `local.rotate()` signs with the next key. Pass the same `clock` to the issuer and the server. | LR 14; Platform 8.2 (X-1417) |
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
