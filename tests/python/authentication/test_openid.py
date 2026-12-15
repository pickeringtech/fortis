"""OpenID Connect sign-in (Platform 8.4; design-auth.md 1.3; X-1418): every step of a sign-in's return refused once
and passed once, over the table fortis-runtime's openid.rs shares (tests/cases/auth/openid.json). The harness plays the
issuer: it reads `begin`'s redirect, signs the row's ID token with the kit's first fixed test key at test time, and its
token endpoint checks the code, the PKCE verifier, the redirect URI and the client's authentication as an issuer does.
A row's `metadata` is laid over the issuer's document (`https://id.example`, its endpoints under it), a null member
removed; its `issuer` member, when given, is the issuer's URL too. `OpenIdProvider.create`'s refusals and choices are
the second shared table, tests/cases/auth/openid_setup.json."""
import base64
import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit

from support import table_tests
from interpreter import auth, http_client, issuers, openid, test_issuer
from interpreter import data as datakit

ISS = "https://id.example"
NOW = 1800000000
SECRET = "client-secret-0123456789"
CODE = "code-0123456789"
KEYS = test_issuer.fixed_keys()
SIGNER = test_issuer.rsa_key(KEYS[0])
OTHER = test_issuer.rsa_key(KEYS[1])


def issuer_for(extra):
    doc = {"issuer": ISS, "jwks_uri": ISS + "/keys", "authorization_endpoint": ISS + "/authorize",
           "token_endpoint": ISS + "/token", "end_session_endpoint": ISS + "/logout"}
    doc.update(extra)
    doc = {k: v for k, v in doc.items() if v is not None}
    _, meta = issuers.metadata(doc["issuer"], 200, json.dumps(doc))
    _, (keys, life) = issuers.key_set(200, None, json.dumps({"keys": [SIGNER.jwk]}))
    return issuers.Issuer(meta, keys, 0.0, life, lambda: issuers.Fetched(failure="test.no_fetch"), clock=lambda: 0.0)


def fill(value, slots):
    if isinstance(value, str) and value in slots:
        return slots[value]
    if isinstance(value, dict):
        return {k: fill(v, slots) for k, v in value.items()}
    if isinstance(value, list):
        return [fill(v, slots) for v in value]
    return value


def id_token(spec, slots):
    header, claims = fill(spec["header"], slots), fill(spec["claims"], slots)
    signing = test_issuer.b64u(json.dumps(header, separators=(",", ":")).encode()) + "." + \
        test_issuer.b64u(json.dumps(claims, separators=(",", ":")).encode())
    if header.get("alg") == "none":
        return signing + "."
    if header.get("alg") != "RS256":
        return signing + ".AA"
    key = SIGNER if spec["key"] == "test" else OTHER
    return signing + "." + test_issuer.b64u(key.sign(signing.encode("ascii")))


def check(test, row, expect):
    tmp = tempfile.TemporaryDirectory()
    test.addCleanup(tmp.cleanup)
    db = datakit.open(str(Path(tmp.name) / "flows.db"))
    conn = db.connect()
    conn.execute(openid.TABLE, [])
    conn.close()
    issuer = issuer_for(row["metadata"])
    handle = issuers.register(issuer)
    settings = http_client.Settings()
    pv, b, r, t = row["provider"], row["begin"], row["return"], row["token"]
    provider = openid.create(handle, settings, db, pv["client_id"], SECRET, pv["site"], pv["scopes"], pv["algorithms"])
    begun_by = provider if "client_id" not in b else openid.create(handle, settings, db, b["client_id"], SECRET, pv["site"], pv["scopes"], pv["algorithms"])
    kept = "K" * 43
    location, set_cookie = openid.begin(begun_by, [f"{openid.BINDING}={kept}"] if b["binding"] == "kept" else [], b["session"],
                                        b["return_to"], b["next"], NOW + b["at"])
    # the binding cookie is set every time, its Max-Age this flow's, and keeps the value the browser has (D-3146)
    test.assertTrue(set_cookie.endswith("; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=600"))
    binding = set_cookie.split(";", 1)[0].split("=", 1)[1]
    if b["binding"] == "kept":
        test.assertEqual(binding, kept)
    split = urlsplit(location)
    test.assertEqual(f"{split.scheme}://{split.netloc}{split.path}", ISS + "/authorize")
    q = dict(parse_qsl(split.query))
    test.assertEqual({k: q[k] for k in ("response_type", "client_id", "redirect_uri", "scope", "code_challenge_method")},
                     {"response_type": "code", "client_id": b.get("client_id", pv["client_id"]), "redirect_uri": pv["site"] + b["return_to"],
                      "scope": " ".join(pv["scopes"]), "code_challenge_method": "S256"})
    for k in ("state", "nonce", "code_challenge"):
        test.assertRegex(q[k], r"^[A-Za-z0-9_-]{43}$")
    now = NOW + r["at"]
    slots = {"$state": q["state"], "$code": CODE, "$iss": issuer.meta.issuer, "$other_state": openid.draw(), "$kid": SIGNER.kid,
             "$nonce": q["nonce"], "$now": now, "$exp": now + 3600, "$past": now - 3600, "$future": now + 3600}
    query = [(k, fill(v, slots)) for k, v in r["query"]]
    cookies = {"same": [f"{openid.BINDING}={binding}"], "other": [f"{openid.BINDING}={'O' * 43}"], "none": [],
               "two": [f"{openid.BINDING}={binding}; {openid.BINDING}={binding}"]}[r["binding"]]
    post = "client_secret_post" in (row["metadata"].get("token_endpoint_auth_methods_supported") or []) and \
        "client_secret_basic" not in row["metadata"].get("token_endpoint_auth_methods_supported")

    def exchange(form, headers):
        fields = dict(parse_qsl(form, keep_blank_values=True))
        verifier = fields.get("code_verifier", "")
        challenge = test_issuer.b64u(hashlib.sha256(verifier.encode()).digest())
        auth_header = http_client.header(headers, "authorization")
        if post:
            client_ok = auth_header is None and fields.get("client_id") == pv["client_id"] and fields.get("client_secret") == SECRET
        else:
            expected = base64.b64encode(f"{pv['client_id']}:{SECRET}".encode()).decode()
            client_ok = auth_header == "Basic " + expected and "client_secret" not in fields
        if (fields.get("grant_type") != "authorization_code" or fields.get("code") != CODE or challenge != q["code_challenge"]
                or fields.get("redirect_uri") != pv["site"] + b["return_to"] or not client_ok):
            return 400, '{"error":"invalid_grant"}'
        body = {"access_token": "access-0123", "token_type": t["token_type"], "id_token": id_token(t, slots), "expires_in": 3600}
        for k, v in t["extra"].items():
            if v is None:
                body.pop(k, None)
            else:
                body[k] = v
        return t["status"], json.dumps(body)

    def outcome():
        try:
            got = openid.complete(provider, query, r["path"], cookies, r["session"], now, exchange)
        except openid.Refusal as e:
            return {"cancelled": e.reason} if e.code == openid.CANCELLED else {"failed": e.reason}
        return {"ok": {"issuer": got.issuer, "subject": got.subject, "next": got.next, "email": openid.verified_email(got.payload)}}

    if r["replay"]:
        test.assertIn("ok", outcome())
    test.assertEqual(outcome(), expect)


class OpenId(unittest.TestCase):
    def test_a_return_comes_back_to_all_of_its_redirect_uri(self):
        """D-3146: the route, and each key of the redirect URI's own query with exactly its values, which the issuer
        keeps while it appends its own (RFC 6749 3.1.2); fortis-runtime's openid.rs has the same cases."""
        uri = "https://shop.test/done?from=menu&tab=2"
        self.assertTrue(openid.returns_to(uri, "https://shop.test", "/done", [("code", "c"), ("tab", "2"), ("from", "menu"), ("state", "s")]))
        self.assertFalse(openid.returns_to(uri, "https://shop.test", "/done", [("from", "menu"), ("code", "c")]))
        self.assertFalse(openid.returns_to(uri, "https://shop.test", "/done", [("from", "menu"), ("from", "menu"), ("tab", "2")]))
        self.assertFalse(openid.returns_to(uri, "https://shop.test", "/other", [("from", "menu"), ("tab", "2")]))
        self.assertTrue(openid.returns_to("https://shop.test/done?q=a%20b", "https://shop.test", "/done", [("q", "a b")]))
        self.assertTrue(openid.returns_to("https://shop.test/done", "https://shop.test", "/done", [("session_state", "x")]))
        self.assertFalse(openid.returns_to("https://shop.test/done?q=%zz", "https://shop.test", "/done", [("q", "%zz")]))

    def test_sign_out_at_the_issuer_and_without(self):
        db = None
        issuer = issuer_for({})
        p = openid.create(issuers.register(issuer), http_client.Settings(), db, "shop", SECRET, "https://shop.test", ["openid"], ["RS256"])
        self.assertEqual(openid.sign_out(p, "/"), ISS + "/logout?client_id=shop&post_logout_redirect_uri=https%3A%2F%2Fshop.test%2F")
        p.issuer.meta.end_session_endpoint = None
        self.assertEqual(openid.sign_out(p, "/bye"), "/bye")
        # a path's non-ASCII characters are percent-encoded, as `Page.redirect`'s are (Platform 4.2; D-2873)
        self.assertEqual(openid.sign_out(p, "/привет"), "/%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82")

    def test_the_flows_stay_in_a_sqlite_database(self):
        # D-3035: on a PostgreSQL database (X-1407) the table, `begin` and `complete` fail `data.unavailable` before a
        # connection is made, as fortis-runtime's data/openid.rs does
        class Postgres:
            engine = datakit.POSTGRES

            def connect(self):
                raise AssertionError("connected")

            def execute(self, sql, params):
                raise AssertionError("executed")
        p = openid.create(issuers.register(issuer_for({})), http_client.Settings(), Postgres(), "shop", SECRET, "https://shop.test",
                          ["openid"], ["RS256"])
        for call in (lambda: openid.create_table(Postgres()), lambda: openid.begin(p, [], None, "/back", None, NOW),
                     lambda: openid.transact(Postgres(), lambda conn: None)):
            with self.assertRaises(datakit.DataError) as e:
                call()
            self.assertEqual((e.exception.kind, e.exception.detail), ("Unavailable", openid.SQLITE_ONLY))



def check_setup(test, row, expect):
    """`OpenIdProvider.create` over tests/cases/auth/openid_setup.json: the client authentication and the ID token's
    algorithms it settles on, or its refusal (`auth.client`, or `network.not_allowed` with the host when the client's
    egress list, `hosts`, leaves out the token endpoint's)."""
    from interpreter import egress
    handle = issuers.register(issuer_for(row["metadata"]))
    settings = http_client.Settings() if row["hosts"] is None else http_client.Settings(hosts=egress.narrow(None, row["hosts"]))
    try:
        p = openid.create(handle, settings, None, row["client_id"], SECRET, row["site"], row["scopes"], row["algorithms"])
    except openid.Refusal as e:
        got = {"refused": {"code": e.code, "payload": e.payload}}
    else:
        got = {"ok": {"basic": p.basic, "algorithms": p.algorithms}}
    test.assertEqual(got, expect)


class OpenIdSetup(unittest.TestCase):
    pass


table_tests(OpenId, "auth/openid.json", check)
table_tests(OpenIdSetup, "auth/openid_setup.json", check_setup)


if __name__ == "__main__":
    unittest.main()
