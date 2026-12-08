# Only the hosts you name

Code reaches the network only through a `Network` that it is handed. Hand it one that reaches your payment provider and nothing else, and a reviewer sees in one line where its data can go.

`payments.ft`, from `docs/guide/web-service.md#7`:

```fortis
import fortis.host { Console, Network }
import fortis.http.client { Client }

recovers func asked(client: Client, target: StringView) String {
  let answer = client.get(target) catch e {
    return "${e.code}"
  }
  return "${answer.status}"
}

try recovers func main(network: Network, console: Console) {
  let payments = network.allowHosts(List.of("api.example.com")) or fail
  let client = Client.create(payments)          // reaches api.example.com and nothing else
  console.print(asked(client, "https://example.com/"))
  console.print(asked(client, "https://v1.api.example.com/"))
}

test "the payments client reaches no other host" (network: Network) {
  let payments = network.allowHosts(List.of("api.example.com"))
  let client = Client.create(payments).withTimeout(Duration.seconds(5))
  expect asked(client, "https://example.com/") == "network.not_allowed"
  expect asked(client, "https://api.example.com/") == "network.unreachable"         // listed, but a test reaches loopback only
  expect network.allowHosts(List.of("https://api.example.com")) fails               // a URL is no host
}
```

Expected output:

```
network.not_allowed
network.not_allowed
```

Review notes:

1. **One line to review**: `payments` reaches `api.example.com` and nothing else. (line 12)
2. **The client keeps the limit**: Whoever is given this client cannot widen it. Nothing gives the full `Network` back. (line 13)
3. **Refused before anything is sent**: The host is not on the list, so it is not even looked up. A subdomain is another host. (lines 14–15)
4. **A test can prove it**: The test asks for another host and expects the refusal. (lines 18–21)
5. **A mistake in the list is a failure**: A URL is not a host. The call fails, so a wrong entry is never ignored. (line 23)

The chapter that teaches it: [Build a web service](/docs/guide/web-service.md#reach-only-the-hosts-you-name).
