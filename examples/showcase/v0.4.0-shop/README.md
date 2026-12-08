# The v0.4 shop

The [guide](../../../docs/guide/web-apps.md) shows every source file and explains the browser flow. Start from
the repository root after building the compiler:

```sh
bin/fortis check examples/showcase/v0.4.0-shop
bin/fortis test examples/showcase/v0.4.0-shop
compiler/target/release/fortisc test examples/showcase/v0.4.0-shop
compiler/target/release/fortisc native examples/showcase/v0.4.0-shop --tests
```

The tests start the application on loopback and explicitly carry its cookies and hidden CSRF fields. They
inspect redirects with `withMaxRedirects(0)` and check a browser's signup, order, login and sign-out flow.
The separate login-redirect test declares no `next` parameter. Sign-out posts only `_csrf`.

`main` loads `ShopConfig`, including `sessionKey: Secret[String]`. Set `APP__SESSION_KEY` to at least 32 random
UTF-8 bytes and `FORTIS_DEV_ROOT` to this directory to run against `shop.db` and `migrations/`. The schema is
created/checked explicitly and the index migration is applied once. Tests copy that exact migration into their
isolated filesystem. The shop binds HTTP on port 8080 for local test-client work; set `APP__TLS_DIRECTORY`
to an authorised directory containing `server.pem` and `server.key` before using a browser. The entry loads
them with `Tls.load`, because both cookies are Secure.

The tests drive the browser's own flow, with no workarounds. Known limitations D-1260 to D-1262 are documented in
the guide and release notes. Database setup and the cookie authenticator are exported helpers of the entry module,
shared by main and tests. No payment processing is included.
