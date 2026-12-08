# Quotes: scoped requests and a deadline

The v0.7 example launches two blocking client calls before awaiting either, returns both upstream quotes as a
JSON object, and counts each attempt with an `AtomicInt`. `GET /quotes/fast` requests `/fast` from each configured
upstream. `GET /quotes/slow` uses `/slow`; the scripted south service waits past the route's two-second deadline.
The result is a 503 problem with code `http.timeout`. `GET /requests` reads the counter without incrementing it.

The client and database APIs remain synchronous (X-1117). Each closure captures a copied client and owned URL,
returns an `Outcome[Response]`, and checks cancellation directly in its body with `checkpoint()`. The handler
consumes each result with `await task or fail`; the scope owns cancellation and joining. There is no transaction
in this example; the request-policy harness tests rollback separately.

**Overlap (D-1526, fixed for native code in v1.0):** natively the two blocking tasks run on the blocking pool's OS
threads, so the two calls overlap; the interpreter and the VM run them one after another, by design (LR 12.5). The
native harness run requires the overlap: its two upstreams must both receive a request before either returns a
quote (X-1132). The responses and the transcript are the same on every backend.

From the repository root:

```sh
bin/fortis check examples/showcase/v0.7.0-quotes
compiler/target/release/fortisc check examples/showcase/v0.7.0-quotes
bin/fortis test examples/showcase/v0.7.0-quotes
compiler/target/release/fortisc test examples/showcase/v0.7.0-quotes
compiler/target/release/fortisc native examples/showcase/v0.7.0-quotes --tests
timeout 25m python3 -I examples/showcase/v0.7.0-quotes/check.py --backend interpreter
timeout 25m python3 -I examples/showcase/v0.7.0-quotes/check.py --backend vm
timeout 25m python3 -I examples/showcase/v0.7.0-quotes/check.py --backend native
```

`check.py` starts two scripted loopback upstreams in a process under `timeout`, serves the real application,
compares all three requests and their counts with `quotes.stdout`, and stops its processes by PID. It checks a
successful request after the timeout too. Logs are under `build/showcase/quotes/`. The gate's showcase step runs
both checkers, the package test and this harness on all three backends. No outside service is contacted.

To hold the interpreter or the VM to the overlap too, add `--require-overlap`; they fail it, since they run the
calls one after another. For manual serving,
provide `APP__NORTH` and `APP__SOUTH` as upstream base URLs, and optionally `APP__PORT` (default 8080), then use
`bin/fortis run examples/showcase/v0.7.0-quotes` under a process deadline of your choice. The supplied defaults
are loopback ports 8081 and 8082; the example does not start upstreams when run manually.
