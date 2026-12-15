# Your first web service in ten minutes

<!-- covers: LR 4.6, LR 14, LR 16 -->
*Human mode. Agent mode: the package that `fortis new` writes has an `AGENTS.md` for your agent, and
[Web services, by rule](../agent/web-service.md) gives the rules of a service by ID. Source of truth: LR 16 and the
[Platform Specification](../Fortis_Platform_Specification.md), sections 2.3, 4 and 10.*

In ten minutes you will have a small web service of your own, which keeps notes and serves them as JSON. You will
start it, call it, change it while it runs, give it a new route and a test, and build it into one file that runs on a
server. You need Linux, or a Mac with Apple silicon, with Python 3.12 or later and `curl`; the build in step 7 also
needs Rust and a C compiler. Copy the code from the page as you go. Step 8, a container, is for when you have Docker:
it downloads Fortis's images the first time, which takes longer.

Every command on this page is run, and what it prints is compared with what the page shows, by
[tutorial_check.py](../../conformance/tools/tutorial_check.py), before any change to Fortis is merged.

## 1. Install Fortis

<!-- no-citation: installing the toolchain is not part of the language or its kits -->
<!-- tutorial: install -->
```sh
curl -fsSL https://fortis.picktech.co.uk/install.sh | sh
export PATH="$HOME/.fortis/bin:$PATH"
```

The first line downloads Fortis into `~/.fortis` and checks it. The second puts `fortis` on your `PATH` in this
terminal. The first prints the same line for you to add to the file that your shell reads as it starts, so that
`fortis` is there in every terminal.
[Install Fortis](../../install/README.md) says what the script does, and how to do the same by hand.

## 2. Start a web service

<!-- tutorial: run -->
```sh
fortis new notes --web
cd notes
```

```text
cd notes
fortis test .    # run its tests
fortis run .     # serve it at http://127.0.0.1:8080
```

`fortis new` made a folder, `notes`, that holds a package (LR 4.1): `project.yaml` names it, `src/main.ft` is the
service, `tests/service.ft` tests it, and `Dockerfile` puts it in a container. `AGENTS.md` tells an AI agent how to
work on it. Open `src/main.ft`. A client adds a note by sending JSON that fits this class:

<!-- tutorial: src/main.ft shows -->
```fortis
export class NewNote derive Codec {
  export text: String<scalars: 1..280>
}
```

`derive Codec` lets a `NewNote` be read from JSON and written as JSON, and `String<scalars: 1..280>` is a text of 1 to
280 characters. The route that takes it is a method of the class `Notes`, with an annotation that says which request
it answers (Platform 4.1):

<!-- tutorial: src/main.ft shows -->
```fortis
  @post("/notes", status: 201)
  export PublicApi try func add(self, note: NewNote) Note {
```

It answers `POST /notes`, with status 201 and the `Note` that it returns. `try` says that it can fail, and `PublicApi`
marks it as part of the service's public interface (LR 11.8). At the end of the file, `main` reads the settings and
serves the application (LR 4.6).

## 3. Run it and call it

Start the service:

<!-- tutorial: start -->
```sh
fortis run .
```

It checks the package, and then serves it on port 8080 of your own computer, where other computers cannot reach it
(Platform 2.3). It prints nothing until a request comes. In a second terminal, in the same folder, add a note and
read it back:

<!-- tutorial: run -->
```sh
curl -H 'Content-Type: application/json' -d '{"text": "Buy milk"}' localhost:8080/notes
curl localhost:8080/notes/1
```

```text
{"id":1,"text":"Buy milk"}
{"id":1,"text":"Buy milk"}
```

Ask for a note that is not there, and the answer has status 404 and the code of the error that `find` failed with:

<!-- tutorial: run -->
```sh
curl localhost:8080/notes/7
```

```text
{"type":"about:blank","title":"Not Found","status":404,"code":"notes.no_such_note","requestId":"7b1c2160357c1b0c9675b6c220c85138"}
```

The first terminal shows each request, with its status, the time that it took and its ID, which the answer carries
too:

<!-- tutorial: output -->
```text
access: POST /notes 201 in 0.002734387s [request f374b99c251c2e60845cd996ff68c31b]
access: GET /notes/{id} 200 in 0.001674221s [request 572362b5c175f26328c461c21eb0db69]
access: GET /notes/{id} 404 in 0.001481128s failed notes.no_such_note [request 7b1c2160357c1b0c9675b6c220c85138]
```

The service also answers `/health`, `/ready` and `/metrics`, for whatever runs it in production.

## 4. Change a handler, and see it start again

Stop the service: press Ctrl+C in the first terminal.

<!-- tutorial: stop -->

Start it with `--watch` this time, and it starts again each time that you save a change:

<!-- tutorial: start -->
```sh
fortis run --watch .
```

<!-- tutorial: output -->
```text
[09:14:44] check passed in 0.8 s; started; watching 3 files, Ctrl+C ends it
```

Now let `add` write a line to the log for each note that it adds. A function asks for what it needs as a parameter
(LR 11.6), and `request: RequestContext` gives a handler the request that it answers, with the request's log. In
`src/main.ft`, import `RequestContext`. This line:

<!-- tutorial: src/main.ft shows -->
```fortis
import fortis.http.server { PublicApi, get, operations, post }
```

becomes:

<!-- tutorial: src/main.ft becomes -->
```fortis
import fortis.http.server { PublicApi, RequestContext, get, operations, post }
```

Give `add` the parameter:

<!-- tutorial: src/main.ft shows -->
```fortis
  export PublicApi try func add(self, note: NewNote) Note {
```

<!-- tutorial: src/main.ft becomes -->
```fortis
  export PublicApi try func add(self, request: RequestContext, note: NewNote) Note {
```

and log the note before `add` returns it. These lines at its end:

<!-- tutorial: src/main.ft shows -->
```fortis
    guard.set(move notes)
    return added
```

become:

<!-- tutorial: src/main.ft becomes -->
```fortis
    guard.set(move notes)
    request.log.info("note added", id: added.id)
    return added
```

Save the file. The first terminal says that the change passed the checks and that the service started again:

<!-- tutorial: output -->
```text
[09:15:02] src/main.ft changed: check passed in 0.9 s; started again
```

It was started again, not changed as it ran, so the note that you added is gone with the rest of its memory. Add it
again:

<!-- tutorial: run -->
```sh
curl -H 'Content-Type: application/json' -d '{"text": "Buy milk"}' localhost:8080/notes
```

```text
{"id":1,"text":"Buy milk"}
```

and the first terminal shows the log line, with the request that it belongs to:

<!-- tutorial: output -->
```text
info: note added (id: 1) [request bc74028920aa2b52da00bdafe1f8b20c /notes]
access: POST /notes 201 in 0.00365565s [request bc74028920aa2b52da00bdafe1f8b20c]
```

If you save a mistake, the first terminal shows what the checker found, and the service that you had runs on until
you put it right.

## 5. Add a route with a typed JSON body

Let a client change a note's text, with `PUT /notes/1` and a JSON body. The body is a class, like `NewNote`. Below the
class `Note`:

<!-- tutorial: src/main.ft shows -->
```fortis
export class Note derive Codec {
  export id: Int<1..>
  export text: String
}
```

add this one:

<!-- tutorial: src/main.ft adds -->
```fortis
// What a client sends to change a note.
export class NoteChange derive Codec {
  export text: String<scalars: 1..280>
}
```

The route is another method of `Notes`. After the end of `find`:

<!-- tutorial: src/main.ft shows -->
```fortis
    let note = notes.get(id) or fail NoSuchNote(id: id)
    return copy note
  }
```

add:

<!-- tutorial: src/main.ft adds -->
```fortis
  @put("/notes/{id}", failures: { NoSuchNote: 404 })
  export PublicApi try func change(self, id: Int<1..>, change: NoteChange) Note {
    let guard = self.saved.lockBlocking() or fail
    let mut notes = guard.get()

    if !notes.containsKey(id) {
      fail NoSuchNote(id: id)
    }
    let changed = Note(id: id, text: copy change.text)
    notes.set(id, copy changed)

    guard.set(move notes)
    return changed
  }
```

`{id}` in the path is the parameter `id`, and `change` is read from the body (Platform 4.1). The notes are shared by
the requests, so `lockBlocking` takes them for this request alone, and `guard.set` puts them back changed. `copy`
says that the new note has a copy of the text, not the body's own (LR 7), and `failures:` answers `NoSuchNote` with
status 404. Import `put` beside `post`:

<!-- tutorial: src/main.ft shows -->
```fortis
import fortis.http.server { PublicApi, RequestContext, get, operations, post }
```

<!-- tutorial: src/main.ft becomes -->
```fortis
import fortis.http.server { PublicApi, RequestContext, get, operations, post, put }
```

and add the route to the application, which serves only the routes that it names:

<!-- tutorial: src/main.ft shows -->
```fortis
  routes: [Notes.add, Notes.find, operations]
```

<!-- tutorial: src/main.ft becomes -->
```fortis
  routes: [Notes.add, Notes.find, Notes.change, operations]
```

Save, and the service starts again:

<!-- tutorial: output -->
```text
[09:16:31] src/main.ft changed: check passed in 1.0 s; started again
```

Add a note, change it and read it:

<!-- tutorial: run -->
```sh
curl -H 'Content-Type: application/json' -d '{"text": "Buy milk"}' localhost:8080/notes
curl -X PUT -H 'Content-Type: application/json' -d '{"text": "Buy oat milk"}' localhost:8080/notes/1
curl localhost:8080/notes/1
```

```text
{"id":1,"text":"Buy milk"}
{"id":1,"text":"Buy oat milk"}
{"id":1,"text":"Buy oat milk"}
```

A body that does not fit the class never reaches `change`. Its answer has status 422 and says which rule it broke
(Platform 4.2):

<!-- tutorial: run -->
```sh
curl -X PUT -H 'Content-Type: application/json' -d '{"text": ""}' localhost:8080/notes/1
```

```text
{"type":"about:blank","title":"Unprocessable Content","status":422,"code":"refinement.out_of_range","requestId":"4867b2a07f2028f2513ab9ab0e80f77b","parameter":"change"}
```

The first terminal's last line says the same:

<!-- tutorial: output -->
```text
…
access: PUT /notes/{id} 422 in 0.000622211s failed refinement.out_of_range [request 4867b2a07f2028f2513ab9ab0e80f77b]
```

## 6. Test it

The tests are in `tests/service.ft` (LR 14). Each one starts the service on a port of its own and sends it real
requests. Add one for the new route at the end of the file, after the last one:

<!-- tutorial: tests/service.ft shows -->
```fortis
  expect server.client().get("/health").status == 200
}
```

<!-- tutorial: tests/service.ft adds -->
```fortis
test "a note's text is changed" (network: Network) {
  let server = NotesService.start(network, state: Notes.create())
  let client = server.client()

  discard client.post("/notes", json: "{\"text\":\"Buy milk\"}")
  let changed = client.put("/notes/1", json: "{\"text\":\"Buy oat milk\"}")
  expect changed.status == 200
  expect client.get("/notes/1").body == changed.body
}
```

Save it, and run the tests in the second terminal:

<!-- tutorial: run -->
```sh
fortis test .
```

```text
…
PASS a note's text is changed
tests.service: 5 passed, 0 failed
5 passed, 0 failed
```

Each test's requests are in the log above its `PASS`. `fortis test --watch .` runs the tests again each time that you
save. Then stop the service in the first terminal with Ctrl+C.

<!-- tutorial: stop -->

## 7. Build one executable

<!-- tutorial: run -->
```sh
fortis build . --out build/notes
```

```text
built build/notes for …
```

The production compiler turns the package into Rust, and Rust compiles it (LR C); if Rust or a C compiler is missing,
it says which. The first build compiles the parts of the runtime that a web service needs, which takes a minute or
two; later builds take seconds. `build/notes` is the whole service, and needs no Fortis and no Python to run:

<!-- tutorial: start -->
```sh
./build/notes
```

<!-- tutorial: run -->
```sh
curl -H 'Content-Type: application/json' -d '{"text": "Buy milk"}' localhost:8080/notes
```

```text
{"id":1,"text":"Buy milk"}
```

<!-- tutorial: output -->
```text
info: note added (id: 1) [request 3d1f0a9be8e24c6f93a1d2b7c4e5f601 /notes]
access: POST /notes 201 in 0.000412093s [request 3d1f0a9be8e24c6f93a1d2b7c4e5f601]
```

Stop it with Ctrl+C.

<!-- tutorial: stop -->

## 8. Put it in a container

With Docker, build the image and run it:

<!-- tutorial: container -->
```sh
docker build -t notes .
docker run --rm -p 8080:8080 notes
```

The `Dockerfile` runs the tests and builds the executable in Fortis's own image, then copies the executable alone
into a small image to run it. It sets `APP__ADDRESS=0.0.0.0`, because a container's port is reached from outside the
container, and 127.0.0.1 is reached only from inside. Every setting of the class `Settings` in `src/main.ft` can be
given this way: `APP__PORT=9000` serves on port 9000 (Platform 10.1).

## Next

<!-- no-citation: a list of the pages to read next -->
- [Build a web service](web-service.md) takes a larger service further: configuration and secrets, who may call
  what, logs and metrics.
- [A tour of Fortis](tour.md) explains the language from the beginning.
- [Set up your editor](editors.md), so that it shows what the checker finds as you type.
