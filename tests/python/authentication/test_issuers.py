"""Issuers for `fortis.security.issuers` (Platform 8.2; design-auth.md 0.2; X-1417): the URL rule, the discovery
document, the key set and its freshness and rotation, over the tables fortis-runtime's issuers.rs shares
(tests/cases/auth/discovery.json, jwks.json, rotation.json)."""
import threading
import time
import unittest

from support import table_tests
from interpreter import auth, issuers

META = issuers.Metadata("https://id.example", "https://id.example/keys")


def check_discovery(test, data, expect):
    op = data["op"]
    if op == "url":
        test.assertEqual(issuers.url_ok(data["url"], False), expect)
    elif op == "discovery_url":
        test.assertEqual(issuers.discovery_url(data["url"]), expect)
    elif op == "metadata":
        state, value = issuers.metadata(data["url"], data["status"], data["body"])
        if state != "ok":
            test.assertEqual({state: value}, expect)
            return
        got = {"issuer": value.issuer, "jwks_uri": value.jwks_uri, "authorization_endpoint": value.authorization_endpoint,
               "token_endpoint": value.token_endpoint, "end_session_endpoint": value.end_session_endpoint,
               "iss_parameter": value.iss_parameter}
        test.assertEqual({"ok": got}, expect)
    else:
        test.fail(f"unknown op {op}")


def check_keys(test, data, expect):
    state, value = issuers.key_set(data["status"], data["cache_control"], data["body"])
    if state != "ok":
        test.assertEqual({state: value}, expect)
        return
    keys, life = value
    test.assertEqual({"ok": {"keys": [[k.kid, k.kty, k.alg] for k in keys], "lifetime": life}}, expect)


def dummy(kids):
    return [issuers.Jwk(k, "RSA", None, (3, 65537)) for k in kids]


def token(kid):
    """A token whose header names `kid` (or no `kid`); `<malformed>` gives one whose header cannot be read."""
    import base64, json
    if kid == "<malformed>":
        return "not-a-token"
    header = {"alg": "RS256"} if kid is None else {"alg": "RS256", "kid": kid}
    return base64.urlsafe_b64encode(json.dumps(header).encode()).decode().rstrip("=") + ".e30.AA"


def check_rotation(test, data, expect):
    now = [0.0]
    answer = [None]
    fetched, warned = [], []

    def fetch():
        fetched.append(True)
        a = answer[0]
        if a is None:
            return issuers.Fetched(failure="test.unexpected_fetch")
        if "fail" in a:
            return issuers.Fetched(failure=a["fail"])
        return issuers.Fetched(keys=dummy(a["kids"]), lifetime=a["lifetime"])

    meta = issuers.Metadata("https://id.example", "https://id.example/keys")
    first = data["initial"]
    issuer = issuers.Issuer(meta, dummy(first["kids"]), 0.0, first["lifetime"], fetch, clock=lambda: now[0], warn=warned.append)
    got = []
    for s in data["steps"]:
        now[0] = float(s["at"])
        answer[0] = s.get("answer")
        fetched.clear()
        warned.clear()
        # a bearer token's refresh (`Tokens.refreshIssued`), so at most 8 KiB is read; `pad` lengthens the token
        result = issuer.refresh(token(s["kid"]) + "A" * s.get("pad", 0), auth.MAX_TOKEN)
        got.append({"fetched": bool(fetched), "result": result, "warned": warned[0] if warned else None,
                    "kids": [k.kid for k in issuer.keys]})
    test.assertEqual(got, expect)


class Issuers(unittest.TestCase):
    def test_no_record_or_failure_holds_a_token(self):
        warned = []
        meta = issuers.Metadata("https://id.example", "https://id.example/keys")
        issuer = issuers.Issuer(meta, dummy(["a"]), 0.0, 300, lambda: issuers.Fetched(failure="network.unreachable"),
                                clock=lambda: 10.0 ** 6, warn=warned.append)
        secret = token("canary-kid-0123456789")
        self.assertEqual(issuer.refresh(secret, auth.MAX_TOKEN), issuers.UNAVAILABLE)
        self.assertEqual(warned, ["network.unreachable"])

    def test_a_fetch_under_way_holds_up_no_check_of_a_held_key(self):
        """The fetch runs without the issuer's lock (D-3145): while one token's fetch is under way, a token whose key
        the set holds is refreshed and verified at once."""
        started, release = threading.Event(), threading.Event()

        def fetch():
            started.set()
            release.wait(10)
            return issuers.Fetched(keys=dummy(["a", "b"]), lifetime=3600)
        issuer = issuers.Issuer(META, dummy(["a"]), 0.0, 3600, fetch, clock=lambda: 10.0)
        fetching = threading.Thread(target=issuer.refresh, args=(token("b"), auth.MAX_TOKEN))
        fetching.start()
        self.assertTrue(started.wait(10))
        begun = time.monotonic()
        self.assertIsNone(issuer.refresh(token("a"), auth.MAX_TOKEN))
        self.assertEqual(issuer.verify(token("a"), "shop", ["RS256"], 0)[0], "fail")
        self.assertLess(time.monotonic() - begun, 1.0)
        self.assertTrue(fetching.is_alive())
        release.set()
        fetching.join(10)
        self.assertEqual([k.kid for k in issuer.keys], ["a", "b"])

    def test_one_fetch_at_a_time_and_a_token_it_may_serve_waits_for_it(self):
        """Single flight (D-3145): a second token whose `kid` the set lacks waits for the fetch under way and starts no
        other."""
        started, release = threading.Event(), threading.Event()
        fetches = []

        def fetch():
            fetches.append(1)
            started.set()
            release.wait(10)
            return issuers.Fetched(keys=dummy(["a", "b"]), lifetime=3600)
        issuer = issuers.Issuer(META, dummy(["a"]), 0.0, 3600, fetch, clock=lambda: 10.0)
        first = threading.Thread(target=issuer.refresh, args=(token("b"), auth.MAX_TOKEN))
        first.start()
        self.assertTrue(started.wait(10))
        results = []
        second = threading.Thread(target=lambda: results.append(issuer.refresh(token("b"), auth.MAX_TOKEN)))
        second.start()
        second.join(0.3)
        self.assertTrue(second.is_alive())
        release.set()
        first.join(10)
        second.join(10)
        self.assertEqual((len(fetches), results), (1, [None]))

    def test_the_kids_remembered_missing_are_bounded(self):
        """The kids a fetch did not find are remembered for UNKNOWN_KID_COOLDOWN, at most MISSING_MAX of them."""
        now = [0.0]
        issuer = issuers.Issuer(META, dummy(["a"]), 0.0, 86_400, lambda: issuers.Fetched(keys=dummy(["a"]), lifetime=86_400),
                                clock=lambda: now[0])
        for i in range(100):
            now[0] = 10.0 + i * issuers.UNKNOWN_KID_BACKOFF
            issuer.refresh(token(f"bogus-{i}"), auth.MAX_TOKEN)
            self.assertLessEqual(len(issuer.missing), issuers.MISSING_MAX)
        self.assertEqual(sorted(issuer.missing), sorted(f"bogus-{i}" for i in range(90, 100)))


class TestIssuerSigning(unittest.TestCase):
    """fortis.security.testing's signatures (interpreter/test_issuer.py): RS256 with the kit's fixed keys, which the
    verifier accepts and every backend makes alike, and Ed25519 by RFC 8032."""

    def test_rfc_8032_first_vector(self):
        from interpreter import test_issuer
        seed = bytes.fromhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        self.assertEqual(test_issuer.ed25519_public(seed).hex(), "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        self.assertEqual(test_issuer.ed25519_sign(seed, b"").hex(),
                         "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")

    def test_signatures_verify(self):
        from interpreter import auth, test_issuer
        rsa = test_issuer.rsa_key(test_issuer.fixed_keys()[0])
        n, e = int.from_bytes(auth.b64url(rsa.jwk["n"]), "big"), int.from_bytes(auth.b64url(rsa.jwk["e"]), "big")
        self.assertTrue(auth.rsa_pkcs1_verify(n, e, b"message", rsa.sign(b"message")))
        self.assertEqual(rsa.sign(b"message"), rsa.sign(b"message"))
        ed = test_issuer.ed_key(1)
        self.assertTrue(auth.ed25519_verify(auth.b64url(ed.jwk["x"]), b"message", ed.sign(b"message")))

    def test_the_fixed_keys_are_two_rsa_keys_of_2048_bits(self):
        from interpreter import test_issuer
        keys = test_issuer.fixed_keys()
        self.assertEqual([k["kid"] for k in keys], ["fortis-test-1", "fortis-test-2"])
        for k in keys:
            self.assertEqual(int.from_bytes(issuers.auth.b64url(k["n"]), "big").bit_length(), 2048)


table_tests(Issuers, "auth/discovery.json", check_discovery)
table_tests(Issuers, "auth/jwks.json", check_keys)
table_tests(Issuers, "auth/rotation.json", check_rotation)


if __name__ == "__main__":
    unittest.main()
