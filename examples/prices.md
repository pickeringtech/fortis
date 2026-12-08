# Ask three suppliers at once

Three HTTP calls that block, side by side in native code. Each answer is checked before it counts as a price.

`quotes.ft`, from `examples/showcase/v1.0.0-prices/prices/src/quotes.ft`:

```fortis
import fortis.http.client { Client, Response }

export class Quote {
  export supplier: String
  export pence: Int<0..1_000_000>
}

export error Unavailable {
  code: "prices.unavailable"
}

export error NoQuotes {
  code: "prices.no_quotes"
}

export pure try func quoteOf(supplier: String, response: Response) Quote {
  if response.status != 200 {
    fail Unavailable()
  }
  let pence = response.body as Int<0..1_000_000> or fail
  return Quote(supplier: copy supplier, pence)
}

export pure try func cheapest(quotes: ListView[Quote]) Quote {
  let first = quotes.get(0) ?? fail NoQuotes()
  let mut supplier = copy first.supplier
  let mut pence: Int<0..1_000_000> = first.pence
  for q in quotes {
    if q.pence < pence {
      supplier = copy q.supplier
      pence = q.pence
    }
  }
  return Quote(supplier: move supplier, pence)
}

export async try func gather(client: Client, north: String, south: String, east: String) List[Quote] {
  scope calls {
    let a = calls.launchBlocking(fn once[copy client, copy north]() Outcome[Response] {
      return client.get(north)
    })
    let b = calls.launchBlocking(fn once[copy client, copy south]() Outcome[Response] {
      return client.get(south)
    })
    let c = calls.launchBlocking(fn once[copy client, copy east]() Outcome[Response] {
      return client.get(east)
    })
    let ra = await a or fail
    let rb = await b or fail
    let rc = await c or fail
    let mut quotes: List[Quote] = List.of()
    quotes.push(quoteOf("north", ra) or fail)
    quotes.push(quoteOf("south", rb) or fail)
    quotes.push(quoteOf("east", rc) or fail)
    return quotes
  }
}
```

`main.ft`, from `examples/showcase/v1.0.0-prices/prices/src/main.ft`:

```fortis
import fortis.host { Network, Console }
import fortis.http.client { Client }
import showcase.prices.quotes { cheapest, gather }

async try func main(network: Network, console: Console, args: List[String]) {
  let path = args.get(0) ?? "/price"
  let north = args.get(1) ?? "http://127.0.0.1:8081"
  let south = args.get(2) ?? "http://127.0.0.1:8082"
  let east = args.get(3) ?? "http://127.0.0.1:8083"
  let client = Client.create(network)
  let quotes = await gather(client, "${north}${path}", "${south}${path}", "${east}${path}") or fail
  for q in quotes {
    console.print("${q.supplier}: ${q.pence} pence")
  }
  let best = cheapest(quotes) or fail
  console.print("cheapest: ${best.supplier} at ${best.pence} pence")
}
```

Expected output:

```
north: 17 pence
south: 19 pence
east: 15 pence
cheapest: east at 15 pence
```

Review notes:

1. **Three calls, side by side**: `launchBlocking` runs each call on a thread of its own in native code. The interpreter and the VM run them in turn, with the same result. (lines 39–47)
2. **A closure lists what it takes**: `fn once[copy client, copy north]` runs once, with copies of its own. (lines 39, 42, 45)
3. **One failure ends the rest**: `await a or fail` leaves the scope, which cancels the others and waits for them. (lines 48–50)
4. **An answer becomes a price**: The body has to be a number from 0 to 1,000,000. Anything else is a failure. (lines 16–22)
5. **No quotes is a failure too**: `?? fail NoQuotes()` answers for an empty list on the line that reads it. (line 25)
6. **The network is handed in**: `main` is given `Network` and makes a client from it. Code with neither cannot send a request. (main.ft, lines 5, 10)

The chapter that teaches it: [Cleanup, async and concurrency](/docs/guide/12-async.md#three-ways-to-launch).
