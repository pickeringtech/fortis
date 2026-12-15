# Form field names

<!-- covers: LR 6.10, LR 6.13, LR 11.8, LR 16 -->

`E-FORM-001` refuses a `Shown[T]` field argument that is not a string literal naming a field of `T`
(Platform 4.1, PLAT-04-10; X-994). Write the declared field name in quotes. This lets the checker verify the
field before a request runs, and applies equally to `text`, `error` and `input`.

```fortis
// reject: E-FORM-001
import fortis.web.forms { Shown }
class Entry { name: String }
func label(shown: Shown[Entry], field: StringView) {
  discard shown.text(field) // reject: E-FORM-001
}
func main() {}
```

```fortis
// accept
import fortis.web.forms { Shown }
class Entry { name: String }
func label(shown: Shown[Entry]) {
  discard shown.text("name")
}
func main() {}
```

`E-HTTP-002` on a form parameter (Platform 4.1; LR 11.8) means it must be the only body-bound parameter of `POST`, `PUT` or `PATCH`,
and its class must have supported fields. The record names an unsupported field: use integers, strings and
their refinements, `Bool`, payload-free enums, `Secret[String]`, `Upload`, or one optional layer around those types.
`List[Upload]` is refused in this version: take one file per field. `Upload` is not `Decodable`, so as a JSON body,
query or path parameter, or a result, it is `E-HTTP-002` too.

A form whose class has an `Upload` or `Upload?` field binds `multipart/form-data` (Platform 4.2, Uploads; X-1408):
its HTML form needs `enctype="multipart/form-data"`, or the request is 415. `name` and `mediaType` are what the
browser sent, made safe but not trusted; check `detectedType()` when only some kinds of file will do, and never use
`name` as a path. Tests send files with `client.postForm(target, List.of(FormPart.text(...), FormPart.file(...)))`.
A handler serves a kept file back by returning `Download.of(bytes, mediaType:, name:)` from `fortis.http.server`: an
attachment with `nosniff` and a sandboxing policy, whose type is the files table's or `application/octet-stream`
(Platform 4.2, Downloads). `Download` is a result only; as a parameter or inside another type it is `E-HTTP-002`.

`E-HTTP-005` at `fileBytes` (Platform 4.1) means the endpoint binds no upload form, so the limit cannot apply. Remove
it, or bind a form with an `Upload` field.

```fortis
// reject: E-HTTP-005
import fortis.http.server { PublicApi, post }
@post("/count", limits: { fileBytes: 1048576 }) // reject: E-HTTP-005
export PublicApi func count(value: Int) Int => value
func main() {}
```

```fortis
// accept
import fortis.http.server { PublicApi, post }
import fortis.web.forms { Form, Upload }
export class Picture { picture: Upload }
@post("/pictures", limits: { bodyBytes: 10485760, fileBytes: 5242880 })
export PublicApi func add(form: Form[Picture]) Int => match form {
  Valid(entry) => entry.picture.size()
  Invalid(_) => 0
}
func main() {}
```

`E-TYP-040` for `LocalPath` (LR 6.13; Platform 4.1) means the checker could not prove the literal local. Use
`LocalPath.parse(text) or fail` for a runtime value, or correct the literal to start with one `/` and contain
no backslash or control character. The parse failure must be handled like any other fallible call.

`E-TYP-090` at `Sessions.cookie` means the caller type lacks `Identity` or `Codec` (Platform 8.2; X-1003).
Declare the application's caller `implements Identity` and derive or implement `Codec`, including exported
fields for a derived codec. A same-named interface from another module does not satisfy the kit's `Identity`.

`E-TYP-040` at `Session.start` (Platform 8.2; LR 16) means its argument is not the application's `caller:` type. Pass a value of
that type; a shared helper is checked against the entry application's head, including across package boundaries.
Where several heads share a module, their caller types must agree for a session start in it.

`E-TYP-040` at `Authenticators.of` (Platform 8.2; LR 16) means a session authenticator, or an adapter whose origin cannot be proved,
would be combined with another. Pass a session authenticator directly to `run(authenticate:)`. For API
credentials, construct the adapters with `ApiKeys.header`, `Bearer.token` or `Jwt.verifier`; immutable local
aliases and local factory returns keep this proof. Parameters, fields and mutable bindings do not prove it.

`Sessions.cookie` and `Authenticators.of` cannot be stored as function values (`E-TYP-040`): their additional
checks need the direct call (Platform 8.2; LR 16). Wrap that call in a lambda with typed parameters when a callback is needed.
