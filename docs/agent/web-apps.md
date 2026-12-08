# Web apps, by rule

<!-- covers: LR 3.8, LR 6.3, LR 6.13, LR 9.2, LR 11.8, LR 14, LR 16 -->
*Agent mode. Human mode: [Build web apps](../guide/web-apps.md). Source of truth: LR 3.8, LR 16.1 and
[Platform](../Fortis_Platform_Specification.md) 4, 5.3, 7.1, 7.3 and 8.2.*

Use [the complete shop](../../examples/showcase/v0.4.0-shop/). Its `main` loads configuration, opens SQLite,
creates the model and session tables, applies migrations, constructs one session authenticator and calls `run`.
The head names state, caller and every route. A handler uses `self`, `who` and `request` explicitly (LR 16).

## Blocks and pages

| Rule | Form and correction |
|---|---|
| LR 3.8 | Three or more backticks, `html`, text, same-length closing fence. Inline needs a space; multiline strips the closing margin. Holes are one non-fallible, non-suspending expression, evaluated once left to right. `html$$` changes the opener to `$${`. |
| LR 16.1 | Import `fortis.web.ssr`. Expected type supplies `Html[C]`; otherwise `Flow`, or `Body` with a form or Body hole. Only trusted elaboration and kit members construct Html; no arbitrary string or user constructor. |
| LR 16.1 | Phrasing converts to Flow, then Body. Items means li roots under ul/ol; Rows means tr roots under explicit table sections. No form or Body hole under a form. No fragment hole under a/button/label or directly in table/tr/select/dl. |
| LR 16.1 | Text holes accept scalars, strings, optionals, lists and fitting fragments. Null is empty; lists concatenate. Attribute holes accept scalar/string forms; whole unquoted values become double-quoted. Dynamic URL attributes take a whole SafeUrl. CsrfToken in text writes its hidden input. |
| LR 16.1 | Escape ampersand first, then angle brackets, NUL to U+FFFD and CR to `&#13;`; attributes also escape both quotes. Prefix an extra LF when pre/textarea/listing content begins with LF. |
| Platform 4.1, 4.2 | Return Page, Html[Body] or Html[Flow]. Page.html writes a document; null title is the head name. Page.redirect takes LocalPath and answers 303; status sets an HTML success status, failures maps declared failures to HTML status/code without payload. |
| Platform 4.1, 4.2 | LocalPath starts with exactly one slash and rejects controls, spaces, backslashes and malformed percent escapes. A proved literal converts; other text uses LocalPath.parse or fail. SafeUrl.parse accepts relative/http/https/mailto references. Parse before a block. |

| Refusal | Correction |
|---|---|
| E-SYN-010 (LR 3.8) | Add the tag or matching fence; an inline block closes on its opening line. |
| E-SYN-011 (LR 3.8) | Give each content line the exact closing margin. |
| E-SYN-012 (LR 3.8) | Use a lowercase tag, zero or at least two dollar signs, and an inline separator. |
| E-SYN-013 (LR 3.8) | Supply one expression; remove comments, newlines and backtick runs from the hole. Lengthen the mark for literal interpolation text. |
| E-EMB-001 (LR 3.8, LR 16.1) | Import SSR and use html; other bindings are not installed. |
| E-EMB-002 (LR 16.1) | Balance tags, remove duplicates, use the fixed inventory and obey every parent's content model. script/style are outside the inventory. |
| E-EMB-003 (LR 16.1) | Move a hole out of tag/attribute names, comments, event attributes or partial unquoted values into text or an ordinary whole attribute value. |
| E-EMB-004 (LR 16.1) | Supply a fitting scalar/string/fragment category, SafeUrl for a URL, Body for forms. Convert an enum to its display label explicitly. |

The checked refusal/correction pairs are in [embedded languages](embedded-languages.md) and the
[guide's URL example](../guide/web-apps.md#write-html-as-a-checked-expression).

## Forms, sessions and passwords

The [form field-name page](web-forms.md) retains the checked `E-FORM-001` correction pair and the
`E-HTTP-002`, `E-TYP-040` and `E-TYP-090` corrections for form shapes, paths and sessions (Platform 4.1, 8.2).

- `Form[T]` is the only body-bound parameter of POST/PUT/PATCH. T is a class with integer/string fields and
  refinements, Bool, payload-free enums, Secret[String], or one optional layer (Platform 4.1).
- Match `Valid(value)` / `Invalid(shown)`. Invalid keeps non-secret submitted text and one type-derived message
  per failed field. Duplicate declared keys invalidate that field; unknown keys are ignored. Optional absent/empty
  is null; a checkbox is true iff present. No submitted value enters an error message (Platform 4.2).
- `Shown[T].blank()`, `.text("field")`, `.error("field")`, `.input("field", label: ...)`: literal field names
  only, else E-FORM-001. Input emits labels, enum selects and accessible errors. Passwords are never re-shown
  (Platform 4.1, 4.2). There is no post-decoding Shown constructor or error setter (D-1261), while v0.5 accepts
  Secret[String<scalars: a..b>] at binding (D-1262 fixed).
- `Passwords.hash(secret)` returns PasswordHash; `hash.matches(secret)` verifies. Call
  `Passwords.dummyMatch(secret)` on unknown accounts and return the same page as a wrong password. Hashes use
  fixed scrypt parameters and store as PHC strings; login throttling uses the sign-in route's `limits.rate` (Platform 8.2).
- `Sessions.createTable(editable db)` creates/checks storage. `Sessions.cookie[C](database, key: secret,
  sessionLifetime: duration, loginPage: "/login")` requires Identity and Codec and goes directly to
  `run(authenticate:)`. Do not combine it in Authenticators.of (Platform 8.2).
- `auth:` names Authorisation[C]; `who: C` is available only after it grants access. Unauthenticated protected
  page GET/HEAD redirects to loginPage with a percent-encoded local next; the login page need not declare next.
  Other methods answer 401; failed authorisation answers 403 (Platform 4.2, 8.2).
- `request.session.start(caller) or fail` rotates; `end() or fail` revokes. Redirect after either: CsrfToken is a
  request snapshot, invalid for later requests after session changes (Platform 8.2).
- Pass `request.csrf` to every form renderer and place `${csrf}` inside its form. POST/PUT/PATCH/DELETE require
  a matching signed cookie and token field/header plus a same-origin metadata/origin check before the handler.
  A no-body sign-out endpoint accepts a form containing only `_csrf` (Platform 4.2, 8.2).
- Both cookies are HttpOnly, Secure, SameSite=Lax, Path=/. Use HTTPS for a browser. Behind a TLS-terminating proxy, list its CIDR in `trustedProxies:`
  to accept its scheme for the Origin check (D-1260 fixed; [production](production.md)).

## Migrations and tests

`database.migrate(files, directory) or fail` applies UTF-8 `NNNN_name.sql` files from 0001 without gaps.
Each file and ledger row commit in one BEGIN IMMEDIATE transaction. Changes or omissions in the applied prefix,
gaps and duplicate numbers fail MigrationMismatch; unreadable files or invalid SQL fail Unavailable; contention
fails Busy. Do not put transaction control, PRAGMA, ATTACH or ledger changes in SQL. Classification and backfills
move to v1.3 (Platform 5.3).

In tests, write the SQL into the test's isolated filesystem and migrate `"."`; FileSystem has no mkdir (LR 15).
Start the application on the provided loopback Network and use `server.client().withMaxRedirects(0)` to inspect
303 responses. Explicit Cookie headers let the HTTP test client exercise Secure cookie semantics without a
browser cookie jar. Test migration counts 1 then 0, refusal before mutation, escaping and password omission,
login redirect, equal credential-error pages, sign-out and rotation (LR 14; Platform 4.6, 8.2).
