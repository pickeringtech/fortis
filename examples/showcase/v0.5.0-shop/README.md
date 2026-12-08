# The v0.5 shop

The [production guide](../../../docs/guide/production.md) explains deployment. This copy keeps everything
[v0.4's shop](../v0.4.0-shop/) shows: accounts, orders, checked HTML/forms, cookie sessions, CSRF, password
hashes, login redirects, session rotation and numbered migrations. No payment processing is included.

From the repository root after building the compiler:

```sh
bin/fortis check examples/showcase/v0.5.0-shop
bin/fortis test examples/showcase/v0.5.0-shop
compiler/target/release/fortisc test examples/showcase/v0.5.0-shop
compiler/target/release/fortisc native examples/showcase/v0.5.0-shop --tests
bin/fortis build examples/showcase/v0.5.0-shop --out build/shop
```

The sign-in POST has a 64 KiB body ceiling, a five-second timeout and a per-client token bucket of five requests
per minute, refilling continuously. Its `@trackSignIn` method hook calls `Store.noteSignIn`, an `@observe`d method that captures and records
`SignInAttempt`: `valid` means the form decoded, not that the password matched. `metrics: [SignInAttempt]`
counts its explicit records. `operations` exposes `/health`, `/ready` and `/metrics`; `Store.database` automatically supplies the
readiness check. Database work also supplies the database duration histogram.

For deployment behind a TLS-terminating proxy on this machine, `main` passes
`trustedProxies: List.of(copy config.trustedProxy)`. `APP__TRUSTED_PROXY` defaults to `127.0.0.1/32`; change it
to the connecting proxy's CIDR. Only a peer in that range may supply the effective scheme/client address.
Keep this listener on loopback. For direct HTTPS, set `APP__TLS_DIRECTORY` to an authorised directory with
`server.pem` and `server.key`; for direct access without a proxy, omit `trustedProxies:` in the run call.
Both cookies stay Secure. Local redirects retain the browser's origin.

Set `APP__SESSION_KEY` to at least 32 random UTF-8 bytes, `FORTIS_STAGE=production`, and `FORTIS_DEV_ROOT` to
an existing private directory with a copy of `migrations/`. The database defaults to `shop.db` in that root;
`APP__DATABASE_PATH` and `APP__PORT` override the file and port. Production refuses `.env` files. Keep the
persistent root private as the [known limitations](../../../docs/guide/known-limitations.md) describe.

The six tests start the shop on loopback, explicitly carry cookies and CSRF tokens, and inspect redirects with
`withMaxRedirects(0)`. The original three tests are retained. Added checks cover the sixth sign-in's 429 and
Retry-After, ignored untrusted forwarded addresses, HTTPS Origin through trusted and untrusted peers,
readiness 200 and the method hook's counter and database histogram. Fast invalid forms exercise the burst
without spending time hashing passwords; the original tests still check real password matching and rotation.

`conformance/tools/showcase_check.py` runs both checkers and every test on all three backends. It also serves
this entry point once per backend under a deadline, reusing `otlp_check.py`'s loopback receiver. After signup,
a successful sign-in must export a SERVER span and a database CLIENT descendant in the same trace. The harness
scans every exported byte for the actual password, original/rotated session cookies, session key and exporter
credential. No external collector is contacted. To export in deployment, set `OTEL_EXPORTER_OTLP_ENDPOINT`
(and optionally `OTEL_SERVICE_NAME=shop`); the [guide](../../../docs/guide/production.md) gives the full rules.
