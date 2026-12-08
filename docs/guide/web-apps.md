# Build web apps

<!-- covers: LR 3.8, LR 4.3, LR 6.3, LR 9.2, LR 11.8, LR 14, LR 16 -->
*Human mode. Agent mode: [Web apps, by rule](../agent/web-apps.md). Source of truth: LR 3.8 and LR 16.1,
and the [Platform Specification](../Fortis_Platform_Specification.md), sections 4, 5.3, 7 and 8.2.*

This chapter builds a small shop. A person creates an account, signs in, chooses a product and quantity,
reads their orders and signs out. SQLite keeps the accounts and orders. Checked HTML blocks render pages;
forms validate input; a cookie session supplies the identity that an endpoint's `auth:` checks.
The complete package is [v0.4.0-shop](../../examples/showcase/v0.4.0-shop/). Its source and tests appear below,
and the showcase gate checks both checkers and runs the tests on the interpreter, VM and native backend.

Start with [Build a web service](web-service.md) for the application head and capabilities, and
[Keep a service's data](data.md) for models and transactions. This chapter adds a browser-facing interface
using the v0.4 subset (Platform 4.1, 5.3, 8.2). Components and client navigation come in v1.8.

## Start with a package

Create an empty directory containing `project.yaml`, `src/`, `tests/` and `migrations/`. The entry module is
`main`; the standard kits are modules of `fortis`, so there are no separate web dependencies (LR 4.3).

```yaml
# file: showcase.shop/project.yaml
schema: fortis.project/v1
name: showcase.shop
version: 0.4.0
entry: main
exports: [main]
dependencies:
  fortis: "1.0"
```

## Write HTML as a checked expression

Importing `fortis.web.ssr` installs the `html` binding (LR 16.1). A block opens with three or more backticks
followed by `html` and closes with the same number. An inline block has a space before its text; a multiline
block removes the closing fence's exact indentation from each content line. `${expression}` is a hole:
its expression runs once, left to right, and cannot fail or suspend. To write literal `${...}` text, use
`html$$` and `$${expression}` for the holes you do intend (LR 3.8).

The result is `Html[C]`. The expected type supplies its category; without one the binding chooses `Flow`,
or `Body` if the block contains a form or a `Body` hole. The categories keep fragments in places where a browser
will preserve their structure (LR 16.1):

| Category | Contents and insertion |
|---|---|
| `Phrasing` | Inline content, for a paragraph or another phrasing container. |
| `Flow` | Flow content without forms, for a flow container such as `main` or `div`. |
| `Items` | `li` roots, inserted inside `ul` or `ol`. |
| `Rows` | `tr` roots, inserted inside `thead`, `tbody` or `tfoot`; write the table section explicitly. |
| `Body` | Flow content that may contain forms, never inserted under another form. |

`Phrasing` converts to `Flow`, and `Flow` to `Body`, never backwards. A `List[Html[Items]]` makes the shop's
order list. Its `map` callback is `pure`, as `List.map` requires (LR 6.7). A payload-free product enum is
converted to a label by an exhaustive `match` before it enters a text hole (LR 9.8, LR 16.1).

| Hole context | Accepted values and refusals (LR 16.1) |
|---|---|
| Text in a text-bearing element | Scalars, strings, optionals and lists; a fragment or list of fragments only where its category fits. `null` writes nothing; a list concatenates without separators. `CsrfToken` writes its hidden input. |
| Ordinary quoted attribute, or the whole unquoted value | Scalars and strings, including their optional and list forms; the result is double-quoted and attribute-escaped. |
| URL attribute: `href`, `src`, `action`, `formaction`, `poster`, `cite`, `longdesc` | A dynamic value must be a whole `SafeUrl`. Parse text before the block. Literal URLs allow relative references, `http`, `https` and `mailto`. |
| Tag or attribute name, comment, event attribute, part of an unquoted value | Holes are refused with `E-EMB-003` (LR 16.1). `script` and `style` elements are outside the binding's inventory. |
| Structural children | Text cannot stand directly under a list or table section. Use `Items` or `Rows`. Fragment holes under `a`, `button` and `label` are refused; so are fragments directly under `table`, `tr`, `select` or `dl`. |

Text escapes `&` first, then `<`, `>`, NUL and carriage return to `&amp;`, `&lt;`, `&gt;`, U+FFFD and
`&#13;`. Attributes also escape both quotes as `&quot;` and `&#39;`. A leading line feed in `pre`,
`textarea` or `listing` gets an extra line feed, because the browser removes the first. There is no raw-string
escape hatch into `Html`: only checked blocks and trusted kit members construct it (LR 16.1).

A string is not a safe URL, even when its current text looks local. Both checkers refuse this hole:

````fortis
// reject: E-EMB-004
import fortis.web.ssr { Flow, Html }
func link(url: String) Html[Flow] {
  return ```html <a href='${url}'>Shop</a>``` // reject: E-EMB-004
}
func main() {}
````

```records
{"class": "Embedded languages", "code": "E-EMB-004", "column": 27, "fields": {"binding": "html", "context": "html block"}, "file": "example.ft", "line": 4, "message": "a URL attribute hole must be one SafeUrl value", "rule": "LANG-16-01", "severity": "error", "status": "violated"}
```

Parse it before rendering. The parser refuses unsupported schemes, spaces, controls, backslashes and malformed
percent escapes; it neither trims nor decodes the input (Platform 4.2). The test exercises the corrected form:

````fortis
// accept
import fortis.web.ssr { Flow, Html, SafeUrl }
try func link(url: String) Html[Flow] {
  let safe = SafeUrl.parse(url) or fail
  return ```html <a href='${safe}'>Shop</a>```
}
test "a link accepts a local URL and refuses a script URL" {
  discard link("/orders")
  expect link("javascript:alert(1)") fails
}
````

## Pages, forms and accounts

The entry file below contains the whole application. `Page.html` wraps an `Html[Body]` in a UTF-8 document
with a viewport and a title; a null title uses the application's name. An endpoint may also return `Html[Flow]`
or `Html[Body]` directly. HTML responses carry the CSP, `nosniff` and same-origin referrer policy from
Platform 4.2. `Page.redirect` answers 303, so the browser follows a successful POST with a GET.
Its `LocalPath` starts with one `/` and contains no authority, controls, spaces or backslash. A proved literal
converts automatically; runtime text needs `LocalPath.parse(text) or fail` (Platform 4.1).

The `SignUp`, `SignIn` and `NewOrder` classes describe inputs, separately from stored models. A handler takes
`Form[T]` and matches `Valid(entry)` or `Invalid(shown)` (Platform 4.1, 4.2). The binder reads URL-encoded text,
checks integer and string refinements, and accepts payload-free enums by variant name. A checkbox's presence is
true. One optional layer accepts an absent or empty value as null. Repeating a declared key is a field error;
unknown keys are ignored. A malformed body is refused before the handler.

`Shown[T].blank()` starts an empty form. `shown.text("field")` gives its non-secret submitted text;
`shown.error("field")` gives a message or null. `shown.input("field", label: ...)` writes the labelled input,
its escaped value and an accessible error message, or a select for an enum. The field argument must literally
name a field (`E-FORM-001`, Platform 4.1). A password is `Secret[String]`: it is never kept in `Shown`, and no
message quotes the submitted value. The shop's quantity is `Int<1..20>` and product is the closed enum `Product`.

The account model stores a `PasswordHash`, never the password. `Passwords.hash` uses the kit's fixed scrypt
parameters and a fresh salt; `matches` checks the password; `Passwords.dummyMatch` does the same derivation for
an unknown email. Both unknown-email and wrong-password cases return the same page (Platform 8.2).
The current form API cannot make a `Shown` from a successfully decoded value after a domain refusal, so these
pages explain the refusal and start blank (D-1261). v0.5 also accepts `Secret[String<scalars: a..b>]` form fields, checked at binding without showing the
password in a message (D-1262 fixed). The pinned v0.4 shop below keeps its original unrefined fields.

### One form, end to end

Before the shop, here is the same idea on its own: one page that asks for a booking and one that answers it.
`Booking` says what a guest may send, so the handler needs no checks of its own. `Valid(booking)` holds a name of 1
to 40 characters and 1 to 6 seats; `Invalid(shown)` shows the form again with what was typed and what was wrong with
it (Platform 4.1). The name goes into the page through a text hole, so `<script>` in a name is only text (LR 16.1).
Nobody signs in here, so there is no session and no CSRF token; the shop needs both.

````fortis
// accept
import fortis.host { Network }
import fortis.http.client { Header }
import fortis.http.server { PublicApi, get, post }
import fortis.web.forms { Form, Shown }
import fortis.web.ssr { Body, Html, Page }

// What a guest may send: a name, and from one to six seats.
export class Booking {
  export name: String<scalars: 1..40>
  export seats: Int<1..6>
}

func bookingForm(shown: Shown[Booking]) Html[Body] => ```html
<h1>Book a table</h1>
<form method="post" action="/book">
  ${shown.input("name", label: "Name")}
  ${shown.input("seats", label: "Seats")}
  <button type="submit">Book</button>
</form>
```

pure func thanks(booking: Booking) Html[Body] => ```html
<h1>Thank you, ${booking.name}</h1>
<p>We have kept ${booking.seats} seats for you.</p>
```

export class Restaurant {
  @get("/book")
  export PublicApi func ask(self) Page => Page.html(bookingForm(Shown[Booking].blank()), title: "Book a table")

  @post("/book")
  export PublicApi func book(self, form: Form[Booking]) Page => match form {
    Valid(booking) => Page.html(thanks(booking), title: "Booked")
    Invalid(shown) => Page.html(bookingForm(shown), title: "Book a table")
  }
}

export application Bookings {
  state: Restaurant
  routes: [Restaurant.ask, Restaurant.book]
}

test "a name is only ever text, and seven seats are refused" (network: Network) {
  let server = Bookings.start(network, state: Restaurant())
  let client = server.client()
  expect client.get("/book").body.contains("<h1>Book a table</h1>")

  let form = List.of(Header.of("Content-Type", "application/x-www-form-urlencoded"))
  let booked = client.send("POST", "/book", form, "name=%3Cscript%3E&seats=2")
  expect booked.body.contains("<h1>Thank you, &lt;script&gt;</h1>")

  let refused = client.send("POST", "/book", form, "name=Ann&seats=7")
  expect refused.body.contains("Enter a whole number from 1 to 6")
}
````

## Sessions and CSRF

`ShopConfig` loads its signing key as `Secret[String]`, from the environment or a development `.env`, never a
command-line argument or ordinary configuration file (Platform 10.1). `main` builds a single
`Sessions.cookie[Customer]` authenticator with the database, key, lifetime and `loginPage`, and passes it to
`Shop.run`. The key is at least 32 UTF-8 bytes; the lifetime is positive (Platform 8.2).

`Customer` implements `Identity` and derives `Codec` for storage in a session row. The `application` head names
it as `caller:`. `auth: Signed.In` checks a caller before the handler receives `who: Customer`. Orders use
`who.account`, never an account number supplied by the browser. With no session, a protected page GET or HEAD
redirects to `/login?next=...`; the login page declares no `next` parameter and ignores that extra query key
(Platform 4.2, 8.2). This shop always goes to `/orders` after login. A dynamic redirect destination would need
`LocalPath.parse`, not an unchecked URL.

`request.session.start(customer) or fail` replaces the current session with a fresh identifier.
`request.session.end() or fail` deletes it and expires the cookie. Both handlers redirect afterwards, so the next
request supplies a fresh CSRF token. Cookies are `__Host-fortis-session` and `__Host-fortis-csrf`, each with
`HttpOnly`, `Secure`, `SameSite=Lax` and `Path=/` (Platform 8.2). A browser deployment therefore needs HTTPS.
The loopback tests explicitly carry cookies to exercise the protocol over the test client's HTTP connection.

Every form includes `${csrf}`, where `csrf` is `request.csrf`. That writes the `_csrf` hidden input; a sign-out
form posts only that field. The session adapter checks its signed cookie against the field (or
`X-CSRF-Token`) and checks `Sec-Fetch-Site`, falling back to `Origin`, before any unsafe-method handler runs.
A missing token or cross-site request receives 403, including before sign-in (Platform 8.2).
If a proxy terminates TLS, v0.5 accepts its forwarded scheme only when its peer is listed in
`trustedProxies:` (D-1260 fixed). [Run in production](production.md) extends this shop with that setting.

## The entry module

`openDatabase` creates/checks the storage, and `cookieSessions` constructs the authenticator. Tests call the
same helpers as `main`, so the tests build the application exactly as it runs.

The two generated model keys have nominal types, `AccountId` and `OrderId` (LR 16). `main` opens SQLite,
creates or checks the tables, applies migrations and starts the host. The signup handler checks for an existing
email; the migration's unique index also prevents concurrent signups from inserting duplicate emails
(Platform 5.1, 5.3). Each route is named explicitly in the application head (LR 16).

````fortis
// accept (exit status 1)
// file: showcase.shop/src/main.ft
// The v0.4 shop: accounts, checked order forms and cookie sessions.
import fortis.config { Config }
import fortis.data { BadRow, Busy, Conflict, Database, Unavailable }
import fortis.data.sqlite { Sqlite }
import fortis.host { Clock, Environment, FileSystem, Network, Path, Secret }
import fortis.http.server { CsrfToken, PublicApi, RequestContext, get, post }
import fortis.runtime { Tls }
import fortis.security { Authenticator, Authorisation, Identity, PasswordHash, Passwords }
import fortis.security.sessions { Sessions }
import fortis.web.forms { Form, Shown }
import fortis.web.ssr { Body, Flow, Html, Items, Page }

export type AccountId = Int<1..>
export type OrderId = Int<1..>

export model Account {
  table: "accounts"
  key id: AccountId
  email: String<scalars: 3..254>
  name: String<scalars: 1..80>
  password: PasswordHash
}

export model Order {
  table: "orders"
  key id: OrderId
  owner: AccountId
  product: Product
  quantity: Int<1..20>
}

// Who is signed in. The session row keeps it as JSON, and an endpoint with `auth:` receives it as `who`.
export class Customer derive Codec implements Identity {
  export account: AccountId
  export name: String
}

export enum Signed implements Authorisation[Customer] {
  In

  export pure func grantedTo(self, who: Customer) Bool => true
}

// The forms. A `Secret[String]` field is never kept for showing the form again.
export class SignUp {
  export email: String<scalars: 3..254>
  export name: String<scalars: 1..80>
  export password: Secret[String]
}

export class SignIn {
  export email: String<scalars: 3..254>
  export password: Secret[String]
}

export enum Product {
  Tea
  Coffee
  Cocoa
}

export class NewOrder {
  export product: Product
  export quantity: Int<1..20>
}

export class ShopConfig {
  export databasePath: String<scalars: 1..200> = "shop.db"
  export port: Int<1..65535> = 8080
  export sessionKey: Secret[String]
  export tlsDirectory: String<scalars: 1..200>? = null
}

func signUpForm(shown: Shown[SignUp], csrf: CsrfToken, notice: String?) Html[Body] => ```html
<h1>Create an account</h1>
<p>${notice}</p>
<form method="post" action="/signup">
  ${csrf}
  ${shown.input("email", label: "Email")}
  ${shown.input("name", label: "Name")}
  ${shown.input("password", label: "Password")}
  <button type="submit">Create account</button>
</form>
<p>Already have one? <a href='/login'>Sign in</a>.</p>
```

func signInForm(shown: Shown[SignIn], csrf: CsrfToken, notice: String?) Html[Body] => ```html
<h1>Sign in</h1>
<p>${notice}</p>
<form method="post" action="/login">
  ${csrf}
  ${shown.input("email", label: "Email")}
  ${shown.input("password", label: "Password")}
  <button type="submit">Sign in</button>
</form>
```

pure func orderItem(order: Order) Html[Items] {
  let product: String = match order.product {
    Tea => "Tea"
    Coffee => "Coffee"
    Cocoa => "Cocoa"
  }
  return ```html <li>${product}: ${order.quantity}</li>```
}

func ordersPage(who: Customer, orders: List[Order], shown: Shown[NewOrder], csrf: CsrfToken) Page {
  let rows: List[Html[Items]] = orders.map(orderItem)
  let body: Html[Body] = ```html
  <h1>${who.name}'s orders</h1>
  <ul>${rows}</ul>
  <form method="post" action="/orders">
    ${csrf}
    ${shown.input("product", label: "Product")}
    ${shown.input("quantity", label: "Quantity")}
    <button type="submit">Place order</button>
  </form>
  <form method="post" action="/logout">
    ${csrf}
    <button type="submit">Sign out</button>
  </form>
  ```
  return Page.html(body, title: "Your orders")
}

export class Store {
  database: Database

  export func create(database: owned Database) Store => Store(database: move database)

  @get("/")
  export PublicApi func home(self) Html[Flow] => ```html
  <h1>Fortis shop</h1>
  <p><a href='/signup'>Create an account</a> or <a href='/login'>sign in</a>.</p>
  ```

  @get("/signup")
  export PublicApi func signUpPage(self, request: RequestContext) Page => Page.html(signUpForm(Shown[SignUp].blank(), request.csrf, null), title: "Create an account")

  @post("/signup", failures: { Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func signUp(self, request: RequestContext, form: Form[SignUp]) Page {
    match form {
      Invalid(shown) => {
        return Page.html(signUpForm(shown, request.csrf, null), title: "Create an account")
      }
      Valid(entry) => {
        let mut db = self.database.connect() or fail
        let taken = Account.where(email: entry.email).count(db) or fail
        if taken > 0 {
          return Page.html(signUpForm(Shown[SignUp].blank(), request.csrf, "That email already has an account."), title: "Create an account")
        }
        let account = Account.create(editable db, email: entry.email, name: entry.name, password: Passwords.hash(entry.password)) or fail
        request.session.start(Customer(account: account.id, name: copy account.name)) or fail
        return Page.redirect("/orders")
      }
    }
  }

  @get("/login")
  export PublicApi func signInPage(self, request: RequestContext) Page => Page.html(signInForm(Shown[SignIn].blank(), request.csrf, null), title: "Sign in")

  @post("/login", failures: { Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func signIn(self, request: RequestContext, form: Form[SignIn]) Page {
    match form {
      Invalid(shown) => {
        return Page.html(signInForm(shown, request.csrf, null), title: "Sign in")
      }
      Valid(entry) => {
        let db = self.database.connect() or fail
        let found = Account.where(email: entry.email).first(db) or fail
        match found {
          present(account) => {
            if account.password.matches(entry.password) {
              request.session.start(Customer(account: account.id, name: copy account.name)) or fail
              return Page.redirect("/orders")
            }
          }
          null => {
            // spend the same scrypt work for an unknown email; both failures show the same page
            discard Passwords.dummyMatch(entry.password)
          }
        }
        return Page.html(signInForm(Shown[SignIn].blank(), request.csrf, "That email and password don't match."), title: "Sign in")
      }
    }
  }

  @post("/logout", auth: Signed.In, failures: { Busy: 503, Unavailable: 503 })
  export PublicApi try func signOut(self, who: Customer, request: RequestContext) Page {
    request.session.end() or fail
    return Page.redirect("/")
  }

  @get("/orders", auth: Signed.In, failures: { Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func orders(self, who: Customer, request: RequestContext) Page {
    let db = self.database.connect() or fail
    let mine = Order.where(owner: who.account).all(db) or fail
    return ordersPage(who, mine, Shown[NewOrder].blank(), request.csrf)
  }

  @post("/orders", auth: Signed.In, failures: { Busy: 503, Conflict: 409, BadRow: 500, Unavailable: 503 })
  export PublicApi try func addOrder(self, who: Customer, request: RequestContext, form: Form[NewOrder]) Page {
    let mut db = self.database.connect() or fail
    match form {
      Invalid(shown) => {
        let mine = Order.where(owner: who.account).all(db) or fail
        return ordersPage(who, mine, shown, request.csrf)
      }
      Valid(entry) => {
        discard Order.create(editable db, owner: who.account, product: entry.product, quantity: entry.quantity) or fail
        return Page.redirect("/orders")
      }
    }
  }
}

export application Shop {
  state: Store
  caller: Customer
  routes: [Store.home, Store.signUpPage, Store.signUp, Store.signInPage, Store.signIn, Store.signOut, Store.orders, Store.addOrder]
}

export try func openDatabase(files: FileSystem, path: StringView) Database {
  let database = Sqlite.open(files, path) or fail
  let mut db = database.connect() or fail
  Account.createTable(editable db) or fail
  Order.createTable(editable db) or fail
  Sessions.createTable(editable db) or fail
  return database
}

export func cookieSessions(database: Database, key: Secret[String]) Authenticator[Customer] => Sessions.cookie(database, key: key, sessionLifetime: 336h, loginPage: "/login")

try func main(network: Network, clock: Clock, environment: Environment, files: FileSystem, args: List[String]) {
  let config: ShopConfig = Config.load(environment, files, args) or fail
  let database = openDatabase(files, config.databasePath) or fail
  discard database.migrate(files, "migrations") or fail
  let sessions = cookieSessions(database, config.sessionKey)
  let tls: Tls? = match config.tlsDirectory {
    present(directory) => {
      let chain = Path.parse("${directory}/server.pem") or fail
      let key = Path.parse("${directory}/server.key") or fail
      give Tls.load(files, chain, key) or fail
    }
    null => null
  }
  Shop.run(network, clock, port: config.port, tls: move tls, authenticate: move sessions, state: Store.create(move database)) or fail
}
````

## Apply a migration

Save this as `migrations/0001_orders_by_owner.sql`:

```sql
CREATE INDEX orders_by_owner ON orders (owner);
CREATE UNIQUE INDEX accounts_by_email ON accounts (email);
```

`database.migrate(files, "migrations") or fail` applies pending files and returns how many it applied
(Platform 5.3). Names use four contiguous digits from `0001`, an underscore and an ASCII name. Each file runs
in its own `BEGIN IMMEDIATE` transaction with its checksum record in `fortis_migrations`. A failing file rolls
back alone; earlier files stay committed. A changed or missing applied file, duplicate number or gap fails
`MigrationMismatch` before pending files run. Keep applied files immutable. Migration SQL cannot control
transactions, attach databases, issue pragmas or change the ledger. Data-loss classification and old/new binary
compatibility checks move to v1.3.

For local development, set `FORTIS_DEV_ROOT` to the package directory so `FileSystem` can read its migrations,
and put the session key in the environment (Platform 10.1). Start with a fresh development database; `createTable`
checks an existing table but does not alter it. `FileSystem` has no `mkdir`, so create the migration directory
with your operating system before starting the app (LR 15).

```sh
export FORTIS_DEV_ROOT="$PWD/examples/showcase/v0.4.0-shop"
export APP__SESSION_KEY='replace-with-at-least-32-random-bytes'
bin/fortis run examples/showcase/v0.4.0-shop
```

Without the required key, the checked entry module exits with status 1 before binding its port. That is how the
docset runs it. For a browser deployment set `APP__TLS_DIRECTORY` to a directory beneath the file authority containing
`server.pem` and `server.key`. The entry loads that identity with `Tls.load` and passes `tls:` to `Shop.run`,
as the [web-service chapter](web-service.md) explains (Platform 2.3, 8.2). The HTTP loopback tests below supply cookie
headers explicitly; they do not imply that an insecure browser deployment will retain Secure cookies.

## Drive the browser flow through the test client

Each test receives its own temporary `FileSystem` and loopback `Network` (LR 14). It writes the same migration
into its root, since there is no directory-creation operation, and checks that `migrate` returns 1 then 0.
The service uses `Shop.start`, with the same state and authenticator as `main`. `server.client()` follows
redirects by default; `withMaxRedirects(0)` exposes each 303 and its `Location` for assertions (Platform 4.6).

The tests carry the returned cookies and hidden token as a browser does. They check the cookie attributes,
tokenless and cross-site refusals before account creation, an invalid form's escaped values and omitted password,
a saved hostile name, the enum and quantity form, the identical failed-login pages, sign-out and session rotation.
A separate test follows the protected-page redirect to the login page without a declared `next` parameter
(Platform 4.2, 8.2). A third test checks credential failures and rotation independently.

```fortis
// accept
// file: showcase.shop/tests/browser.ft
import fortis.config { Config }
import fortis.host { Clock, Environment, FileSystem, Network, Path, Secret }
import fortis.http.client { Header, Response }
import showcase.shop.main { Account, Order, Shop, Store, cookieSessions, openDatabase }

class TestKeys {
  export sessionKey: Secret[String]
}

pure func cookie(response: Response, name: StringView) String {
  for header in response.headers {
    if header.value.startsWith(name) {
      for part in header.value.split(";") {
        return copy part
      }
    }
  }
  return ""
}

pure func token(cookieText: StringView) String => cookieText.replace("__Host-fortis-csrf=", "")

pure func form(cookies: StringView) List[Header] => List.of(Header.of("Cookie", cookies), Header.of("Content-Type", "application/x-www-form-urlencoded"))

test "shop: sign up, place orders, escaping, CSRF, sign out, sign in" (network: Network, environment: Environment, files: FileSystem, clock: Clock) {
  files.writeAll(Path.parse(".env") or fail, "APP__SESSION_KEY=0123456789abcdef0123456789abcdef\n") or fail
  files.writeAll(Path.parse("0001_orders_by_owner.sql") or fail, "CREATE INDEX orders_by_owner ON orders (owner);\nCREATE UNIQUE INDEX accounts_by_email ON accounts (email);\n") or fail
  let keys: TestKeys = Config.load(environment, files, List.of()) or fail
  let database = openDatabase(files, "shop.db") or fail
  let mut db = database.connect() or fail
  expect (database.migrate(files, ".") or fail) == 1
  expect (database.migrate(files, ".") or fail) == 0
  let sessions = cookieSessions(database, keys.sessionKey)
  let server = Shop.start(network, clock, authenticate: move sessions, state: Store.create(move database))
  let client = server.client().withMaxRedirects(0)

  let home = client.get("/")
  expect home.status == 200
  expect home.header("content-type") == "text/html; charset=utf-8"
  expect home.body.contains("<h1>Fortis shop</h1>")
  expect home.header("x-content-type-options") == "nosniff"

  let signUpPage = client.get("/signup")
  expect signUpPage.status == 200
  let csrf = cookie(signUpPage, "__Host-fortis-csrf=")
  expect signUpPage.body.contains("name=\"_csrf\" value=\"${token(csrf)}\"")
  let body = "email=ada%40example.com&name=%3Cscript%3E%22%27%26&password=correct+horse+battery"
  expect client.send("POST", "/signup", form(""), body).status == 403
  expect client.send("POST", "/signup", form(csrf), body).status == 403
  let crossSite = List.of(Header.of("Cookie", csrf), Header.of("Content-Type", "application/x-www-form-urlencoded"), Header.of("Sec-Fetch-Site", "cross-site"))
  expect client.send("POST", "/signup", crossSite, "${body}&_csrf=${token(csrf)}").status == 403
  expect Account.where(email: "ada@example.com").count(db) == 0
  let invalid = client.send("POST", "/signup", form(csrf), "email=a&name=%3Cscript%3E%22%27%26&password=never-redisplay-this&_csrf=${token(csrf)}")
  expect invalid.status == 200
  expect invalid.body.contains("Enter 3 to 254 characters")
  expect !invalid.body.contains("never-redisplay-this")
  expect invalid.body.contains("&lt;script&gt;&quot;&#39;&amp;")
  let signedUp = client.send("POST", "/signup", form(csrf), "${body}&_csrf=${token(csrf)}")
  expect signedUp.status == 303
  expect signedUp.header("location") == "/orders"
  let session = cookie(signedUp, "__Host-fortis-session=")
  expect session != ""
  for header in signedUp.headers {
    if header.value.startsWith("__Host-fortis-session=") {
      expect header.value.contains("HttpOnly")
      expect header.value.contains("Secure")
      expect header.value.contains("SameSite=Lax")
      expect header.value.contains("Path=/")
    }
  }

  let orders = client.send("GET", "/orders", List.of(Header.of("Cookie", session)), "")
  expect orders.status == 200
  expect orders.body.contains("&lt;script&gt;\"'&amp;")
  expect !orders.body.contains("<script>")
  let csrf2 = cookie(orders, "__Host-fortis-csrf=")
  let both = "${session}; ${csrf2}"
  let placed = client.send("POST", "/orders", form(both), "product=Tea&quantity=2&_csrf=${token(csrf2)}")
  expect placed.status == 303
  let listed = client.send("GET", "/orders", List.of(Header.of("Cookie", session)), "")
  expect listed.body.contains("<li>Tea: 2</li>")
  expect !listed.body.contains("<script>")
  let empty = client.send("POST", "/orders", form(both), "product=Tea&quantity=0&_csrf=${token(csrf2)}")
  expect empty.status == 200
  expect empty.body.contains("Enter a whole number from 1 to 20")
  let unknown = client.send("POST", "/orders", form(both), "product=Unknown&quantity=2&_csrf=${token(csrf2)}")
  expect unknown.status == 200
  expect unknown.body.contains("Choose Tea or Coffee or Cocoa")
  expect Order.where(quantity: 2).count(db) == 1

  let out = client.send("POST", "/logout", form(both), "_csrf=${token(csrf2)}")
  expect out.status == 303
  expect out.header("location") == "/"
  expect cookie(out, "__Host-fortis-session=") == "__Host-fortis-session="
  for header in out.headers {
    if header.value.startsWith("__Host-fortis-session=") {
      expect header.value.contains("Max-Age=0")
    }
  }
  expect client.send("GET", "/orders", List.of(Header.of("Cookie", session)), "").status == 303

  let loginPage = client.get("/login")
  let csrf3 = cookie(loginPage, "__Host-fortis-csrf=")
  let wrong = client.send("POST", "/login", form(csrf3), "email=ada%40example.com&password=wrong&_csrf=${token(csrf3)}")
  expect wrong.status == 200
  expect wrong.body.contains("don&#39;t match") || wrong.body.contains("don't match")
  let nobody = client.send("POST", "/login", form(csrf3), "email=nobody%40example.com&password=wrong&_csrf=${token(csrf3)}")
  expect nobody.status == 200
  expect nobody.body == wrong.body
  let back = client.send("POST", "/login", form(csrf3), "email=ada%40example.com&password=correct+horse+battery&_csrf=${token(csrf3)}")
  expect back.status == 303
  let again = cookie(back, "__Host-fortis-session=")
  expect again != session
  let mine = client.send("GET", "/orders", List.of(Header.of("Cookie", again)), "")
  expect mine.status == 200
  expect mine.body.contains("<li>Tea: 2</li>")
  let csrf4 = cookie(mine, "__Host-fortis-csrf=")
  let rotated = client.send("POST", "/login", form("${again}; ${csrf4}"), "email=ada%40example.com&password=correct+horse+battery&_csrf=${token(csrf4)}")
  expect rotated.status == 303
  let replacement = cookie(rotated, "__Host-fortis-session=")
  expect replacement != again
  expect client.send("GET", "/orders", List.of(Header.of("Cookie", again)), "").status == 303
  expect client.send("GET", "/orders", List.of(Header.of("Cookie", replacement)), "").status == 200
}

test "protected page redirects to a login page with no next parameter" (network: Network, environment: Environment, files: FileSystem, clock: Clock) {
  files.writeAll(Path.parse(".env") or fail, "APP__SESSION_KEY=0123456789abcdef0123456789abcdef\n") or fail
  files.writeAll(Path.parse("0001_orders_by_owner.sql") or fail, "CREATE INDEX orders_by_owner ON orders (owner);\nCREATE UNIQUE INDEX accounts_by_email ON accounts (email);\n") or fail
  let keys: TestKeys = Config.load(environment, files, List.of()) or fail
  let database = openDatabase(files, "shop.db") or fail
  let mut db = database.connect() or fail
  expect (database.migrate(files, ".") or fail) == 1
  expect (database.migrate(files, ".") or fail) == 0
  let sessions = cookieSessions(database, keys.sessionKey)
  let server = Shop.start(network, clock, authenticate: move sessions, state: Store.create(move database))
  let client = server.client().withMaxRedirects(0)

  let away = client.get("/orders")
  expect away.status == 303
  expect away.header("location") == "/login?next=%2Forders"
  expect client.get(away.header("location") ?? "").status == 200

}

test "password refusals share a page and sign-in rotates the cookie" (network: Network, environment: Environment, files: FileSystem, clock: Clock) {
  files.writeAll(Path.parse(".env") or fail, "APP__SESSION_KEY=0123456789abcdef0123456789abcdef\n") or fail
  files.writeAll(Path.parse("0001_orders_by_owner.sql") or fail, "CREATE INDEX orders_by_owner ON orders (owner);\nCREATE UNIQUE INDEX accounts_by_email ON accounts (email);\n") or fail
  let keys: TestKeys = Config.load(environment, files, List.of()) or fail
  let database = openDatabase(files, "shop.db") or fail
  let mut db = database.connect() or fail
  expect (database.migrate(files, ".") or fail) == 1
  expect (database.migrate(files, ".") or fail) == 0
  let sessions = cookieSessions(database, keys.sessionKey)
  let server = Shop.start(network, clock, authenticate: move sessions, state: Store.create(move database))
  let client = server.client().withMaxRedirects(0)

  let signup = client.get("/signup")
  let csrf = cookie(signup, "__Host-fortis-csrf=")
  let created = client.send("POST", "/signup", form(csrf), "email=ada%40example.com&name=Ada&password=correct+horse+battery&_csrf=${token(csrf)}")
  expect created.status == 303
  let session = cookie(created, "__Host-fortis-session=")
  let login = client.send("GET", "/login", List.of(Header.of("Cookie", session)), "")
  expect login.status == 200
  let csrf2 = cookie(login, "__Host-fortis-csrf=")
  let both = "${session}; ${csrf2}"
  let wrong = client.send("POST", "/login", form(both), "email=ada%40example.com&password=wrong&_csrf=${token(csrf2)}")
  let nobody = client.send("POST", "/login", form(both), "email=nobody%40example.com&password=wrong&_csrf=${token(csrf2)}")
  expect wrong.status == 200
  expect nobody.status == 200
  expect wrong.body == nobody.body
  expect wrong.body.contains("That email and password don't match.")
  expect !wrong.body.contains("value=\"wrong\"")
  let back = client.send("POST", "/login", form(both), "email=ada%40example.com&password=correct+horse+battery&_csrf=${token(csrf2)}")
  expect back.status == 303
  let rotated = cookie(back, "__Host-fortis-session=")
  expect rotated != session
  expect client.send("GET", "/orders", List.of(Header.of("Cookie", rotated)), "").status == 200
}
```

Run `bin/fortis test examples/showcase/v0.4.0-shop`, `fortisc test examples/showcase/v0.4.0-shop` and
`fortisc native examples/showcase/v0.4.0-shop --tests`. The [known limitations](known-limitations.md) describe
the remaining gaps; [v0.4.0 notes](../releases/v0.4.0.md) list the shipped scope and deferred work.
