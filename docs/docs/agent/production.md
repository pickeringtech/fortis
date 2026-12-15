# Production, by rule

<!-- covers: LR 11.6, LR 11.8, LR 13, LR 14, LR 16 -->
*Agent mode. Human mode: [Run in production](../guide/production.md). Source of truth: LR 11.8 and LR 13;
[Platform Specification](../Fortis_Platform_Specification.md) 2.3, 4.1, 4.2, 6.6, 8 and 10.1.
Static codes: [codes.md](codes.md). Runtime records: [records.md](records.md).*

Reference package: [v0.5.0-shop](../../examples/showcase/v0.5.0-shop/). Its package tests run on interpreter,
VM and native; `conformance/tools/showcase_check.py` also checks sign-in trace export with the shared loopback
OTLP receiver. Keep its v0.4 accounts, forms, sessions, CSRF, passwords, orders and migrations.

## Containers

| Rule | Source |
|---|---|
| Images per release, Alpine, x86-64 from v1.0.1 and ARM64 from v1.1.0 under one tag, no `latest`: `ghcr.io/pickeringtech/fortis:1.1.0` (build stage: `fortis test /app && fortis build /app --out /server`; a static executable) and `ghcr.io/pickeringtech/fortis-runtime:1.1.0` (final stage: `COPY --from=build /server /server`, `CMD ["/server"]`). | Platform 10.1 |
| Pass `run` an `address:` of `"0.0.0.0"` from configuration: the default is loopback, unreachable from outside the container. | Platform 2.3 |
| `FileSystem` reaches `/data` only: mount a volume. User 10001, `FORTIS_STAGE=production`, no `.env`. Secrets at start, never `ENV`. | Platform 10.1 |
| `docker stop` waits 10 s: set `-t` above `shutdownDeadline` (default 30 s). Whole example: `docker/example`. | Platform 2.3 |

## Tracing and metrics

| Rule | Source |
|---|---|
| Tracing is off without an endpoint or with `OTEL_SDK_DISABLED=true`. The host reads OTEL settings, not Config.load. | Platform 6.6, 10.1 |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` is exact; otherwise append `/v1/traces` to `OTEL_EXPORTER_OTLP_ENDPOINT`. Only unset protocol or `http/json`; traces-specific protocol and headers override general settings. Header values are secrets. HTTPS verifies certificates. | Platform 6.6 |
| `OTEL_EXPORTER_OTLP_TIMEOUT`: ASCII decimal milliseconds, default 10000, at least 1 ns and below 2^63 ns; optional sign/exponent, no whitespace, truncate fractional ns. `OTEL_SERVICE_NAME` defaults to the head. Other OTEL variables are ignored. | Platform 6.6 |
| Samplers: always_on, always_off, traceidratio, parentbased_always_on (default), parentbased_always_off, parentbased_traceidratio. `OTEL_TRACES_SAMPLER_ARG` is 0..1, default 1, with the same decimal syntax. Sampling does not remove audit or metric accounting. | Platform 6.6 |
| SERVER: method and route template, response status, scheme, protocol version; 5xx ERROR and error.type. INTERNAL: qualified observed function/method, fortis.schema and policy-transformed fields only. CLIENT: database operation/table/system or outgoing method/server/port/scheme/status. | Platform 6.6 |
| Never export SQL text/parameters, URL path/query, headers, cookies, incoming client address or secrets. No observation fields without a policy. `FORTIS_TELEMETRY` controls captured fields; spans carry only a policy's permitted fields after its transforms, and permit-all applies to the record stream only. | LR 13; Platform 6.1, 6.6 |
| Valid version-00 traceparent continues a trace; malformed input starts a root. Join repeated tracestate fields; keep at most 32 members; drop the whole value if over 512 chars, a key repeats or a member is malformed (parent still accepted). Carry accepted tracestate; never baggage. Outgoing exchanges inject their own span context. Request access/Logger records gain trace; disabled tracing adds no key/header. | Platform 6.6 |
| Queue 2048, batch 512, five-second flush or full batch, one attempt; network I/O is off the request path. Overflow, failed batches, collector-rejected spans (partialSuccess.rejectedSpans, bounded by the batch) and final unflushed spans count as dropped. Shutdown flush stays within shutdownDeadline. | Platform 6.6 |
| Observation frames have integer start/duration ns, Unix/monotonic respectively; duration includes suspension and cleanup; not_started has zero for both. | LR 13 |
| `operations` exposes health, ready and metrics. Four HTTP families, then listed schema counters, database histogram, client histogram, dropped-span counter when tracing is on. Histograms appear only after use. | Platform 2.3, 6.6 |
| `db_client_operation_duration_seconds{system, operation, collection}`, `http_client_request_duration_seconds{method, server_address, status}` and `mail_send_duration_seconds{server_address, outcome}` (outcome `sent`, `rejected`, `deferred` or `failed`; a message refused by its checks is not counted) use buckets .001, .005, .01, .05, .1, .5, 1, 5, 10, +Inf, sum/count. Status is response status or error; server_address keeps 64 destinations, then other. | Platform 6.6 |
| `http_client_open_connections{server_address, state}` (gauge; `state` is `active` or `idle`) and `http_client_connections_opened_total{server_address}` (counter) follow the client histogram, once they have a series; opened over the histogram's count is the share of requests that opened a connection. The interpreter keeps none: `active` 1 during a call, `idle` 0, one opened per call. | Platform 4.6.1, 6.6 |
| Schema labels: Bool, payload-free enum, integer with at most 64 values; never optional or unbounded. `record` counts; `@observe` alone does not increment a schema counter. Templates, never incoming paths, label HTTP metrics. | LR 13; Platform 2.3, 6.6 |
| Every served scrape ends with `service_ready` (1 when serving and every readiness check passes, evaluated as `/ready` evaluates them, else 0) and `process_start_time_seconds` (Unix seconds, to the millisecond), no labels. | Platform 6.6 |
| The trace resource: `service.name`, `service.version` (the package's `version:`; none for a single file), `service.instance.id`, `telemetry.sdk.name` `fortis`, `telemetry.sdk.version` (the toolchain's). | Platform 6.6 |
| `fortis metrics --definitions [DIR\|FILE.ft]` derives the telemetry definition from the checked program without running it: text on a terminal, one `fortis.telemetry/v1` JSON document on a pipe or with `--format json` (`reference/schemas/telemetry.schema.json`). A program that does not check gets its records and exit 1. Build dashboards and alerts from it; never guess a family, label or value. | Platform 6.8; PROG-PRD-66 |
| In the definition, `values` with `exact: true` lists every value a label can take; `exact: false` is a superset; `open` gives a `bound`, `overflow`, `pattern` or `known` values. The gate holds every example service to its definition on all three backends (PLAT-06-13). | Platform 6.8 |
| `fortis metrics DIR --out FOLDER` writes `<stem>.telemetry.json`, `<stem>.dashboard.json` (Grafana, `schemaVersion` 39), `prometheus.yml`, `<stem>.rules.yml`, `<stem>.rules.test.yml` (promtool) and `collector.yml` (stem: the head's name in snake case); `--grafana`, `--prometheus` or `--collector` writes one kind on standard output. Same bytes for the same definition; `--out` overwrites only files with the generated header, exit 2 otherwise. No `/metrics`: E-TEL-013. | Platform 6.8; PLAT-06-15 |
| `fortis metrics DIR --check PATH... [--foreign REGEX]` checks dashboards, rules files, Prometheus configurations (with their `rule_files`) and promtool files against the definition: E-TEL-008 metric, E-TEL-009 label, E-TEL-010 value, E-TEL-011 unreadable, E-TEL-012 a stale generated file. `up`, `scrape_*`, `ALERTS` and recording rules' names pass; `job`, `instance` take any value; `!=`, `!~` are not checked; Loki and Tempo targets are counted, not read. Exit 1 with a record. | Platform 6.8; PLAT-06-14 |
| `fortis metrics [DIR]` watches the running service: each route's requests, 5xx share, p50 and p95 now (last 10 s) and since start, readiness (`service_ready`), database, outgoing HTTP, outgoing mail (`ref`: the share each mail server refused, `rejected` or `deferred`), counted events, and drift (series the definition does not list). Port and address as `fortis run` sets them, from the source or `Config.load`'s layers (that key only), else `--url`. `--once` reads once (`--window S`: twice, S apart); on a pipe or with `--format json`, one `metrics-snapshot` record per reading; exit 1 when nothing answers or there is drift: then the running service is not the folder's source, so say so rather than build on it. | Platform 6.8; PROG-PRD-67 |
| The view's figures: rates are differences of two readings of one process over the measured time, never extrapolated; a new `process_start_time_seconds` is a restart and the figures start again; p50/p95 are Prometheus's bucket estimate; decimals are exact, rounded half to even. Its own reads count on `/metrics` and each runs the readiness checks (`REACHABLE`). | Platform 6.8 |

## Request policy

| Rule | Source |
|---|---|
| State's direct Database fields generate reachable() checks in field order, before explicit readiness methods. Nested databases and other dependencies need explicit checks. Ready is 503 on any failure and during shutdown, otherwise 200; health is liveness. | Platform 2.3 |
| Route metadata: `limits: { bodyBytes: 65536, timeout: 5s, rate: { requests: 5, per: 1min } }`. All entries constant. `HttpLimits` defaults: bodyBytes 8388608, timeout/rate null. Rate requests is Int<1..1000000>, per is positive Duration. | Platform 4.1 |
| `run/start(limits:)` lowers ceilings: minimum body/time, both rate buckets. No timeout means no route deadline. Independent host framing still caps bodies at 1 MiB. Operational routes take no server-wide limits. | Platform 2.3, 4.1 |
| Route deadline starts at matching, counts authentication and body reading, returns 503 http.timeout. Handler continues, result discarded; later/in-progress database operation fails data.busy, transaction rolls back; client call gets only time left and fails http.timeout. | Platform 4.1, 4.2 |
| Access record: 503, timeout true; warn gives handler lateness only if the handler started; a request that expired before it started has no lateness warn. SERVER span ends when response is chosen; late work retains context. CPU work and arbitrary side effects are not cancelled. | Platform 4.1 |
| Rate key: full authenticated caller value on auth routes, canonical text for data values; otherwise address, IPv6 /64, an IPv4-mapped address as its IPv4 address. Check after auth/authz, before CSRF/body; 401/403 spend no token (D-1362: limit unauthenticated traffic at the proxy). Full token bucket refills requests/per continuously. | Platform 4.1 |
| 429 http.rate_limited plus Retry-After rounded up to seconds. Both buckets checked atomically; refusal spends neither and refreshes recency. Per-route 10,000-key LRU, per process. | Platform 4.1, 4.2 |
| trustedProxies is a list of IPv4/IPv6 CIDRs, default empty. From a trusted peer only: walk X-Forwarded-For hops from the right (repeated lines joined in order), skipping trusted ones; the first untrusted hop is the client, and hops further left are never read; IPv4-mapped IPv6 is its IPv4 address; single valid X-Forwarded-Proto http/https. Other peers' headers ignored. | Platform 2.3, 8.2 |
| An unparseable deciding hop retains the peer with one value-free warn record; ip:port and [v6]:port hops parse; all-trusted chain retains peer; repeated/invalid scheme retains connection scheme. Effective address/scheme feed origin, CSRF, rate key and access records. Secure cookies stay Secure; local redirects retain browser origin. Forwarded is unsupported. | Platform 2.3, 8.2 |
| Config.load accepts neither durations nor lists yet. Construct limits in startup code and proxy lists from configured strings. Keep the persistent FORTIS_DEV_ROOT private, supply the session key through environment, and use production stage without .env. | Platform 10.1 |

## Methods, secrets and corrections

User aspect hooks apply to class/enum methods, with `self`'s declared mode and ordinary ownership checks.
`@observe` applies to a method directly, on every backend. Hooks resolve other names in their declaring module. Mixin/implement applications remain
unavailable (D-1337); ownership consumption across hooks remains restricted (D-1335). See
[LR 11.8](../Fortis_Language_Reference.md#118-aspects).

`reveal(secret, cap:)` needs SecretAccess and emits `{kind: audit, event: secret.reveal, secret: <fingerprint>,
at: <file>:<line>}` on the diagnostic plane, never the value. Form fields may be
`Secret[String<scalars: a..b>]`; binding checks the refinement without quoting the password (Platform 8.1, 4.2).

| Code | Trigger | Correction |
|---|---|---|
| runtime.bad_telemetry | Invalid recognised OTEL setting, including a protocol other than http/json. | Supply an HTTP(S) endpoint, supported protocol, valid headers, positive timeout and valid sampler/ratio; never echo the rejected values. |
| runtime.bad_proxy | A trustedProxies entry is not an IPv4/IPv6 CIDR with numeric prefix. | Supply the connecting proxy's actual CIDR, or omit the list for direct access. |
| E-HTTP-005 (Platform 4.1) | Non-positive constant route timeout or rate per. | Use a positive duration. |
| runtime.bad_limits | Non-positive runtime server timeout or rate per. | Validate/construct positive startup settings before run/start. |
| http.timeout | Route deadline (503), client deadline, or the host's independent head/body timeout (408). | Bound handler work, inspect the access/late-handler records and choose a positive deadline that fits the operation; do not assume the handler was cancelled. |
| http.rate_limited | No token in either effective bucket (429). | Honour Retry-After; review identity/address and trusted-proxy settings before changing the rate. |
| http.too_large | Effective body limit or host framing limit exceeded (413). | Send a smaller body or lower application payload size; a larger route limit cannot raise the host bound. |
| data.busy | Database contention or request deadline reached. | Finish database work within the request budget; propagate failure and let transaction cleanup roll back. |
| E-TYP-150 (LR 11.8) | Bad aspect arguments/needs, self without a receiver, consuming target inputs across hooks, owned linear inputs, or after/on-failure hooks with owned inputs. | Match the declared signature/mode; put unsupported consuming shapes in an explicit wrapper. Do not weaken ownership. |
| E-APP-004 (Platform 2.3; LR 13) | Unbounded/optional schema label or colliding counter/label names. | Use finite labels and distinct names outside reserved http_ and telemetry_spans_dropped_total. |

Both checkers reject a zero route deadline (Platform 4.1):

```fortis
// reject: E-HTTP-005
import fortis.http.server { PublicApi, get }
@get("/ping", limits: { timeout: 0s }) // reject: E-HTTP-005
export PublicApi func ping() Int => 1
```

A positive ceiling checks and serves on every backend (LR 14; Platform 4.1):

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get }
@get("/ping", limits: { timeout: 1s })
export PublicApi func ping() Int => 1
export class State {}
application Ping {
  state: State
  routes: [ping]
}
test "a bounded route answers" (network: Network) {
  let server = Ping.start(network, state: State())
  expect server.client().get("/ping").text() == "1"
}
```

## Remaining scope

The shipped subset follows LR 11.8 and Platform 4.1, 6.6 and 10.1.

[Known limitations](known-limitations.md): D-1315 (default resource name), D-1335 and D-1337 (method aspects). A
request timeout or period must be positive.

Moves: SQLite pools/custom histograms v1.3; HTTP keep-alive pools and resolver v1.2, shipped in v1.1 (Platform 2.2, 4.6.1, X-1420); egress `allowHosts` shipped in v1.0.1;
container builds v1.5; uploads v1.8, shipped in v1.1 (`Upload` form fields, Platform 4.2, X-1408); static files shipped in v1.1.0 (`files:`, Platform 4.2); NFC request paths v0.8 (shipped: each segment in NFC before matching, Platform 4.1, X-1169). After v1.0: OTLP metrics/logs,
protobuf/gRPC, resource attributes, events/links/retries, distributed rates and other rate keys.
