# Errors: kits

<!-- covers: LR 0 -->
*Human mode. Agent mode: [Diagnostic codes](../agent/codes.md). Source of truth: the
[Platform Specification](../Fortis_Platform_Specification.md), sections 2 to 6.*

A kit is a set of libraries that adds its own checked declarations: an HTTP route, an `application`, a `model`, a
dependency-injection `context`, a telemetry plan. Each kit checks what you wrote in it and reports with codes of its
own. The codes here are for web services (`E-HTTP`, `E-APP`, `E-FORM`), stored data (`E-DATA`), dependency injection
(`E-DI`), telemetry plans and the dashboards and alerts `fortis metrics` checks (`E-TEL`), as Platform 2.3, 3.5,
4.1, 5.1, 6.4 and 6.8 state them. The chapters behind them
are [Build a web service](web-service.md), [Build web apps](web-apps.md), [Keep a service's data](data.md) and
[Run in production](production.md). The other classes are in [the index of codes](errors.md).

## E-HTTP-001: two routes match the same request (Platform 4.1)

Two routes of one group or application have the same method, and there is a path that fits both templates. A `{name}`
segment matches any text that its parameter's type can read, so a `String` segment also matches `7` and `new`. Some
frameworks take whichever route was written first. Fortis has no such order, so it refuses the pair and names both.

```fortis
// reject: E-HTTP-001
import fortis.http.server { PublicApi, Routes, get }

@get("/orders/{id}")
export PublicApi func byId(id: Int<1..>) Int => id

@get("/orders/{name}")
export PublicApi func byName(name: String) String => copy name

const routes: Routes = Routes.of(byId, byName)   // reject: E-HTTP-001
```

Give one of them a path of its own.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get }

@get("/orders/{id}")
export PublicApi func byId(id: Int<1..>) Int => id

@get("/orders/named/{name}")
export PublicApi func byName(name: String) String => copy name

export class State {}

application Orders {
  state: State
  routes: [byId, byName]
}

test "each path has one route" (network: Network) {
  let server = Orders.start(network, state: State())
  expect server.client().get("/orders/7").text() == "7"
  expect server.client().get("/orders/named/tea").text() == "\"tea\""
}
```

Types can keep routes apart as well: `/orders/{id}` with an integer `id` does not match `/orders/new`, and two integer
ranges that do not overlap never conflict. The kit's `operations` group has `/health`, `/ready` and `/metrics`, so a
`GET` route of yours at one of those paths conflicts with it when the application lists both.

*Read more:* [Build a web service](web-service.md#the-service), Platform 4.1. A template that is malformed in itself
is `E-HTTP-003`.

## E-HTTP-002: a request or response type has no wire form (Platform 4.1)

A handler's parameters are read from the request, and its result is written into the response. Each type that crosses
the wire needs a codec, which says how it is encoded and decoded. This one has none, or it holds a field that cannot
have one.

```fortis
// reject: E-HTTP-002
import fortis.http.server { PublicApi, post }

export class NewOrder {
  export item: String
  export count: Int
}

@post("/orders")                  // reject: E-HTTP-002
export PublicApi func place(order: NewOrder) Int => order.count
```

Derive the codec on the class. Nothing is sent or accepted by accident: a class crosses the wire only when its
declaration says that it may.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, post }

export class NewOrder derive Codec {
  export item: String
  export count: Int
}

@post("/orders")
export PublicApi func place(order: NewOrder) Int => order.count

export class State {}

application Orders {
  state: State
  routes: [place]
}

test "the body is decoded into the parameter" (network: Network) {
  let server = Orders.start(network, state: State())
  expect server.client().post("/orders", json: "{\"item\":\"tea\",\"count\":2}").text() == "2"
}
```

A `model` is never a request parameter, nor inside one (a field of a request class, a `List[Item]`), so that a caller
cannot send columns you did not mean to accept: here a request could set `id`, the row's key.

```fortis
// reject: E-HTTP-002
import fortis.http.server { PublicApi, post }

export model Item {
  table: "items"
  key id: Int
  stock: Int
}

@post("/items")                   // reject: E-HTTP-002
export PublicApi func add(item: Item) Int => item.stock
```

Give the request a class of its own fields, and make the model from it. A coercion that the parameter names does
that before the handler runs, and a body naming a field the class does not have, the key included, is refused.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, post }

export model Item {
  table: "items"
  key id: Int
  stock: Int
}

export class NewItem derive Codec {
  export stock: Int<0..1000>
}

export coercion func newItem(n: NewItem) Item => Item(id: 0, stock: n.stock)

@post("/items")
export PublicApi func add(item: Item coerced by newItem) Int => item.stock

export class State {}

application Shop {
  state: State
  routes: [add]
}

test "a request names only its own fields" (network: Network) {
  let server = Shop.start(network, state: State())
  expect server.client().post("/items", json: "{\"stock\":5}").text() == "5"
  expect server.client().post("/items", json: "{\"id\":1,\"stock\":5}").status == 422
}
```

Fortis 1.0 accepted a model there and decoded every column from the request; refusing it is a soundness fix
(LR 4.8, D-2326). An endpoint never takes a capability either (`network: Network`, `clock: Clock`): a capability
enters a program only through `main` (LR 11.6), so keep it, or what `main` makes from it, such as a `Client` from the
`Network`, in the application's state, and reach it through `self` (D-2332). A `Form[T]` gives this code too, when it is not the only body of a `POST`, `PUT` or
`PATCH`, or when a field of `T` has a type a form cannot carry, such as a `Float`. A coerced parameter is read as its
coercion's parameter type, so that type is the one that needs a codec; a coercion over a `StringView`, such as
`Text.lower`, or over the caller cannot coerce a parameter a request supplies (LR 8.5,
[From the wire to the domain](web-service.md#from-the-wire-to-the-domain)).

*Read more:* [Encoding values](06-types.md#encoding-values-the-canonical-codec),
[Pages, forms and accounts](web-apps.md#pages-forms-and-accounts), Platform 4.1, Platform 4.5.

## E-HTTP-003: the route's path template is not valid (Platform 4.1)

A template is a path whose segments are plain text or a `{name}`, and each `{name}` must be a parameter of the
handler. Here the two do not match. The same code covers a template that could never match a request (an empty, `.` or
`..` segment), a name used twice, and a path parameter whose type is not an integer, a `Bool`, an enum without
payloads, a `String` or a newtype of one of these.

```fortis
// reject: E-HTTP-003
import fortis.http.server { PublicApi, get }

@get("/orders/{id}")              // reject: E-HTTP-003
export PublicApi func order(key: Int) Int => key
```

Use one name in both places.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get }

@get("/orders/{id}")
export PublicApi func order(id: Int) Int => id

export class State {}

application Orders {
  state: State
  routes: [order]
}

test "the segment becomes the parameter" (network: Network) {
  let server = Orders.start(network, state: State())
  expect server.client().get("/orders/7").text() == "7"
}
```

*Read more:* [Build a web service](web-service.md#the-service), Platform 4.1. If the name belongs to a value the
server supplies, such as the `RequestContext`, the code is `E-HTTP-004`. Two valid templates that clash are
`E-HTTP-001`.

## E-HTTP-004: the path names a value that only the server supplies (Platform 4.1)

Some handler parameters never come from the request: the `RequestContext`, the caller's identity and the kits' other
types that implement `ServerContext` are made by the server. A template that names one would let whoever writes the URL
choose it.

```fortis
// reject: E-HTTP-004
import fortis.http.server { PublicApi, RequestContext, get }

@get("/trace/{request}")          // reject: E-HTTP-004
export PublicApi func trace(request: RequestContext) String => "ok"
```

Take the name out of the template. The parameter stays, and the server fills it in.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, RequestContext, get }

@get("/trace")
export PublicApi func trace(request: RequestContext) String => "ok"

export class State {}

application Traces {
  state: State
  routes: [trace]
}

test "the server supplies the context" (network: Network) {
  let server = Traces.start(network, state: State())
  expect server.client().get("/trace").status == 200
}
```

*Read more:* [Who may call it](web-service.md#who-may-call-it), Platform 4.1. A template name with no parameter at all
is `E-HTTP-003`.

## E-HTTP-005: a route's limit is not a usable constant (Platform 4.1)

A route's `limits:` are fixed when the program is checked. A `timeout`, or the period of a `rate`, must be longer than
zero, and every value must be a constant that the checker can work out. A timeout of `0s` does not mean "no limit": it
would fail every request before it began.

```fortis
// reject: E-HTTP-005
import fortis.http.server { PublicApi, get }

@get("/ping", limits: { timeout: 0s })   // reject: E-HTTP-005
export PublicApi func ping() Int => 1
```

Write a positive duration. For no timeout, leave the entry out. `fileBytes` bounds the files of an upload form
([Accept a file](web-apps.md#accept-a-file)); on an endpoint that binds none it could never apply, so it is refused
too: remove it.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get }

@get("/ping", limits: { timeout: 1s, rate: { requests: 10, per: 1min } })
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

*Read more:* [Bound a request](production.md#bound-a-request), Platform 4.1, LR 11.8.

## E-HTTP-006: the OpenAPI document cannot describe a route (Platform 4.4)

`fortis openapi` writes every route of the service into its OpenAPI document, or none: what OpenAPI 3.1.1 cannot say is
refused, never left out. OpenAPI counts two paths that differ only in a parameter's name as one path, so `GET
/orders/{id}` beside `DELETE /orders/{orderId}` cannot be written, and the header of an `ApiKeys.header` must be known
before the program runs. Only `fortis openapi` reports the code: `fortis check`, `build`, `run` and `test` accept this
program as they always have.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, delete, get }

export class Book {
  limit: Int

  @get("/orders/{id}")
  export PublicApi func getOrder(self, id: Int<1..>) Int => id

  @delete("/orders/{orderId}")
  export PublicApi func cancel(self, orderId: Int<1..>) Int => orderId
}

application Shop {
  state: Book
  routes: [Book.getOrder, Book.cancel]
}

test "an order's id comes back" (network: Network) {
  let server = Shop.start(network, state: Book(limit: 1))
  expect server.client().get("/orders/7").text() == "7"
}
```

```console
$ fortis openapi shop.ft
shop.ft:11:3: error E-HTTP-006 [PLAT-04-11] (HTTP, violated): OpenAPI cannot describe DELETE /orders/{orderId} beside GET /orders/{id}: their paths differ only in the parameters' names, which OpenAPI 3.1.1 counts as one path; name the parameters as GET /orders/{id} does (`id`) (Platform 4.4)
    endpoint: "Book.cancel"
    route: "DELETE /orders/{orderId}"
    subject: "GET /orders/{id}"
```

Name the parameters alike. Two routes of one method whose parameters' types do not overlap (`{a: Int<1..9>}` beside
`{b: Int<10..20>}`) are one path and one operation to OpenAPI: give one of them a literal segment instead. Write an
`ApiKeys.header` name as a string literal or a `const`.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, delete, get }

export class Book {
  limit: Int

  @get("/orders/{id}")
  export PublicApi func getOrder(self, id: Int<1..>) Int => id

  @delete("/orders/{id}")
  export PublicApi func cancel(self, id: Int<1..>) Int => id
}

application Shop {
  state: Book
  routes: [Book.getOrder, Book.cancel]
}

test "an order's id comes back" (network: Network) {
  let server = Shop.start(network, state: Book(limit: 1))
  expect server.client().get("/orders/7").text() == "7"
}
```

*Read more:* [Publish the API](web-service.md#publish-the-api), Platform 4.4.

## E-APP-001: the `application` block is not well formed (Platform 2.3)

An `application` describes a service with a fixed set of entries. `state:` and `routes:` are required, and `caller:`,
`readiness:`, `metrics:`, `shutdownDeadline:` and `files:` are optional. One is missing, repeated, unknown or has the wrong
form, a list names something twice, or the module already has an application. When you build, run or test the program, the
record may also say why the folder of [`files:`](web-apps.md#serve-a-folder-of-files) cannot be served, and which path
is at fault.

```fortis
// reject: E-APP-001
import fortis.http.server { PublicApi, get }

export class Greeter {
  @get("/hello")
  export PublicApi func hello(self) String => "hello"
}

application Hello {               // reject: E-APP-001
  routes: [Greeter.hello]
}
```

Add what the record names. Here it is the `state:`, the type whose value every request shares.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get }

export class Greeter {
  @get("/hello")
  export PublicApi func hello(self) String => "hello"
}

application Hello {
  state: Greeter
  routes: [Greeter.hello]
}

test "the service answers" (network: Network) {
  let server = Hello.start(network, state: Greeter())
  expect server.client().get("/hello").status == 200
}
```

A service that keeps nothing still names a type: an empty class will do. While the block is malformed, only these
records are reported, so expect others once it is right.

*Read more:* [The service](web-service.md#the-service), Platform 2.3. An entry that is well formed but names the wrong
kind of thing is `E-APP-002`.

## E-APP-002: an `application` entry names the wrong kind of thing (Platform 2.3)

The entry is in the right place, but what it names cannot do that job. The case met most often is a route that takes
`editable self`. Requests run at the same time and share one state, so no request may have the state to itself.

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
  routes: [Tally.hit]             // reject: E-APP-002
}
```

Take a plain `self`, and put what changes inside an atomic or a `Mutex`, which are made to be shared.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, post }

export class Tally {
  hits: AtomicInt

  @post("/hits")
  export PublicApi func hit(self) Int {
    return Int.wrappingAdd(self.hits.fetchAdd(1), 1)
  }
}

application Counter {
  state: Tally
  routes: [Tally.hit]
}

test "every request sees the same counter" (network: Network) {
  let server = Counter.start(network, state: Tally(hits: AtomicInt.create(0)))
  let client = server.client()
  expect client.post("/hits", json: "{}").text() == "1"
  expect client.post("/hits", json: "{}").text() == "2"
}
```

The other causes are a `state:` that is not a class or enum, a `caller:` that does not implement `Identity`, a route
that carries no aspect such as `@get`, and a route whose caller is not the application's `caller:` type.

*Read more:* [The service](web-service.md#the-service),
[Sharing data between tasks](12-async.md#sharing-data-between-tasks), Platform 2.3. A state whose fields cannot be
shared between threads is `E-ASY-003`.

## E-APP-003: a readiness check has the wrong shape (Platform 2.3)

`/ready` tells a load balancer whether to send requests here. It calls each check that `readiness:` lists, on the
application's state, and wants a plain yes or no. So a check is a method of the state's type that takes only `self`
and returns `Bool`. It may be `try`, and a failure counts as not ready.

```fortis
// reject: E-APP-003
import fortis.http.server { PublicApi, get, operations }

export class Shelf {
  count: Int

  @get("/count")
  export PublicApi func total(self) Int => self.count

  export func stocked(self) Int => self.count
}

application Shop {
  state: Shelf
  routes: [Shelf.total, operations]
  readiness: [Shelf.stocked]      // reject: E-APP-003
}
```

Return the answer itself, not a number that someone has to interpret.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get, operations }

export class Shelf {
  count: Int

  @get("/count")
  export PublicApi func total(self) Int => self.count

  export func stocked(self) Bool => self.count > 0
}

application Shop {
  state: Shelf
  routes: [Shelf.total, operations]
  readiness: [Shelf.stocked]
}

test "an empty shelf is not ready" (network: Network) {
  let server = Shop.start(network, state: Shelf(count: 0))
  expect server.client().get("/ready").status == 503
}
```

*Read more:* [Readiness checks the database](production.md#readiness-checks-the-database), Platform 2.3.

## E-APP-004: a counted schema has a label with too many values (Platform 2.3)

`metrics:` lists observation schemas, and `/metrics` counts each one under its fields as labels. Every different set
of label values is a separate series that the process keeps for as long as it runs. So each field must have a small,
known set of values: a `Bool`, an enum without payloads, or an integer refined to at most 64 values, and never an
optional.

```fortis
// reject: E-APP-004
import fortis.http.server { PublicApi, get }

observation Searched {
  term: String<scalars: 1..40>
}

export class Catalogue {
  @get("/search")
  export PublicApi func search(self, term: String<scalars: 1..40>) Int {
    record Searched(term: copy term)
    return 0
  }
}

application Shop {
  state: Catalogue
  routes: [Catalogue.search]
  metrics: [Searched]             // reject: E-APP-004
}
```

Count something with few answers. Whether the search found anything is a good label; what was typed is not.

```fortis
// accept
import fortis.host { Network }
import fortis.http.server { PublicApi, get }

observation Searched {
  found: Bool
}

export class Catalogue {
  @get("/search")
  export PublicApi func search(self, term: String<scalars: 1..40>) Int {
    record Searched(found: term == "tea")
    return 0
  }
}

application Shop {
  state: Catalogue
  routes: [Catalogue.search]
  metrics: [Searched]
}

test "a search is counted" (network: Network) {
  let server = Shop.start(network, state: Catalogue())
  expect server.client().get("/search?term=tea").status == 200
}
```

The code is also given for an entry that is not an observation schema, and for names that would clash in the metrics
output: two schemas or fields spelt alike in snake case, or a counter that begins with `http_`, which belongs to the
host.

*Read more:* [Read the metrics](production.md#read-the-metrics), [Record events](13-observation.md#record-events),
Platform 2.3, LR 13.

## E-APP-005: a queue names no job the application runs (Platform 2.3)

A route or a job enqueues work through a `Queue[T]`, and the host gives it the queue of the one job the head lists
whose payload is `T`. So no two listed jobs may take one payload, every queue a route or listed job takes must name a
listed job's payload, and a route takes no `TaskContext`, which only a run of a job is given.

```fortis
// reject: E-APP-005
import fortis.http.server { PublicApi, get }
import fortis.jobs { job }

export class Receipt derive Codec {
  export order: Int
}

export class Book {
  export orders: Int

  @get("/orders")
  export PublicApi func count(self) Int => self.orders

  @job
  export func sendReceipt(self, receipt: Receipt) {
  }

  @job
  export func fileReceipt(self, receipt: Receipt) {
  }
}

application Shop {
  state: Book
  routes: [Book.count]
  jobs: [Book.sendReceipt, Book.fileReceipt]   // reject: E-APP-005
}
```

Give each job a payload class of its own, so a queue names one job.

```fortis
// accept
import fortis.http.server { PublicApi, get }
import fortis.jobs { job }

export class Receipt derive Codec {
  export order: Int
}

export class Filing derive Codec {
  export order: Int
}

export class Book {
  export orders: Int

  @get("/orders")
  export PublicApi func count(self) Int => self.orders

  @job
  export func sendReceipt(self, receipt: Receipt) {
  }

  @job
  export func fileReceipt(self, filing: Filing) {
  }
}

application Shop {
  state: Book
  routes: [Book.count]
  jobs: [Book.sendReceipt, Book.fileReceipt]
}

test "a job is a method a test may call" {
  let book = Book(orders: 2)
  book.fileReceipt(Filing(order: 1))
  expect book.count() == 2
}
```

*Read more:* [Build a web service](web-service.md), Platform 2.3, 5.5.

## E-JOB-001: a job's or schedule's value is not usable (Platform 5.5)

A schedule names exactly one of `every:` and `cron:`, both in UTC. `every:` is whole seconds, at least one. `cron:` is
five fields, checked when the program is checked: a text that is out of range, restricts both the day of the month and
the day of the week, or never fires is refused, and the record names the field. A retry's `backoff` is at most its
`maxBackoff`, and every duration is a positive constant.

```fortis
// reject: E-JOB-001
import fortis.jobs { schedule }

export class Archive {
  export kept: Int

  @schedule(cron: "0 0 30 2 *")   // reject: E-JOB-001
  export func purge(self) {
  }
}
```

The thirtieth of February never comes. Name a day every month has, or the last run you mean.

```fortis
// accept
import fortis.jobs { schedule }

export class Archive {
  export kept: Int

  @schedule(cron: "0 0 28 2 *")
  export func purge(self) {
  }
}

test "a schedule is a method a test may call" {
  let archive = Archive(kept: 3)
  archive.purge()
  expect archive.kept == 3
}
```

*Read more:* [Build a web service](web-service.md), Platform 5.5.

## E-JOB-002: a job takes or returns the wrong things (Platform 5.5)

A `@job` takes exactly one payload, a class or enum of the program that derives `Codec`, because the queue copies it
as JSON; a `@schedule` takes none. Besides it, a job takes only `self`, one `TaskContext` and the queues it enqueues
into, and returns nothing: no one waits for a run, and no caller or request stands behind it. A job is not a route.

```fortis
// reject: E-JOB-002
import fortis.jobs { job }

export class Receipt {
  export order: Int
}

@job                              // reject: E-JOB-002
func sendReceipt(receipt: Receipt) {
}
```

Derive the codec, so the payload has a wire form.

```fortis
// accept
import fortis.jobs { job }

export class Receipt derive Codec {
  export order: Int
}

@job
func sendReceipt(receipt: Receipt) {
}

test "a job is a function a test may call" {
  let receipt = Receipt(order: 1)
  sendReceipt(copy receipt)
  expect receipt.order == 1
}
```

*Read more:* [Build a web service](web-service.md), Platform 5.5.

## E-FORM-001: a form field must be named by a literal (Platform 4.1)

`Shown[T]` holds a form as the visitor last sent it, ready to show again. Its `text`, `error` and `input` take the
name of a field of `T`, and the checker wants to see that name, in quotes, where the call is written. Otherwise a
misspelt or renamed field would be found only when the page is opened.

```fortis
// reject: E-FORM-001
import fortis.web.forms { Shown }

class Entry {
  name: String
}

func label(shown: Shown[Entry], field: StringView) {
  discard shown.text(field)       // reject: E-FORM-001
}

func main() {
}
```

Write the field's name at the call.

```fortis
// accept
import fortis.web.forms { Shown }

class Entry {
  name: String
}

func label(shown: Shown[Entry]) {
  discard shown.text("name")
}

func main() {
}
```

A literal that names no field of `T` gives the same code. To do the same for several fields, write one call for each.

*Read more:* [Pages, forms and accounts](web-apps.md#pages-forms-and-accounts), Platform 4.1. A form whose class holds
a type that no form can carry is `E-HTTP-002`.

## E-DATA-001: the model's table is missing or badly named (Platform 5.1)

A `model` is a class whose values are rows, and `table:` says which table holds them. It is written once, as a plain
string in quotes. The name starts with a letter or an underscore and goes on with letters, digits and underscores, all
ASCII, and it does not begin with `sqlite_`, which SQLite keeps for itself.

```fortis
// reject: E-DATA-001
export model Item {               // reject: E-DATA-001
  key id: Int
  name: String
}
```

Name the table. The name is never made up from the model's, so renaming the class cannot lose its data.

```fortis
// accept
export model Item {
  table: "items"
  key id: Int
  name: String
}

test "a model is an ordinary value" {
  expect Item(id: 1, name: "tea").name == "tea"
}
```

*Read more:* [From the state to a row](data.md#from-the-state-to-a-row), LR 16, Platform 5.1.

## E-DATA-002: the model's key is missing, repeated or optional (Platform 5.1)

Every model has exactly one `key`, the column that tells one row from another. `find`, `save` and `delete` all use it,
so it must be there on every row and can never be `null`.

```fortis
// reject: E-DATA-002
export model Item {
  table: "items"
  key id: Int?                    // reject: E-DATA-002
  name: String
}
```

Make the key a plain value. With an integer newtype, the database chooses the number when the row is created, which is
often why an optional key was wanted.

```fortis
// accept
export type ItemId = Int<1..>

export model Item {
  table: "items"
  key id: ItemId
  name: String
}

test "a row has an identity" {
  expect Item(id: ItemId(1), name: "tea").id == ItemId(1)
}
```

*Read more:* [The generated operations](data.md#the-generated-operations), LR 16, Platform 5.1. Changing a key after
the value is made is `E-DATA-007`.

## E-DATA-003: the column's type cannot be stored (Platform 5.1)

A column holds one simple value. The types that SQLite can store and give back unchanged are `Int` and the sized
integers, `Float`, `Bool`, `String`, the `PasswordHash` of `fortis.security`, refinements and newtypes of these, an enum
without payloads, and one optional layer around any of them. A list, a map or a class of your own has no single column
to live in.

```fortis
// reject: E-DATA-003
export model Order {
  table: "orders"
  key id: Int
  items: List[String]             // reject: E-DATA-003
}
```

Give the repeated part a table of its own, with a column that says which order each row belongs to.

```fortis
// accept
export model Order {
  table: "orders"
  key id: Int
}

export model OrderLine {
  table: "order_lines"
  key id: Int
  orderId: Int
  item: String
}

test "a line knows its order" {
  let order = Order(id: 7)
  let line = OrderLine(id: 1, orderId: order.id, item: "tea")
  expect line.orderId == 7
}
```

*Read more:* [From the state to a row](data.md#from-the-state-to-a-row), LR 16, Platform 5.1, Platform 5.2.

## E-DATA-004: the column's default does not fit the column (Platform 5.1)

A default is stored with the model and used whenever `create` is called without that column. So it must be a constant,
of the column's own type, and inside its refinement. `null` is a default only for an optional column.

```fortis
// reject: E-DATA-004
export model Item {
  table: "items"
  key id: Int
  stock: Int<0..> = -1            // reject: E-DATA-004
}
```

Write a value that the column could hold.

```fortis
// accept
export model Item {
  table: "items"
  key id: Int
  stock: Int<0..> = 0
}

test "the default is used" {
  expect Item(id: 1).stock == 0
}
```

If "not known yet" is a real state, make the column optional, `stock: Int<0..>? = null`, rather than use a number that
means something else. A default that has to be worked out at run time is an argument to `create` instead.

*Read more:* [The generated operations](data.md#the-generated-operations), LR 16, Platform 5.1.

## E-DATA-005: two names in the model collide (Platform 5.1)

Column names are stored in lower case with underscores: `unitPrice` becomes `unit_price`. Two fields that end up with
the same stored name would share one column. The same code is given when a method of yours has the name of one that
the model generates, such as `find`, `create` or `save`.

```fortis
// reject: E-DATA-005
export model Item {
  table: "items"
  key id: Int
  unitPrice: Int
  unit_price: Int                 // reject: E-DATA-005
}
```

Rename one of them. If they were meant to be the same thing, delete one.

```fortis
// accept
export model Item {
  table: "items"
  key id: Int
  unitPrice: Int
  casePrice: Int
}

test "two prices, two columns" {
  let item = Item(id: 1, unitPrice: 3, casePrice: 30)
  expect item.casePrice > item.unitPrice
}
```

*Read more:* [The generated operations](data.md#the-generated-operations), LR 16, Platform 5.1. A method that replaces
one of the codec's operations, such as `toText`, is `E-MIX-001`.

## E-DATA-006: a `where` argument is not a column it can compare (Platform 5.1)

`Item.where(name: "tea")` finds rows whose columns equal the values given. Each argument is written with a column's
name, at most once, and the column is not optional. In SQL nothing equals `NULL`, not even another `NULL`, so a
comparison with an optional column would quietly leave rows out.

```fortis
// reject: E-DATA-006
export model Item {
  table: "items"
  key id: Int
  name: String
  note: String?
}

func noted() {
  let items = Item.where(note: "fragile")   // reject: E-DATA-006
}
```

Ask by a column that always has a value. Where the optional column decides, read the rows and test it in Fortis, where
`null` has to be handled in plain sight.

```fortis
// accept
import fortis.data.sqlite { Sqlite }
import fortis.host { FileSystem }

export model Item {
  table: "items"
  key id: Int
  name: String
  note: String?
}

test "find by a column that is always there" (files: FileSystem) {
  let database = Sqlite.open(files, "shop.db")
  let mut db = database.connect()
  Item.createTable(editable db)
  discard Item.create(editable db, id: 1, name: "cup", note: "fragile")
  expect Item.where(name: "cup").count(db) == 1
}
```

An argument without a name, a name written twice and a name that is not a column all give this code. The record names
the model, whose declaration shows the columns you can use.

*Read more:* [The generated operations](data.md#the-generated-operations), LR 16, Platform 5.1.

## E-DATA-007: a model's key cannot change (Platform 5.1)

The key says which row a value is. If it could be assigned, `save` would write one row's columns over another's, or
find no row at all. So the key is fixed when the value is made: it cannot be assigned, lent as `editable` or moved
out.

```fortis
// reject: E-DATA-007
export model Item {
  table: "items"
  key id: Int
  stock: Int
}

func renumber(item: editable Item) {
  item.id = 2                     // reject: E-DATA-007
}
```

Change the other columns freely. For a different row, make a different value.

```fortis
// accept
export model Item {
  table: "items"
  key id: Int
  stock: Int
}

func renumbered(item: Item, id: Int) Item => Item(id: id, stock: item.stock)

test "a new key is a new value" {
  let mut item = Item(id: 1, stock: 3)
  item.stock = 4
  expect renumbered(item, 2).id == 2
  expect item.id == 1
}
```

Generic code can meet this code as well: assigning a field of a value whose type is not known yet might assign a key,
so it is refused until the type is known.

*Read more:* [The generated operations](data.md#the-generated-operations), LR 16, Platform 5.1.

## E-DI-001: nothing provides what a class asks for (Platform 3.3)

A field marked `inject` is filled by a `context`, which lists how each value is made. (The `context` head is a preview
of the dependency injection kit, whose full form comes in v1.2.) This class asks for a type that no binding of the
context provides. The whole graph is worked out when the program is checked, so a missing part is an error here and
not a surprise at start-up.

```fortis
// reject: E-DI-001
export class Rates {
  percent: Int = 20
}

export class Invoice {
  inject rates: Rates             // reject: E-DI-001
}

context Production {
  provide Invoice
}
```

Add a `provide` for the type.

```fortis
// accept
export class Rates {
  percent: Int = 20
}

export class Invoice {
  inject rates: Rates
  export func percent(self) Int => self.rates.percent
}

context Production {
  provide Rates
  provide Invoice
}

test "the context builds the invoice and its rates" {
  let app = Production.application()
  expect app.invoice().percent() == 20
}
```

The type must match exactly: a class that asks for `Shared[Rates]` is not served by a binding for `Rates`.

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.1, Platform 3.3. Two bindings that fit
equally well are `E-DI-002`.

## E-DI-002: two bindings fit equally well (Platform 3.3)

More than one `provide` could fill this slot, and none is more specific than the others. The order in which bindings
are written never decides, because then moving a line would change what the program does.

```fortis
// reject: E-DI-002
export class Gateway {
  name: String
}

export class Checkout {
  inject gateway: Gateway
}

context Production {
  provide Gateway using instance Gateway(name: "main")
  provide Gateway using instance Gateway(name: "spare")   // reject: E-DI-002
  provide Checkout
}
```

Keep one, or say who each is for. A binding with `to` is more specific than one without, so it wins for the class that
it names.

```fortis
// accept
export class Gateway {
  name: String
}

export class Checkout {
  inject gateway: Gateway
  export func route(self) String => copy self.gateway.name
}

export class Refunds {
  inject gateway: Gateway
  export func route(self) String => copy self.gateway.name
}

context Production {
  provide Gateway using instance Gateway(name: "main")
  provide Gateway using instance Gateway(name: "spare") to Refunds
  provide Checkout
  provide Refunds
}

test "refunds have a gateway of their own" {
  let app = Production.application()
  expect app.checkout().route() == "main"
  expect app.refunds().route() == "spare"
}
```

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.3. A child context that overrides its
parent without saying so is `E-DI-003`.

## E-DI-003: a child binding must say that it replaces its parent's (Platform 3.3)

A context can extend another with `parent`, and then provide something differently. The parent here bound the value to
one class by name, which is more specific than the child's plain `provide`. Without a word about it, a reader could
not tell whether the override was meant.

```fortis
// reject: E-DI-003
export class Gateway {
  name: String
}

export class Checkout {
  inject gateway: Gateway
}

context Production {
  provide Gateway using instance Gateway(name: "live") to Checkout
  provide Checkout
}

context Staging {
  parent Production
  provide Gateway using instance Gateway(name: "test")   // reject: E-DI-003
}
```

Write `replaces`. The record's correction adds it for you.

```fortis
// accept
export class Gateway {
  name: String
}

export class Checkout {
  inject gateway: Gateway
  export func route(self) String => copy self.gateway.name
}

context Production {
  provide Gateway using instance Gateway(name: "live") to Checkout
  provide Checkout
}

context Staging {
  parent Production
  provide Gateway using instance Gateway(name: "test") replaces
}

test "staging never reaches the live gateway" {
  let app = Staging.application()
  expect app.checkout().route() == "test"
}
```

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.3. The opposite mistake, `replaces` with
nothing to replace, is `E-DI-004`.

## E-DI-004: `replaces` has nothing to replace (Platform 3.3)

`replaces` is a claim that a parent context already provides this type. No parent binding overlaps this one, so the
claim is false. Often the parent's binding was renamed or removed, and the override now does nothing that you expect.

```fortis
// reject: E-DI-004
export class Gateway {
  name: String
}

export class Checkout {
  inject gateway: Gateway
}

context Production {
  provide Gateway using instance Gateway(name: "live") replaces   // reject: E-DI-004
  provide Checkout
}
```

Drop the word, or name the parent that was meant with `parent`.

```fortis
// accept
export class Gateway {
  name: String
}

export class Checkout {
  inject gateway: Gateway
  export func route(self) String => copy self.gateway.name
}

context Production {
  provide Gateway using instance Gateway(name: "live")
  provide Checkout
}

test "an ordinary binding" {
  let app = Production.application()
  expect app.checkout().route() == "live"
}
```

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.3. The word missing where it is needed is
`E-DI-003`.

## E-DI-005: a long-lived value depends on a short-lived one (Platform 3.2)

A binding's `lifetime:` says how long its value is kept: for the application, a session, a request, a task or a
transaction. A value may use what lives at least as long as it does. This one is kept for the whole application and
needs something that belongs to a single request, so it would go on holding the first request's value for every later
one.

```fortis
// reject: E-DI-005
export class RequestId {
  value: Int
}

export class Audit {
  inject id: RequestId
}

context Production {
  request(id: owned RequestId)
  provide RequestId using instance move id { lifetime: request }
  provide Audit using Audit { lifetime: application }   // reject: E-DI-005
}
```

Keep the value for as long as the shortest thing it needs.

```fortis
// accept
export class RequestId {
  value: Int
}

export class Audit {
  inject id: RequestId
  export func request(self) Int => self.id.value
}

context Production {
  request(id: owned RequestId)
  provide RequestId using instance move id { lifetime: request }
  provide Audit
}

test "each request has its own" {
  let app = Production.application()
  let first = app.request(RequestId(value: 1))
  let second = app.request(RequestId(value: 2))
  expect first.audit().request() == 1
  expect second.audit().request() == 2
}
```

If the long-lived value is right, pass it the short-lived one as an argument at each call instead. A session and a
request do not contain each other, so neither may hold the other's values.

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.2. A `lifetime:` that is not one of the
levels is `E-DI-008` (Platform 3.5).

## E-DI-006: the classes need each other to be built (Platform 3.4)

To build the first class the context needs the second, and to build the second it needs the first, so neither can
start. The record writes out the whole circle.

```fortis
// reject: E-DI-006
export class Orders {
  inject customers: Customers
}

export class Customers {
  inject orders: Orders
}

context Production {
  provide Orders using Orders { lifetime: application }
  provide Customers using Customers { lifetime: application }   // reject: E-DI-006
}
```

Find what one of them really needs from the other, and put that in a class of its own which depends on both, or on
which both depend.

```fortis
// accept
export class Orders {
  count: Int = 2
  export func total(self) Int => self.count
}

export class Customers {
  count: Int = 1
  export func total(self) Int => self.count
}

export class Report {
  inject orders: Orders
  inject customers: Customers
  export func line(self) String => "${self.orders.total()} orders, ${self.customers.total()} customer"
}

context Production {
  provide Orders
  provide Customers
  provide Report
}

test "the report joins them" {
  let app = Production.application()
  expect app.report().line() == "2 orders, 1 customer"
}
```

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.4. Delaying one side with `inject lazy` is
not available: see `E-DI-011`.

## E-DI-008: an unknown lifetime or parent (Platform 3.5)

The `lifetime:` is not one of the levels a context knows (`application`, `session`, `request`, `task`, `transaction`
and `transient`), or `parent` names something that is not a context of this module. Contexts that are each other's
parent give the same code.

```fortis
// reject: E-DI-008
export class Cache {
  size: Int = 100
}

context Production {
  provide Cache using Cache { lifetime: forever }   // reject: E-DI-008
}
```

Choose a level. `application` lasts as long as the program does.

```fortis
// accept
export class Cache {
  size: Int = 100
}

export class Catalogue {
  inject cache: Cache
  export func room(self) Int => self.cache.size
}

context Production {
  provide Cache using Cache { lifetime: application }
  provide Catalogue
}

test "one cache for the application" {
  let app = Production.application()
  expect app.catalogue().room() == 100
}
```

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.2, Platform 3.5. A level that exists but is
too long for what the value uses is `E-DI-005`.

## E-DI-009: the context cannot build this class (Platform 3.1)

`provide Pool` asks the context to construct a `Pool` by itself. It fills the `inject` fields and leaves every other
field to its default. This class has a field with neither. The code is also given for a generic class, and for a class
or factory function that the module neither declares nor imports by name.

```fortis
// reject: E-DI-009
export class Pool {
  size: Int
}

context Production {
  provide Pool                    // reject: E-DI-009
}
```

Say how the value is made. `using instance` takes one that you construct, and `using factory` calls a function of
yours.

```fortis
// accept
export class Pool {
  size: Int
}

export class Server {
  inject pool: Pool
  export func workers(self) Int => self.pool.size
}

context Production {
  provide Pool using instance Pool(size: 4)
  provide Server
}

test "the pool is the one we made" {
  let app = Production.application()
  expect app.server().workers() == 4
}
```

Where one value suits everyone, a default in the class does as well: `size: Int = 4`.

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.1.

## E-DI-010: the context's body is not valid (Platform 3.1)

A context's body is a list of statements, one to a line: `parent`, the inputs of a level such as `request(…)`,
`group`, and `provide`. This line is none of them, or it declares a name a second time. An `instance` that is also
`transient` is refused here too, because one existing value cannot be built afresh for each use.

```fortis
// reject: E-DI-010
export class Pool {
  size: Int = 4
}

context Production {
  bind Pool                       // reject: E-DI-010
}
```

The word is `provide`.

```fortis
// accept
export class Pool {
  size: Int = 4
}

context Production {
  provide Pool
}

test "the pool is provided" {
  let app = Production.application()
  expect app.pool().size == 4
}
```

A context also generates classes with names made from its own. If the module already declares one of those names,
rename yours or the context.

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.1.

## E-DI-011: lazy injection is not available (Platform 3.4)

`inject lazy` would build a dependency the first time it is used. Doing that safely needs a shared, locked cell behind
the field, a cost that the line would not show, so this version of the kit does not have it.

```fortis
// reject: E-DI-011
export class Reports {
  pages: Int = 3
}

export class Office {
  inject lazy reports: Reports    // reject: E-DI-011
}

context Production {
  provide Reports
  provide Office
}
```

Drop `lazy`. The dependency is then built together with the class that needs it.

```fortis
// accept
export class Reports {
  pages: Int = 3
}

export class Office {
  inject reports: Reports
  export func pages(self) Int => self.reports.pages
}

context Production {
  provide Reports
  provide Office
}

test "built with its owner" {
  let app = Production.application()
  expect app.office().pages() == 3
}
```

When building is costly and often not needed, inject something cheap that can do the work when asked, such as a class
with an `open` method. If `lazy` was meant to break a circle, see `E-DI-006`.

*Read more:* [Declaration heads](16-kits.md#declaration-heads), Platform 3.4.

## E-TEL-001: a plan's value does not fit the field (Platform 6.4)

A telemetry plan is a YAML file that says which metrics to make from the records your program writes. It is checked
against the program's observation schemas by the reference pipeline in the repository's `telemetry` directory, never
by `fortis check`. From the root of a checkout, `python3 -m telemetry registry registry.json orders.ft` registers a
program's schemas, and `python3 -m telemetry check registry.json plan.yaml` checks a plan against them. The plans of
this code and the ones after it are for this program:

```fortis
// accept
export enum Region derive Codec {
  UK
  IE
}

observation OrderPlaced {
  region: Region                  required: none
  amount: Int                     required: none
  note: String<scalars: 0..64>    required: none
  encoding: bounded(256)
}

observation Session {
  session: Int                    required: none
  phase: Int                      required: none
  encoding: bounded(64)
}

func main() {
  record OrderPlaced(region: UK, amount: 250, note: "gift")
  record Session(session: 1, phase: 1)
  record Session(session: 1, phase: 2)
}
```

Here the plan compares a field with something its type does not hold. `Wales` is not a variant of `Region`, so the
condition could never be true and the metric would be silently short.

```yaml
# illustrative: E-TEL-001 at the `in:` line
telemetry:
  projections:
    home_orders:
      source: OrderPlaced
      where:
        field: region
        in: [UK, Wales]
      metrics:
        - name: orders.home
          instrument: counter
```

Use the enum's own variants.

```yaml
# illustrative: the corrected plan
telemetry:
  projections:
    home_orders:
      source: OrderPlaced
      where:
        field: region
        in: [UK]
      metrics:
        - name: orders.home
          instrument: counter
```

A `range` or a histogram's `value` on a field that is not a number gives this code, and so does a `unit` that the kit
does not know.

*Read more:* [Declaring a schema](13-observation.md#declaring-a-schema), Platform 6.4. A field that does not exist at
all is `E-TEL-002`.

## E-TEL-002: the plan names a schema or field that does not exist (Platform 6.4)

The plan is read against the schemas that were registered from your programs. This name is not one of them, or the
schema has no such field or version. The plans here use the program shown under `E-TEL-001`.

```yaml
# illustrative: E-TEL-002 at the `dimensions:` line
telemetry:
  projections:
    orders:
      source: OrderPlaced
      dimensions: [region, country]
      metrics:
        - name: orders.count
          instrument: counter
```

`OrderPlaced` has a `region` and no `country`. Use a field that it declares, or add the field to the schema, record
it, and register the program again.

```yaml
# illustrative: the corrected plan
telemetry:
  projections:
    orders:
      source: OrderPlaced
      dimensions: [region]
      metrics:
        - name: orders.count
          instrument: counter
```

A source without a version means the latest one that is registered. Write `OrderPlaced.v1` to stay with an older one.

*Read more:* [Declaring a schema](13-observation.md#declaring-a-schema), Platform 6.4. A key of the plan itself that
does not exist is `E-TEL-004`, as is an unknown schema, field or version under `privacy:`.

## E-TEL-003: an up-down metric does not say when things start and end (Platform 6.4)

An `updown` metric counts what is open now, such as sessions: one more at each start, one fewer at each end. To come
back to zero, the end must take away exactly what the start added. So the plan fixes each item's labels at its start
(`bind_at: lifecycle_start`), and says which field identifies the item and which events start and end it. The plans
here use the program shown under `E-TEL-001`.

```yaml
# illustrative: E-TEL-003 at the metric's line
telemetry:
  projections:
    open_sessions:
      source: Session
      metrics:
        - name: sessions.open
          instrument: updown
          lifecycle:
            key: session
            start:
              field: phase
              equals: 1
            end:
              field: phase
              equals: 2
```

Add the `bind_at` line. The correction in the record does this.

```yaml
# illustrative: the corrected plan
telemetry:
  projections:
    open_sessions:
      source: Session
      bind_at: lifecycle_start
      metrics:
        - name: sessions.open
          instrument: updown
          lifecycle:
            key: session
            start:
              field: phase
              equals: 1
            end:
              field: phase
              equals: 2
```

*Read more:* [Record events](13-observation.md#record-events), Platform 6.4.

## E-TEL-004: the plan itself is not well formed (Platform 6.4)

Something in the file is not part of a telemetry plan: an unknown key, a value of the wrong shape, or an option that
this kind of metric does not take. A plan may choose, count and hide what a program records, but it may not change
what the program does, so a key that tries to make a field required or to decide when it is captured is refused as
well. The plans here use the program shown under `E-TEL-001`.

```yaml
# illustrative: E-TEL-004 at the `required:` line
telemetry:
  projections:
    orders:
      source: OrderPlaced
      required: [note]
      metrics:
        - name: orders.count
          instrument: counter
```

Take the key out. What a program must record is written in its schema, where the checker can hold the program to it.

```yaml
# illustrative: the corrected plan
telemetry:
  projections:
    orders:
      source: OrderPlaced
      metrics:
        - name: orders.count
          instrument: counter
```

*Read more:* [Every required field on every exit](13-observation.md#every-required-field-on-every-exit), Platform 6.4.

## E-TEL-005: the plan uses a field that its privacy rules hide (Platform 6.4)

The `privacy` part of a plan can `hash`, `redact` or `drop` a field before anything else sees it. After that the real
value is gone, so another part of the plan cannot compare it or use it as a label. A redacted or hashed field can
still be tested with `present`. The plans here use the program shown under `E-TEL-001`.

```yaml
# illustrative: E-TEL-005 at the `field:` line
telemetry:
  privacy:
    transforms:
      OrderPlaced:
        note: redact
  projections:
    gifts:
      source: OrderPlaced
      where:
        field: note
        equals: "gift"
      metrics:
        - name: orders.gifts
          instrument: counter
```

Ask only what the hidden field can still answer.

```yaml
# illustrative: the corrected plan
telemetry:
  privacy:
    transforms:
      OrderPlaced:
        note: redact
  projections:
    noted:
      source: OrderPlaced
      where:
        field: note
        present: true
      metrics:
        - name: orders.noted
          instrument: counter
```

If the metric does need the answer, record it in a field of its own, such as `gift: Bool`, which gives nothing private
away.

*Read more:* [Export a trace](production.md#export-a-trace), Platform 6.4.

## E-TEL-006: a changed metric keeps its old name (Platform 6.4)

A metric's name stands for one definition. If its condition or labels change and the name does not, a chart would join
two different measurements into one line, and nobody could see where. So a change to anything but `export` needs a
name that has not been used before. Two metrics with one name in the same plan give this code at once:

```yaml
# illustrative: E-TEL-006 at the second metric's line
telemetry:
  projections:
    orders:
      source: OrderPlaced
      metrics:
        - name: orders.count
          instrument: counter
    home_orders:
      source: OrderPlaced
      where:
        field: region
        equals: UK
      metrics:
        - name: orders.count
          instrument: counter
```

The same clash with an earlier plan is found when the pipeline starts on a state directory that remembers it (the
`ingest`, `serve` and `export` commands). `check` sees one plan at a time and cannot know. Either way, give the
changed metric a new name.

```yaml
# illustrative: the corrected plan
telemetry:
  projections:
    orders:
      source: OrderPlaced
      metrics:
        - name: orders.count
          instrument: counter
    home_orders:
      source: OrderPlaced
      where:
        field: region
        equals: UK
      metrics:
        - name: orders.home
          instrument: counter
```

*Read more:* [Read the metrics](production.md#read-the-metrics), Platform 6.4. The plans use the program shown under
`E-TEL-001`.

## E-TEL-007: a field's privacy rule changed after records were taken (Platform 6.4)

A pipeline's state remembers how each field of each schema version was treated. If `note` was redacted yesterday and
is permitted today, one archive would hold both forms under one name, and nobody could say which rule a stored record
followed. So the rule is fixed for as long as that state lives, and a plan that changes it is refused when the
pipeline starts. Suppose the state has taken records while `note` was permitted, and the plan now says:

```yaml
# illustrative: E-TEL-007 at the `note:` line, against a state that took `note` unchanged
telemetry:
  privacy:
    transforms:
      OrderPlaced:
        note: redact
  projections:
    orders:
      source: OrderPlaced
      metrics:
        - name: orders.count
          instrument: counter
```

Give the schema a new version in the program (`version: 2` as the first line of its body), register the program again,
and write the new rule for that version only. The old version keeps the treatment its records had.

```yaml
# illustrative: the corrected plan, once version 2 of the schema is registered
telemetry:
  privacy:
    transforms:
      OrderPlaced.v2:
        note: redact
  projections:
    orders:
      source: OrderPlaced
      metrics:
        - name: orders.count
          instrument: counter
```

A rejected plan changes nothing: the state stays as it was, and the earlier plan can go on.

*Read more:* [Declaring a schema](13-observation.md#declaring-a-schema), Platform 6.4. The schemas are those of the
program shown under `E-TEL-001`.

## E-TEL-008: a query names a metric the program does not have (Platform 6.8)

`fortis metrics --check` reads a dashboard or an alert rules file, whoever wrote it, and holds every query to the
program's telemetry definition (`fortis metrics --definitions`). A query that names a metric the program never
serves shows an empty panel, or an alert that never fires, and says nothing about why. This rule, for the v0.5 shop,
uses another framework's name:

```yaml
# illustrative, refused: E-TEL-008 at the expr line
groups:
  - name: shop
    rules:
      - alert: ShopBusy
        expr: sum(rate(http_server_requests_seconds_count{job="Shop"}[5m])) > 50
```

```console
$ fortis metrics examples/showcase/v0.5.0-shop --check shop-alerts.yml
shop-alerts.yml:5:15: error E-TEL-008 [PLAT-06-14] (Telemetry, violated): `http_server_requests_seconds_count` is not a metric of showcase.shop
```

Take the name from the definition, or from the record's `candidates`. A histogram is read through `_bucket`, `_sum`
or `_count`: its bare name selects nothing in Prometheus, so the check refuses it with this code too.

```yaml
# illustrative, the corrected rule
groups:
  - name: shop
    rules:
      - alert: ShopBusy
        expr: sum(rate(http_requests_total{job="Shop"}[5m])) > 50
```

Prometheus's own `up` and `scrape_*` series, `ALERTS`, and the names that recording rules in the checked files define
need nothing; another exporter's metrics are admitted by `--foreign REGEX` (`--foreign 'node_.*'`).

*Read more:* [Check dashboards and alerts](production.md#check-dashboards-and-alerts), Platform 6.8.

## E-TEL-009: a query names a label its metric does not have (Platform 6.8)

A label in a selector, in `by`, `without`, `on`, `ignoring` or `group_left`, or a label that `label_replace` reads,
must be one that the metrics the query reads at that point carry; `job` and `instance`, which Prometheus adds, are
always there. A request's label is its route template, `route`, never its path:

```yaml
# illustrative, refused: E-TEL-009 at the expr line
groups:
  - name: shop
    rules:
      - alert: ShopSlowPage
        expr: histogram_quantile(0.95, sum by (le, path) (rate(http_request_duration_seconds_bucket{job="Shop"}[5m]))) > 1
```

```text
shop-alerts.yml:5:15: error E-TEL-009 [PLAT-06-14] (Telemetry, violated): `http_request_duration_seconds_bucket` has no label `path`
    candidates: ["le", "method", "route"]
```

```yaml
# illustrative, the corrected rule
groups:
  - name: shop
    rules:
      - alert: ShopSlowPage
        expr: histogram_quantile(0.95, sum by (le, route) (rate(http_request_duration_seconds_bucket{job="Shop"}[5m]))) > 1
```

An aggregation keeps only the labels it names, so `sum by (route)` of something summed `by (status)` has no `route`
to group by: the check follows the labels through each step of the query.

*Read more:* [Check dashboards and alerts](production.md#check-dashboards-and-alerts), Platform 6.8.

## E-TEL-010: a query names a value its label never takes (Platform 6.8)

Where the definition lists every value a label can take (a route template, a counted schema's field, a model's
table, the statuses the host can answer), an equality value must be one of them, and a regular expression must match
at least one, whole. A route is a template, and the shop never answers 502:

```yaml
# illustrative, refused: E-TEL-010 twice at the expr line
groups:
  - name: shop
    rules:
      - alert: ShopOrdersFailing
        expr: sum(rate(http_requests_total{job="Shop", route="/orders/42", status="502"}[5m])) > 0
```

```text
shop-alerts.yml:5:15: error E-TEL-010 [PLAT-06-14] (Telemetry, violated): `route` is never "/orders/42": a route label is a template
    candidates: ["/", "/signup", "/login", "/logout", "/orders", "/health", "/ready", "/metrics", "unmatched"]
shop-alerts.yml:5:15: error E-TEL-010 [PLAT-06-14] (Telemetry, violated): showcase.shop never answers status "502"
    candidates: ["500", "503"]
```

```yaml
# illustrative, the corrected rule
groups:
  - name: shop
    rules:
      - alert: ShopOrdersFailing
        expr: sum(rate(http_requests_total{job="Shop", route="/orders", status=~"5.."}[5m])) > 0
```

A label the definition marks open, such as an outgoing request's `status`, is checked only against its pattern, so
`status="error"` passes and `status="timeout"` does not. `!=` and `!~` exclude, so their values are not checked. A
dashboard's custom variable is checked through each of its options.

*Read more:* [Check dashboards and alerts](production.md#check-dashboards-and-alerts), Platform 6.8.

## E-TEL-011: the query or the file cannot be read (Platform 6.8)

The check reads the PromQL that dashboards and rules use, with Grafana's variables, and refuses what it cannot read
rather than pass it. A parenthesis is missing here:

```yaml
# illustrative, refused: E-TEL-011 at the expr line
groups:
  - name: shop
    rules:
      - alert: ShopNoTraffic
        expr: sum(rate(http_requests_total{job="Shop"}[5m]) == 0
```

```text
shop-alerts.yml:5:15: error E-TEL-011 [PLAT-06-14] (Telemetry, violated): the query cannot be read: expected `)` to close `sum(…)` before the end
```

```yaml
# illustrative, the corrected rule
groups:
  - name: shop
    rules:
      - alert: ShopNoTraffic
        expr: sum(rate(http_requests_total{job="Shop"}[5m])) == 0
```

The same code refuses a file that is not a Grafana dashboard, a rules file, a Prometheus configuration, a `promtool`
test file or a collector configuration, and YAML it does not follow (anchors, aliases, tags). A target on a Loki or
Tempo datasource is not refused: it is not read, and the summary counts it.

*Read more:* [Check dashboards and alerts](production.md#check-dashboards-and-alerts), Platform 6.8.

## E-TEL-012: a generated file is out of date (Platform 6.8)

A file that `fortis metrics --out` wrote starts with the generated header. The check generates it again from the
program as it is now and compares the two, the header apart, so a dashboard or a rule made for an older version of
the service, or edited by hand, is refused whatever its queries:

```console
$ fortis metrics examples/showcase/v0.5.0-shop --check monitoring
monitoring/shop.rules.yml:1:1: error E-TEL-012 [PLAT-06-15] (Telemetry, violated): generated from showcase.shop 0.5.0, and the generator now writes a different file
    correction: "fortis metrics --out monitoring"
```

```console
$ fortis metrics examples/showcase/v0.5.0-shop --out monitoring
fortis metrics: wrote shop.telemetry.json, shop.dashboard.json, prometheus.yml, shop.rules.yml, shop.rules.test.yml, collector.yml to monitoring
```

To change a generated file, copy it, delete the header line (or the dashboard's description) in the copy, and edit
the copy: the check then reads its queries as it reads any other file.

*Read more:* [Build its dashboards and alerts](production.md#build-its-dashboards-and-alerts), Platform 6.8.

## E-TEL-013: the program serves nothing to watch (Platform 6.8)

The dashboard, the scrape configuration, the alerts, the query check and the live view all read `/metrics`. The v0.4
shop does not list `operations` in its head's `routes:`, so it serves no `/metrics`, and a dashboard for it would show
no data:

```console
$ fortis metrics examples/showcase/v0.4.0-shop --grafana
examples/showcase/v0.4.0-shop/src/main.ft:217:1: error E-TEL-013 [PLAT-06-15] (Telemetry, violated): `Shop` serves no /metrics: its routes: do not list operations, so there is nothing to scrape
    application: "Shop"
    correction: "add operations to routes: (import it from fortis.http.server)"
```

Add `operations` to the head's `routes:`, which is the step the v0.5 shop took, and the same command writes the
dashboard. A program without an `application` head runs and ends; it is watched by its exit status and its records,
which `fortis metrics --definitions` lists, and the command says so with this code. `fortis metrics` with no switch,
the live view, refuses both before it opens any connection.

*Read more:* [Build its dashboards and alerts](production.md#build-its-dashboards-and-alerts),
[Watch it while it runs](production.md#watch-it-while-it-runs), Platform 6.8.
