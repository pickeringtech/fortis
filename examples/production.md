# Limits and metrics on the route

How long a request may take, and how often one may come, are part of the route. The test shows the second request being refused.

`visits.ft`, from `docs/guide/production.md#1`:

```fortis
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

`fortis test visits.ft` runs its tests, and they pass.

Review notes:

1. **Limits beside the path**: Five seconds for a request, and five requests a minute. (line 9)
2. **What is counted**: `observation` declares the fields, and `metrics:` turns them into a counter. (lines 4–6, 19)
3. **Watching changes nothing**: `capture` and `record` write to the records. They never feed a value back into the program. (lines 11–12)
4. **The stricter limit holds**: This server allows one request a minute, below the route's five. (line 22)
5. **Refused, and told when**: The second visit gets 429 and a `Retry-After` header. (lines 25–27)
6. **Ready to run**: `operations` adds `/health`, `/ready` and `/metrics`, where the counter is. (lines 18, 28–30)

The chapter that teaches it: [Run in production](/docs/guide/production.md#bound-a-request).
