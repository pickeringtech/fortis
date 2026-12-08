# A web form, from page to answer

The fields are a type, so the handler gets a valid booking or a form to show again. Whatever a guest types goes into the page as text.

`booking.ft`, from `docs/guide/web-apps.md#3`:

````fortis
import fortis.host { Network }
import fortis.http.client { Header }
import fortis.http.server { PublicApi, get, post }
import fortis.web.forms { Form, Shown }
import fortis.web.ssr { Body, Html, Page }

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

`fortis test booking.ft` runs its tests, and they pass.

Review notes:

1. **What may be sent**: A name of 1 to 40 characters, and 1 to 6 seats. The handler needs no checks of its own. (lines 7–10)
2. **HTML the checker reads**: The block is checked with the rest of the program. A mis-nested tag is an error, with a line number. (lines 12–19, 21–24)
3. **Labels and messages included**: `shown.input` writes the label, the field and what was wrong with it. (lines 15–16)
4. **Always text**: The test sends `<script>` as a name, and the page says `&lt;script&gt;`. (lines 22, 48–49)
5. **Valid, or shown again**: The `match` needs both cases, so the second one cannot be forgotten. (lines 31–34)
6. **Seven seats are refused**: The message comes from the type, `Int<1..6>`. (lines 51–52)

The chapter that teaches it: [Build web apps](/docs/guide/web-apps.md#one-form-end-to-end).
