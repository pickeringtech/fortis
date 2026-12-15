# Run in production

<!-- covers: LR 11.6, LR 11.8, LR 13, LR 14, LR 16 -->
*Human mode. Agent mode: [Production, by rule](../agent/production.md). Source of truth: LR 11.8 and LR 13,
and the [Platform Specification](../Fortis_Platform_Specification.md), sections 2.3, 4, 6.6, 8 and 10.1.*

The [v0.5 shop](../../examples/showcase/v0.5.0-shop/) keeps the accounts, orders, checked forms, cookie sessions
and migrations of [Build web apps](web-apps.md). This chapter adds the settings that let an operator see its work
and bound its requests: traces, metrics, readiness, sign-in limits and a trusted TLS-terminating proxy.
Its tests start real listeners on loopback and run on the interpreter, VM and native backend. The showcase
harness also runs its entry point against a loopback OTLP receiver, checking a sign-in's spans and secret bytes.

## Start the shop

The shop is in the repository, so clone it and build the toolchain as [CONTRIBUTING.md](../../CONTRIBUTING.md) describes. From
the repository root, check and build the package:

```sh
bin/fortis check examples/showcase/v0.5.0-shop
bin/fortis test examples/showcase/v0.5.0-shop
bin/fortis build examples/showcase/v0.5.0-shop --out build/shop
```

`main` loads `ShopConfig`, opens SQLite, creates or checks the tables, applies the numbered migrations and
constructs the cookie authenticator before calling `Shop.run` (Platform 2.3, 5.3, 8.2). Set `FORTIS_DEV_ROOT`
to an existing, private directory containing a copy of the shop's `migrations/`. This keeps `shop.db` across
restarts. Give `APP__SESSION_KEY` at least 32 random UTF-8 bytes through the environment. Keep the directory
private; the carried file-system race and its workaround are on the [limitations page](known-limitations.md).

Use `FORTIS_STAGE=production`; that stage refuses a `.env` file. `APP__PORT` selects the listener port,
default 8080. Run the native binary under your process supervisor. SIGTERM stops intake, drains requests and
flushes telemetry within `shutdownDeadline` (default 30 s). A handler still running at that deadline, or an answer
still being sent to a client that reads it slowly, gives `runtime.shutdown_deadline` and exit 1 (Platform 2.3): give
the deadline the time your slowest client needs for your largest answer.

The example listens on loopback, behind a proxy on the same machine. Set `APP__TRUSTED_PROXY` to that proxy's
CIDR, default `127.0.0.1/32`. For direct HTTPS, set `APP__TLS_DIRECTORY` to an authorised directory containing
`server.pem` and `server.key`; both session cookies remain `Secure` even on an HTTP upstream connection.
A native build links the build machine's C library, so a binary built on one Linux distribution may not start on an
older one. Building in a container avoids this.

## Run in a container

Two images on Alpine Linux come with each release, for x86-64 from v1.0.1 and for ARM64 as well from v1.1.0, under one tag (Platform 10.1). `fortis` holds the toolchain.
`fortis-runtime` holds what a finished program needs: Alpine, its certificate authorities and a user who is not root. A
Dockerfile builds in the first and copies the program into the second:

```dockerfile
FROM ghcr.io/pickeringtech/fortis:1.1.0 AS build
COPY . /app
RUN fortis test /app && fortis build /app --out /server

FROM ghcr.io/pickeringtech/fortis-runtime:1.1.0
COPY --from=build /server /server
CMD ["/server"]
```

On Alpine a native build is one static executable. Three things differ from running on the machine itself:

- A service listens on loopback unless `main` passes `run` an `address:`, and nothing outside the container reaches that.
  Pass `"0.0.0.0"`, from the configuration, so that a run on your own machine stays private.
- The program's `FileSystem` reaches `/data` and nothing else. Mount a volume there, or the data goes with the container.
- The image sets `FORTIS_STAGE=production`, so a `.env` file is refused. Give secrets to the container when it starts,
  never in the Dockerfile, where anyone with the image can read them.

`docker stop` sends SIGTERM, and Docker waits 10 seconds before it ends the process. A service whose `shutdownDeadline` is
longer, as the default of 30 s is, needs a longer wait (`docker stop -t 35`).
[`docker/example`](../../docker/example/) is a whole application set up this way, and `docker/check.py` builds and runs it.

## Export a trace

Tracing needs no import or extra argument in the application. The host reads its own `OTEL_` settings
(Platform 6.6). For a collector listening locally, set these before starting the binary:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
export OTEL_EXPORTER_OTLP_PROTOCOL=http/json
export OTEL_SERVICE_NAME=shop
export OTEL_TRACES_SAMPLER=parentbased_always_on
export OTEL_EXPORTER_OTLP_TIMEOUT=10000
```

The general endpoint gains `/v1/traces`. `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` overrides it and is used exactly
as given, including its path. `OTEL_EXPORTER_OTLP_TRACES_PROTOCOL` and `OTEL_EXPORTER_OTLP_TRACES_HEADERS`
override the general protocol and headers. Header settings (`OTEL_EXPORTER_OTLP_HEADERS`, or its traces form)
are held as secrets and never quoted in a diagnostic. Pass collector credentials through the environment,
never a source file or a command-line argument. HTTPS export verifies the collector's certificate.
Only unset protocol or `http/json` is accepted; unsupported protocols and malformed recognised configuration
refuse startup with `runtime.bad_telemetry`, without quoting values.

With neither endpoint, tracing is off. `OTEL_SDK_DISABLED=true` also disables it. `OTEL_SERVICE_NAME` defaults
to the application's name, `Shop`; distinct concurrent heads currently share the first head's default name
(D-1315), so give a shared process an explicit service name or run the heads separately. The resource also
holds `service.instance.id`, `telemetry.sdk.name=fortis` and `telemetry.sdk.version`.

A sign-in produces these spans (Platform 6.6):

| Work | Span and contents |
|---|---|
| Incoming request | `SERVER`, named `POST /login`: method, route template, response status, scheme and HTTP version. A 5xx adds `ERROR` status and `error.type`. |
| Observed method | `INTERNAL`, named by the qualified method: `fortis.schema` and only the captured fields the telemetry policy permits, after its transforms. |
| Database operation | `CLIENT`, named by operation and table: database system (`sqlite`), operation and collection. An operation without a table, such as `CONNECT` or `BEGIN`, is named by the operation alone and has no collection. |
| Outgoing HTTP exchange | `CLIENT`, named by method: method, server address and port, scheme and response status when present. Redirect exchanges each have their own span. |

No span holds SQL text, SQL parameters, a URL's path or query, headers, cookies, a client's address or a secret.
The shop never captures a password, email or session identifier. An observation's fields are withheld without
an explicit `FORTIS_TELEMETRY` policy; the span still identifies the schema. A policy permits, redacts or hashes
fields as [Observation](13-observation.md) and Platform 6.1 describe. `permit-all` applies to the record stream
only: a span carries a field only when a policy permits it, after the policy's transforms. A secret cannot be captured at any depth (LR 13).

A valid version-00 W3C `traceparent` continues its trace; malformed input starts a new one. Repeated `tracestate`
fields are joined in order and at most 32 members are kept; a value over 512 characters, a duplicate key or a
malformed member drops the whole `tracestate`, while the parent is still accepted. The client passes its span's
`traceparent` and accepted `tracestate` to the next service, with no baggage. Request access and
`request.log` records carry a `trace` key. Tracing off adds neither the key nor injected trace headers.
Observation records carry integer `start` (Unix nanoseconds) and `duration` (monotonic nanoseconds, including
suspension and cleanup); a `not_started` frame has zero for both (LR 13).

Sampling accepts `always_on`, `always_off`, `traceidratio`, `parentbased_always_on`, `parentbased_always_off`
and `parentbased_traceidratio`. The default is `parentbased_always_on`. A ratio sampler takes
`OTEL_TRACES_SAMPLER_ARG` in 0..1, default 1; zero exports no sampled roots. Parent-based forms honour the
parent's sampling decision. Sampling does not drop required audit records or metric counts (Platform 6.6).

The exporter queues at most 2,048 spans, sends batches of at most 512 every five seconds or when full, and
makes one attempt per batch. The timeout above is milliseconds, default 10000: an ASCII decimal number,
optionally signed or with an exponent, at least 1 ns and below 2^63 ns, with fractional nanoseconds discarded.
A collector that is down or slow cannot fail a request or put exporter network I/O on its path. Queue overflow,
failed batches, spans the collector reports as rejected (`partialSuccess`) and spans left at the shutdown
deadline are dropped and counted in `telemetry_spans_dropped_total`. There is no retry or durable queue. Metrics and logs over OTLP, protobuf,
gRPC, `OTEL_RESOURCE_ATTRIBUTES`, span events and links, and retries are after v1.0 (Platform 6.6).

## Read the metrics

The head lists `operations` among its routes, making `/health`, `/ready` and `/metrics` available
(Platform 2.3, 4.1). `/metrics` serves Prometheus text. The four existing HTTP families count requests,
request duration, requests in flight and failures; their route label is a template, never a raw path.
Schema counters follow them, then the new histograms (Platform 6.6):

| Family | Labels |
|---|---|
| `sign_in_attempt_total` in this shop | `valid`: whether form binding succeeded, not whether the password matched. |
| `db_client_operation_duration_seconds` | `system` (`sqlite` or `postgresql`), `operation`, `collection`; never SQL, parameters or a database URL. |
| `http_client_request_duration_seconds` | `method`, `server_address`, `status` (response status or `error`). |
| `http_client_open_connections` | `server_address`, `state` (`active`, carrying a request, or `idle`): connections the client holds open. |
| `http_client_connections_opened_total` | `server_address`: connections the client opened; against the histogram's count, how often a request found one. |
| `mail_send_duration_seconds` | `server_address` (the mailer's host, or `outbox`), `outcome` (`sent`, `rejected`, `deferred` or `failed`). |
| `telemetry_spans_dropped_total` | No labels; present when tracing is enabled. |

The two new histograms have cumulative buckets 0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1, 5 and 10 seconds,
then `+Inf`, `_sum` and `_count`. A family appears once it has a series. Client addresses in the label name
`server_address` are destination hosts, not the incoming client's address: the first 64 distinct hosts keep
their names and later ones become `other`. HTTP methods outside the seven recognised methods become `other`.

Every scrape ends with two gauges without labels. `service_ready` is 1 when the host is serving and every
readiness check passes, as `/ready` would answer at that moment, else 0, so a dashboard or an alert can read
readiness from the scrape alone; reading it costs what a `/ready` probe costs. `process_start_time_seconds` is the
time the process started, in seconds since the Unix epoch, so a restart shows as a change in it (Platform 6.6).

A schema listed in `metrics:` may have only finite labels: `Bool`, a payload-free enum or an integer refined
to at most 64 values, never optional (LR 13). Do not use emails, user IDs or request paths as metric labels.
`@observe` records an activation; **`record` increments the counter**. The shop's `@trackSignIn` method hook calls
`Store.noteSignIn`, an observed method that captures and records `valid`. Refusals before the handler, such as
429, count in the HTTP families, without incrementing this handler counter. Custom observation histograms move to v1.3.

## Know what it emits

`fortis metrics --definitions` states everything the shop emits, from its checked source and without running it:
each metric family with its type, help text and every value of every label that Fortis knows, each span with its
attributes, each record kind with its fields and every `log` statement, the endpoints, the trace resource, the
settings the host reads, and what an operator sets up to collect each signal (Platform 6.8):

```sh
fortis metrics --definitions examples/showcase/v0.5.0-shop
```

```text
showcase.shop 0.5.0: application Shop (module main)
  listens on 127.0.0.1, port main.ShopConfig.port (default 8080), APP__PORT or --port; https when main passes tls:
  serves /metrics (Prometheus text 0.0.4), /health, /ready (checks: main.Store.database.reachable())

Metrics on /metrics
  http_requests_total: counter, always. Requests answered, by method, route template and status.
    method        DELETE GET HEAD OPTIONS PATCH POST PUT other
    route         / /signup /login /logout /orders /health /ready /metrics unmatched
    status        200 303 400 401 403 404 405 408 409 411 413 414 415 422 429 431 500 503 (at most these)
  ...
  sign_in_attempt_total: counter, once it has a series. Events recorded.
    SignInAttempt.v1, recorded in main.Store.noteSignIn
    valid         false true
  ...
```

On a pipe, or with `--format json`, the same facts come as one JSON document, `fortis.telemetry/v1`, published as
[`reference/schemas/telemetry.schema.json`](../../reference/schemas/telemetry.schema.json): the input a dashboard,
an alert rule or an AI tool builds from, rather than guessing at names. A label whose values are all listed is
closed; `exact: false` marks a list that is a superset, such as the statuses the host could answer that this
shop's routes may never reach; an open label, such as an outgoing request's host, states its bound or pattern.
The gate serves the example services on the interpreter, the VM and native code and compares everything they emit
with their definitions, both ways, so the definition is a fact about the program, not documentation.

## Build its dashboards and alerts

`fortis metrics --out` writes a standard monitoring kit for the shop, made from its definition by fixed rules, so
the same source always gives the same files (Platform 6.8):

```console
$ fortis metrics examples/showcase/v0.5.0-shop --out monitoring
fortis metrics: wrote shop.telemetry.json, shop.dashboard.json, prometheus.yml, shop.rules.yml, shop.rules.test.yml, collector.yml to monitoring
```

- `shop.dashboard.json` is a Grafana dashboard (Grafana 10 and 11 import it): rows for requests, readiness, the
  database, outgoing HTTP, outgoing mail, the counted events and tracing, each only when the shop has those families. Its `job` and
  `instance` variables select the service; `/health`, `/ready` and `/metrics` are left out of the error and latency
  panels, never out of the request counts.
- `prometheus.yml` scrapes the shop, in a job named `Shop` as the dashboard expects, and loads `shop.rules.yml`: the
  alerts for the service down, not ready, answering more than 5% server errors, slow requests, slow database
  operations, failing outgoing requests and dropped spans. Their thresholds are fixed defaults; change them in a copy.
- `shop.rules.test.yml` holds a case for each alert in which it fires and one in which it does not:
  `promtool test rules shop.rules.test.yml` runs them.
- `collector.yml` configures an OpenTelemetry Collector (the contrib distribution) to receive the shop's spans and
  scrape its metrics; its header lists the variables to set on the service and on the collector.
- `shop.telemetry.json` is the definition the files were made from.

`--grafana`, `--prometheus` or `--collector` writes one kind on standard output instead, the three Prometheus files
each after a `# file:` line. Each file starts with a header that names the version and the package it came from, and
`--out` overwrites only files with that header: run it again after a change to the service. A program that serves no
`/metrics` (its head does not list `operations`) is refused with `E-TEL-013` (Platform 6.8).

## Check dashboards and alerts

A dashboard or an alert rule that names a metric, a label or a value the service does not have fails silently: the
panel is empty, the alert never fires (Platform 6.8). `fortis metrics --check` reads dashboards, rules files and Prometheus
configurations, whoever wrote them, a person, a generator or an AI tool, and refuses each query that names something
the definition does not have (each record's fields, under its first line, are left out here):

```console
$ fortis metrics examples/showcase/v0.5.0-shop --check ai-shop.json
ai-shop.json:22:20: error E-TEL-008 [PLAT-06-14] (Telemetry, violated): `http_server_requests_seconds_count` is not a metric of showcase.shop
ai-shop.json:41:20: error E-TEL-009 [PLAT-06-14] (Telemetry, violated): `http_requests_total` has no label `path`
ai-shop.json:56:20: error E-TEL-010 [PLAT-06-14] (Telemetry, violated): `route` is never "/orders/42": a route label is a template
```

Each record carries the query, where it stands in the file (`location`, a JSON Pointer or a YAML path) and the names
it could have used (`candidates`); the exit status is 1. Run it on the `monitoring` folder in CI: a generated file the
generator would now write differently is refused as stale (`E-TEL-012`, Platform 6.8), so a renamed route fails the
build rather than emptying a panel. A target on a Loki or Tempo datasource is not read, and the summary line counts
it; `--foreign 'node_.*'` admits another exporter's metrics. The check judges names and values, not what a query
computes. The codes are in [Errors: kits](errors-kits.md#e-tel-008-a-query-names-a-metric-the-program-does-not-have-platform-68).
## Watch it while it runs

`fortis metrics`, with no switch, in the shop's folder while the shop runs, shows what it is doing (Platform 6.8):
each route's requests per second, share of server errors and p50 and p95 duration, over the last 10 seconds and
since the process started; readiness; the database's operations; the hosts it calls and the mail servers it sends to
(with the share each refused); the counted events; and any series the folder's definition does not list. It reads `/metrics` every 2 seconds and redraws the screen until Ctrl+C:

```sh
fortis run --watch examples/showcase/v0.5.0-shop      # one terminal: the shop, started again at each save
fortis metrics examples/showcase/v0.5.0-shop          # another: the view
```

```text
Shop (showcase.shop 0.5.0) at http://127.0.0.1:8080: up, ready                              12:06:50
  port 8080: the configuration's initialiser; APP__PORT is not set here
  now: the last 10 s, every 2 s; since start: since 11:52:07, when this process began counting

REQUESTS                         now    5xx      p50      p95 | since start    5xx      p50      p95
  GET   /                      0.4/s     0%   2.5 ms   4.8 ms |         214     0%   2.6 ms     5 ms
  POST  /login                 1.2/s     0%    80 ms   425 ms |         313   1.9%    77 ms   152 ms
  GET   /orders                0.3/s     0%    18 ms    24 ms |           3     0%    18 ms    24 ms
  any   unmatched              0.1/s     0%   2.5 ms   4.8 ms |           9     0%   2.5 ms   4.8 ms
  /health, /ready and /metrics: 1.0/s now, 1,393 since start (--all lists them)

FAILURES                                                  now | since start
  unmatched  http.not_found                             0.1/s |           9
  /login     data.busy                                      0 |           6
  /login     http.rate_limited                              0 |           5
  ...
```

It finds the shop where `fortis run` starts it: the port and address come from `ShopConfig`'s initialiser, from
`config/` and `.env` in the directory `FORTIS_DEV_ROOT` names, and from `APP__PORT` and `APP__ADDRESS` in its own
environment, and the second line says which one set the port. It reads those two keys and no other, so a secret in
the same files is never read. A port given to the shop as an argument, or in another environment, is one the view
cannot see: give the address with `--url http://HOST:PORT`, which also watches a service on another machine. When
nothing answers, the view says how to start the service and waits, so it can be started first. When the shop starts
again, which `--watch` does at each save, the header says so, the figures start again, and the definition is derived
again from the saved source.

A rate is the difference of two readings over the time measured between them, as a dashboard's rate is, but without
extrapolation; p50 and p95 are estimated from the histogram's buckets as Prometheus estimates them, so the view and a
dashboard agree. A series the definition does not list is shown last, as drift: the running service is not the source
in the folder, or the definition is wrong.

`--once` prints one reading and exits: since-start figures only, or with `--window 10` two readings ten seconds apart
and the figures between them. On a pipe, or with `--format json`, each reading is one `metrics-snapshot` record, for a
script or an agent ([records](../agent/records.md#the-metrics-snapshot)); its exit status is 1 when nothing answers or
there is drift, so `fortis metrics --once --url https://shop.example.com` in the shop's folder checks a deployed
service against the source it should be running.

## Readiness checks the database

`/health` reports liveness. `/ready` answers 200 only while every readiness check succeeds, otherwise 503
(Platform 2.3). Each `Database` field directly in the state generates a `reachable()` check, in field order,
before explicit `readiness:` checks. The shop's `Store.database` supplies this check without a hand-written
method. A database nested elsewhere, or another critical dependency, still needs a state method listed in
`readiness:`. On PostgreSQL (v1.1) the check borrows a pooled connection and answers within five seconds; the URL comes
from a `Secret[String]` configuration field, `APP__DATABASE_URL` in the environment, and never appears in a record,
a trace or a metric ([Use PostgreSQL](data.md#use-postgresql)). `fortisc elaborate` shows the generated checks. Shutdown makes readiness false.

## Bound a request

The shop's sign-in POST uses `limits: { bodyBytes: 65536, timeout: 5s, rate: { requests: 5, per: 1min } }`
(Platform 4.1). All route properties are constants. `run(limits:)` and `start(limits:)` take a server-wide
`HttpLimits`; the smaller body and time ceilings apply, and both rate buckets must permit the request.
`Config.load` does not yet load durations or lists directly. Construct these settings in startup code, or
choose between constant settings using ordinary configured booleans or integers (Platform 10.1).

This complete example observes a route method directly, and tests a server-wide ceiling below the route's.
Its small response needs no database; the full shop's tests also check automatic database readiness and
its histogram (LR 11.8, LR 13, Platform 4.1).

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { HttpLimits, PublicApi, Rate, get, operations }

observation Visit {
  accepted: Bool
}
export class State {
  @observe(Visit)
  @get("/visit", limits: { timeout: 5s, rate: { requests: 5, per: 1min } })
  export PublicApi func visit(self) Int {
    capture accepted = true
    record Visit(accepted: true)
    return 1
  }
}
application Service {
  state: State
  routes: [State.visit, operations]
  metrics: [Visit]
}
test "the server can lower a route ceiling" (network: Network) {
  let server = Service.start(network, state: State(), limits: HttpLimits(timeout: 2s, rate: Rate(requests: 1, per: 1min)))
  let client = server.client()
  expect client.get("/visit").status == 200
  let refused = client.get("/visit")
  expect refused.status == 429
  expect refused.header("Retry-After") != null
  expect client.get("/health").status == 200
  expect client.get("/ready").status == 200
  expect client.get("/metrics").body.contains("visit_total{accepted=\"true\"} 1")
}
```

`bodyBytes` bounds the body before binding, with 413 `http.too_large`. The host's independent 1 MiB framing
limit still applies. A positive `timeout` starts at route matching, including authentication and body reading.
At the deadline the client gets 503 `http.timeout`, as an HTML error page for a page route or a problem for a
JSON route. The handler continues; its result is discarded. Later database operations, and an operation in
progress at the deadline, fail `data.busy`; an uncommitted transaction rolls back. An outgoing client call gets
at most the remaining time and fails `http.timeout` when it expires. This bounds the response, not computation
or side effects outside those adapters. The access record says `timeout: true`; a warning records how late
the handler finished, only if it started. A request that expired before its handler started writes no
lateness warning. The server span ends at the response, while late work retains its parent context.
With neither timeout there is no route deadline (Platform 4.1, 4.2).

A rate is a continuously refilled token bucket, initially full. Five per minute permits a burst of five and
refills one token every twelve seconds. A sixth immediate sign-in gets 429 `http.rate_limited` and
`Retry-After` in whole seconds rounded up. Without `auth:`, the key is the client address, IPv6 grouped by
/64; an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) is its IPv4 address. With `auth:`, it is the complete authenticated caller value, canonically encoded for data values.
The check follows authentication and authorisation, before CSRF and body reading, so a request refused 401
or 403 spends no token; limit unauthenticated traffic at the proxy until v1.2 (D-1362). Each route keeps at most
10,000 keys, evicting the least recently used; a refusal refreshes recency without spending tokens. Counting
is per process. `/health`, `/ready` and `/metrics` take no server-wide limits. Distributed limits and other
key types are after v1.0 (Platform 4.1).

## Trust only the proxy that connects

`Shop.run` builds `trustedProxies: List.of(copy config.trustedProxy)` from its one configured CIDR string
(Platform 2.3, 8.2). A connection from that range may supply `X-Forwarded-Proto: https` for the effective
scheme and `X-Forwarded-For` for the client address. The host walks the forwarded hops from the
right, joining repeated header lines in order, and skips each hop inside the trusted ranges. The first hop
outside them is the client address; hops further left are never read. An IPv4-mapped IPv6 address counts as
its IPv4 address, for the peer and for each hop. These values feed origin and CSRF checks, rate keys and access records. An HTTPS `Origin` can
therefore pass the same-origin check over the proxy's HTTP connection (D-1260 fixed).

From any other peer, both headers are ignored. If the deciding hop does not parse, the client address
is the peer's, and one `warn` record says so without the header's value. A hop may carry a port (`ip:port` or
`[v6]:port`). An all-trusted chain retains the peer. Repeated or invalid scheme headers retain the connection scheme. Invalid CIDRs fail
startup with `runtime.bad_proxy`. Use the range of the actual connecting proxy, not the public clients' ranges.
`Forwarded` (RFC 7239) is not supported. Cookies remain `Secure` and local redirects retain the browser's
origin. For direct access with no proxy, omit `trustedProxies:` when starting the head.

## Audit a deliberate reveal

`reveal(secret, cap: access)` requires `SecretAccess` and writes an audit record on the diagnostic plane on
every backend: `kind: audit`, `event: secret.reveal`, `secret: Secret(xxxxxxxx)` and `at: <file>:<line>`.
It contains the process-keyed fingerprint and call site, never the value (Platform 8.1; LR 11.6).
The shop has no reason to reveal its password or signing key; the password and session adapters accept secrets
directly. Sampling a trace does not suppress the audit.

Aspects apply to methods in class and enum bodies as they do to functions, with the receiver's declared mode.
The shop's sign-in hook is one use, and `@observe` on
`Store.noteSignIn` another. Hooks can also use `needs`; [LR 11.8](../Fortis_Language_Reference.md#118-aspects)
states the order and ownership rules. Owned inputs across hooks remain restricted (D-1335), and mixin and
`implement` bodies have no application slot yet (D-1337).

The [release notes](../releases/v0.5.0.md) list the scope and moves: SQLite pools and custom histograms to v1.3;
HTTP keep-alive pools and the resolver to v1.2, and v1.1 ships both early ([The client](web-service.md#the-client)); egress `allowHosts` to v1.2 too, and v1.0.1 ships it early ([Reach
only the hosts you name](web-service.md#reach-only-the-hosts-you-name)); container builds to v1.5; uploads to
v1.8, and v1.1 ships them early ([Accept a file](web-apps.md#accept-a-file)); static files to v1.8 too, and v1.1.0 ships them early ([Serve a folder of
files](web-apps.md#serve-a-folder-of-files)); NFC request paths to v0.8, which ships them: each path segment is put in NFC before it is
matched (Platform 4.1). Each database `connect()` still opens a connection; the client keeps its connections from
v1.1 on the VM and natively (Platform 4.6.1). The [known limitations](known-limitations.md) describe the remaining gaps.
