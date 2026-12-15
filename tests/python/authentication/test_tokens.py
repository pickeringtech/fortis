"""v0.3 R19 (Platform 8.1, 8.2; X-887, X-926 to X-929): token, key and API-key checks over the table fortis-runtime's
`auth.rs` shares (tests/cases/auth/tokens.json): RFC 8032 and RFC 4231 vectors, and tokens signed by OpenSSL that are
valid, tampered, signed with another key, of another algorithm, expired, early or for another audience."""
import unittest

from support import forall, table_tests
from interpreter import auth


def check(test, data, expect):
    op = data["op"]
    if op == "token":
        status, value = auth.verify(data["token"], data["algorithm"], data["key"], data["issuer"], data["audience"], data["now"])
        test.assertEqual({status: value}, expect)
    elif op == "key":
        test.assertEqual(auth.check_key(data["algorithm"], data["key"]), expect)
    elif op == "signature":
        alg, key = data["algorithm"], bytes.fromhex(data["key"])
        material = auth.Key(alg, key)
        got = auth.verify_signature(material, bytes.fromhex(data["message"]), bytes.fromhex(data["signature"]))
        test.assertEqual(got, expect)
    elif op == "claim":
        test.assertEqual(auth.claim(data["payload"], data["claim"], data["kind"]), expect)
    elif op == "issued":
        from interpreter import issuers
        state, (keys, _) = issuers.key_set(200, None, data["keys"])
        test.assertEqual(state, "ok")
        status, value = auth.verify_issued(data["token"], lambda kid, alg: issuers.select(keys, kid, alg), data["issuer"],
                                           data["audience"], data["algorithms"], data["now"])
        test.assertEqual({status: value}, expect)
    elif op == "texts":
        test.assertEqual(auth.claim_texts(data["payload"], data["claim"]), expect)
    elif op == "scopes":
        test.assertEqual(auth.claim_scopes(data["payload"]), expect)
    elif op == "bearer":
        test.assertEqual(auth.bearer(data["header"]), expect)
    elif op == "same":
        test.assertEqual(auth.same_key(data["presented"], data["key"]), expect)
    else:
        test.fail(f"unknown op {op}")


class Tokens(unittest.TestCase):
    @forall(lambda rng: bytes(rng.randrange(256) for _ in range(rng.randrange(0, 40))))
    def test_base64url_round_trips(self, raw):
        import base64
        text = base64.urlsafe_b64encode(raw).decode().rstrip("=")
        self.assertEqual(auth.b64url(text), raw)

    @forall(lambda rng: "".join(rng.choice("ab.-_=+/ ") for _ in range(rng.randrange(0, 30))))
    def test_no_failure_names_more_than_a_code(self, token):
        status, value = auth.verify(token, "HS256", "k" * 32, None, None, 0)
        self.assertEqual(status, "fail")
        self.assertIn(value, auth.CODES)

    def test_a_secret_never_reaches_a_failure(self):
        key = "canary-signing-key-0123456789abcdef"
        for token in ("", "a.b.c", key, key + "." + key + "." + key):
            status, value = auth.verify(token, "HS256", key, "iss", "aud", 0)
            self.assertEqual(status, "fail")
            self.assertNotIn("canary", value)


table_tests(Tokens, "auth/tokens.json", check)


if __name__ == "__main__":
    unittest.main()
