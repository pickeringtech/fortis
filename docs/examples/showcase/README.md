# Release showcases

Each release keeps a pinned program and its expected standard output. The gate's `showcase` step checks it
with both checkers, runs it and its tests on the interpreter, VM and native backend, and compares the output.
Failures reported by the coffee program go to standard error, separately from the expected standard output.
From v0.3.0 through v0.5.0 the showcase is a service: one package with `project.yaml`, `src/` and `tests/`. The step checks it
with both checkers, runs its tests on every backend, and serves it on every backend with
[service_check.py](../../conformance/tools/service_check.py), which sends it the requests and tokens of its
`checks.json` and reads everything it writes. The v0.3.1 service adds
[data_service_check.py](../../conformance/tools/data_service_check.py) for its concurrent stock, restart, readiness
and externally written bad-row checks, also enforced by the showcase step. The v0.4.0 shop uses the
package test path on every backend; the JSON stock/restart harness does not fit its pages without new machinery.
Its [guide chapter](../../docs/guide/web-apps.md) shows the complete package. The v0.5.0 shop keeps that flow,
adds production policy tests on all three backends, and uses the shared OTLP receiver to check real sign-in
spans and password/session-cookie privacy. [Run in production](../../docs/guide/production.md) explains it.

| Release | Program | What it shows |
|---|---|---|
| v0.1.0 | [Coffee shop](v0.1.0-coffee.ft) | Refinements, newtypes, conversions, interfaces, mixins, contracts, generics, linear values, text, collections, inferred captures and tests. |
| v0.2.0 | [Orders](v0.2.0-orders.ft) | A checked failure set and closed handler, properties over the program's own order type, attached examples, expected failures, contextual text and variants, collection summaries, optional failure and direct refined parsing. |
| v0.3.0 | [Orders service](v0.3.0-orders-service/) | A JSON web service in one package: an `application` head, endpoints that are methods of the shared state, orders behind a `Mutex`, typed configuration with a refined field and secrets, a JWT verifier and an API key with an `auth:` rule per endpoint, a custom metric, request logs, HTTPS when the configuration names a certificate, and tests that start it on loopback. |
| v0.3.1 | [Persistent orders](v0.3.1-persistent-orders/) | The orders service with SQLite stock and order models, a transaction per order, database readiness, restart persistence and concurrent stock checks on all three runners. |
| v0.4.0 | [Shop](v0.4.0-shop/) | Checked HTML, typed product and quantity forms, accounts and orders, cookie sessions, CSRF, scrypt passwords and an applied-once migration, tested over loopback on all three backends. |
| v0.5.0 | [Production shop](v0.5.0-shop/) | The complete v0.4 shop with sign-in rate/timeout limits, a trusted proxy, a method hook and an observed state method, automatic database readiness, histograms and OTLP sign-in/privacy checks on all three backends. |
| v0.6.0 | [Layered orders](v0.6.0-orders/) | Two packages at exact versions, a lockfile, checked hexagonal layers, a pricing dependency in the domain, a SQLite adapter wired in main and a fake-port test. |
| v0.7.0 | [Quotes](v0.7.0-quotes/) | An async handler with two scoped blocking client tasks, a route deadline and an atomic request counter; scripted loopback upstreams and a pinned HTTP transcript on every backend. Natively the two upstream calls overlap on the blocking pool (D-1526). |
| v0.8.0 | [Ledger](v0.8.0-ledger/) | Postings in `Decimal` with checked operators, accounts filed under one NFC, upper-case spelling, a variant map of signs, balances in an `OrderedMap`, and a three-year projection with `pow` in a `FixedList`; pinned output on every backend. |
| v0.9.0 | [Checkout](v0.9.0-checkout/) | A package with a spec, a feature and `implements` and `verifies` lines, beside its version before one change: the change reviewed by its guarantees with `fortis review`, the feature traced with `fortis trace`, and every output the guide shows pinned and compared by its `check.py`. |

The v0.9 checkout pins its output in `checkout.stdout` and the review, trace and views the guide shows in
`transcript.txt`; its `check.py` runs each command and compares.

The v0.7 quotes application pins its HTTP response transcript in `quotes.stdout`; its harness runs only
loopback upstreams; natively it also requires the two calls to overlap (D-1526).

The v0.8 ledger pins its standard output in `ledger.stdout`; its `check.py` runs its `main` on one backend and
compares the two.

The v0.6 console application pins its stdout and architecture view. The step runs it and both packages' tests
on all three backends, with an isolated database and locally refreshed toolchain pins.

Read the [step-by-step walkthrough](../../docs/guide/worked-example.md), or run from the repository root:

```sh
bin/fortis check examples/showcase/v0.1.0-coffee.ft
bin/fortis run examples/showcase/v0.1.0-coffee.ft
bin/fortis test examples/showcase/v0.1.0-coffee.ft
compiler/target/release/fortisc vm --stdout examples/showcase/v0.1.0-coffee.ft
bin/fortis build examples/showcase/v0.1.0-coffee.ft --out build/coffee
build/coffee
```

The guide's [Build a web service](../../docs/guide/web-service.md) shows the service's files whole and explains
each part. The service reads its keys from the environment. To serve it on port 8080, give it the public key in `checks.json`
and an API key of your own, and send it an order:

```sh
export APP__JWT_KEY="$(python3 -c 'import json; print(json.load(open("examples/showcase/v0.3.0-orders-service/checks.json"))["jwtKey"])')"
export APP__API_KEY=change-me
bin/fortis run examples/showcase/v0.3.0-orders-service &
curl -s -H "X-Api-Key: $APP__API_KEY" -H 'Content-Type: application/json' -d '{"item":"tea","quantity":2}' localhost:8080/orders
bin/fortis test examples/showcase/v0.3.0-orders-service
python3 -I conformance/tools/service_check.py
```
