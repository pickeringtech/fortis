"""`fortis.security.testing`'s local issuer (design-auth.md 0.6; X-1417, for review): an OpenID Connect issuer on the
test's loopback network, serving its discovery document and its key set, and signing a test's tokens. fortis-runtime's
`test_issuer.rs` is the VM's and native code's peer; both sign RS256 with the kit's two fixed test keys
(library/fortis/security/testing-keys.json), deterministically, so every backend's tokens for the same claims at the
same time are the same bytes. EdDSA signs with a key made for the issuer.

Python's standard library signs nothing, so RSA PKCS #1 v1.5 signing is `pow(m, d, n)` (RFC 8017 8.2.1) and Ed25519
signing is RFC 8032 5.1.6 over interpreter/auth.py's point arithmetic. Neither is constant time, which is harmless here:
the keys are published test keys, and nothing outside a test reaches this module.
"""
from __future__ import annotations

import base64
import hashlib
import json
import os
import secrets
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Dict, List, Optional
from urllib.parse import parse_qsl, quote, urlsplit

from interpreter import auth

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
KEYS_FILE = os.path.join(ROOT, "library", "fortis", "security", "testing-keys.json")


def b64u(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).decode().rstrip("=")


def fixed_keys() -> List[dict]:
    with open(KEYS_FILE, encoding="utf-8") as fh:
        return json.load(fh)["keys"]


def rsa_sign(n: int, d: int, message: bytes) -> bytes:
    """RSASSA-PKCS1-v1_5 with SHA-256 (RFC 8017 8.2.1), as ring's RSA_PKCS1_SHA256 signs."""
    k = (n.bit_length() + 7) // 8
    t = auth.SHA256_INFO + hashlib.sha256(message).digest()
    em = b"\x00\x01" + b"\xff" * (k - len(t) - 3) + b"\x00" + t
    return pow(int.from_bytes(em, "big"), d, n).to_bytes(k, "big")


def ed25519_public(seed: bytes) -> bytes:
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little") & ((1 << 254) - 8) | (1 << 254)
    return auth.ed_encode(auth.ed_mul(a, auth.ED_B))


def ed25519_sign(seed: bytes, message: bytes) -> bytes:
    """Ed25519 (RFC 8032 5.1.6)."""
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little") & ((1 << 254) - 8) | (1 << 254)
    public = auth.ed_encode(auth.ed_mul(a, auth.ED_B))
    r = int.from_bytes(hashlib.sha512(h[32:] + message).digest(), "little") % auth.ED_L
    big_r = auth.ed_encode(auth.ed_mul(r, auth.ED_B))
    k = int.from_bytes(hashlib.sha512(big_r + public + message).digest(), "little") % auth.ED_L
    return big_r + ((r + k * a) % auth.ED_L).to_bytes(32, "little")


class SigningKey:
    """One of the issuer's keys: its `kid`, its JWK and how it signs."""

    def __init__(self, kid: str, algorithm: str, jwk: dict, sign):
        self.kid, self.algorithm, self.jwk, self.sign = kid, algorithm, jwk, sign


def rsa_key(entry: dict) -> SigningKey:
    n = int.from_bytes(auth.b64url(entry["n"]), "big")
    d = int.from_bytes(auth.b64url(entry["d"]), "big")
    jwk = {"kty": "RSA", "kid": entry["kid"], "use": "sig", "alg": "RS256", "n": entry["n"], "e": entry["e"]}
    return SigningKey(entry["kid"], "RS256", jwk, lambda m: rsa_sign(n, d, m))


def ed_key(index: int) -> SigningKey:
    seed = secrets.token_bytes(32)
    kid = f"fortis-test-ed-{index}"
    jwk = {"kty": "OKP", "crv": "Ed25519", "kid": kid, "use": "sig", "alg": "EdDSA", "x": b64u(ed25519_public(seed))}
    return SigningKey(kid, "EdDSA", jwk, lambda m: ed25519_sign(seed, m))


def claims_of(subject: str, audience: Optional[str]) -> str:
    out = {"sub": subject}
    if audience is not None:
        out["aud"] = audience
    return json.dumps(out, separators=(",", ":"), ensure_ascii=False)


def with_claim(claims: str, name: str, value) -> str:
    """The claims' JSON text with `name` set to `value`: a claim already there keeps its place."""
    out = json.loads(claims)
    out[name] = value
    return json.dumps(out, separators=(",", ":"), ensure_ascii=False)


# the algorithms a test issuer signs with: RS256 with the kit's fixed keys, EdDSA with keys made for it; any other is
# refused `auth.algorithm` by `TestIssuer.start` on every backend (D-2874)
SIGNS_WITH = ("RS256", "EdDSA")


class TestIssuer:
    """A running local issuer: its URL, its keys (the published ones and the one it signs with) and its server."""

    def __init__(self, algorithm: str, now):
        self.algorithm, self.now = algorithm, now
        self.lock = threading.Lock()
        if algorithm == "RS256":
            self.keys = [rsa_key(k) for k in fixed_keys()]
        else:
            self.keys = [ed_key(1), ed_key(2)]
        self.current, self.published = 0, 1
        # the browser side (design-auth 0.6; X-1418): who `signIn` approves next, or a decline, and the codes issued
        self.user: Optional[str] = None
        self.declines = False
        self.codes: Dict[str, dict] = {}
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), self.handler())
        self.server.daemon_threads = True
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.thread = threading.Thread(target=self.server.serve_forever, name="fortis-test-issuer", daemon=True)
        self.thread.start()

    def metadata(self) -> dict:
        return {"issuer": self.url, "jwks_uri": self.url + "/keys", "authorization_endpoint": self.url + "/authorize",
                "token_endpoint": self.url + "/token", "end_session_endpoint": self.url + "/logout",
                "id_token_signing_alg_values_supported": [self.algorithm], "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
                "authorization_response_iss_parameter_supported": True, "response_types_supported": ["code"],
                "subject_types_supported": ["public"]}

    def key_set(self) -> dict:
        with self.lock:
            return {"keys": [k.jwk for k in self.keys[:self.published]]}

    def token(self, claims: str, lifetime_s: int) -> str:
        """A compact JWS of `claims`, `iss`, `iat` and `exp` filled in when the claims do not name them."""
        now = self.now()
        payload = {"iss": self.url, "iat": now, "exp": now + lifetime_s}
        payload.update(json.loads(claims))
        with self.lock:
            key = self.keys[self.current]
        header = {"alg": key.algorithm, "kid": key.kid, "typ": "JWT"}
        signing = b64u(json.dumps(header, separators=(",", ":")).encode()) + "." + b64u(json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode("utf-8"))
        return signing + "." + b64u(key.sign(signing.encode("ascii")))

    def authorize(self, query: str) -> str:
        """The answer `/authorize` gives: where it sends the browser back, with a code, `state` and `iss`, or with
        `error=access_denied` when the person declines. It approves at once as the user `signIn` names."""
        q = dict(parse_qsl(query, keep_blank_values=True))
        back = q.get("redirect_uri", "")
        state = q.get("state", "")
        tail = f"state={quote(state, safe='')}&iss={quote(self.url, safe='')}"
        joiner = "&" if "?" in back else "?"
        with self.lock:
            if self.declines or self.user is None:
                return back + joiner + "error=access_denied&" + tail
            code = secrets.token_urlsafe(24)
            self.codes[code] = {"user": self.user, "client_id": q.get("client_id", ""), "redirect_uri": back,
                                "challenge": q.get("code_challenge", ""), "nonce": q.get("nonce"), "at": self.now()}
        return back + joiner + f"code={quote(code, safe='')}&" + tail

    def exchange(self, form: str, authorization: Optional[str]):
        """`/token`'s answer (status, document): the code once and within 60 seconds of the test's clock, the PKCE
        verifier against its challenge, the redirect URI against the authorisation request's, and a client that
        authenticated (any client ID and secret)."""
        f = dict(parse_qsl(form, keep_blank_values=True))
        with self.lock:
            grant = self.codes.pop(f.get("code", ""), None)
        if f.get("grant_type") != "authorization_code" or grant is None or self.now() > grant["at"] + 60:
            return 400, {"error": "invalid_grant"}
        challenge = b64u(hashlib.sha256(f.get("code_verifier", "").encode("ascii", "replace")).digest())
        if challenge != grant["challenge"] or f.get("redirect_uri") != grant["redirect_uri"]:
            return 400, {"error": "invalid_grant"}
        basic = (authorization or "").startswith("Basic ")
        if not basic and not (f.get("client_id") and f.get("client_secret")):
            return 401, {"error": "invalid_client"}
        claims = json.loads(grant["user"])
        claims.setdefault("aud", grant["client_id"])
        if grant["nonce"] is not None:
            claims["nonce"] = grant["nonce"]
        token = self.token(json.dumps(claims), 3600)
        return 200, {"access_token": secrets.token_urlsafe(24), "token_type": "Bearer", "id_token": token, "expires_in": 3600}

    def rotate(self):
        """Signs with the next key from now on; the earlier key stays published."""
        with self.lock:
            self.current = (self.current + 1) % len(self.keys)
            self.published = max(self.published, self.current + 1)

    def stop(self):
        self.server.shutdown()
        self.server.server_close()

    def handler(self):
        issuer = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):              # a test's issuer writes nothing of its own
                pass

            def answer(self, status: int, doc):
                body = json.dumps(doc, separators=(",", ":")).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(body)

            def redirect(self, location: str):
                self.send_response(303)
                self.send_header("Location", location)
                self.send_header("Content-Length", "0")
                self.send_header("Connection", "close")
                self.end_headers()

            def do_GET(self):
                path, _, query = self.path.partition("?")
                if path == "/.well-known/openid-configuration":
                    self.answer(200, issuer.metadata())
                elif path == "/keys":
                    self.answer(200, issuer.key_set())
                elif path == "/authorize":
                    self.redirect(issuer.authorize(query))
                elif path == "/logout":
                    back = dict(parse_qsl(query)).get("post_logout_redirect_uri")
                    if back:
                        self.redirect(back)
                    else:
                        self.answer(200, {})
                else:
                    self.answer(404, {"error": "not_found"})

            def do_POST(self):
                length = int(self.headers.get("Content-Length") or 0)
                form = self.rfile.read(length).decode("utf-8", "replace")
                if self.path.split("?", 1)[0] == "/token":
                    self.answer(*issuer.exchange(form, self.headers.get("Authorization")))
                else:
                    self.answer(404, {"error": "not_found"})

        return Handler


_RUNNING: Dict[str, TestIssuer] = {}
_LOCK = threading.Lock()


def start(algorithm: str, now) -> tuple:
    """(handle, url) of a new local issuer; `now` reads the test's clock in whole seconds."""
    issuer = TestIssuer(algorithm, now)
    handle = secrets.token_hex(16)
    with _LOCK:
        _RUNNING[handle] = issuer
    return handle, issuer.url


def running(handle: str) -> TestIssuer:
    with _LOCK:
        return _RUNNING[handle]


def stop(handle: str):
    with _LOCK:
        issuer = _RUNNING.pop(handle, None)
    if issuer is not None:
        issuer.stop()


def cookies_of(headers) -> List[str]:
    """The `name=value` of each cookie a response sets."""
    return [v.split(";", 1)[0].strip() for k, v in headers if k.lower() == "set-cookie" and "=" in v.split(";", 1)[0]]


def sign_in(handle: str, request, start: str, user: Optional[str]):
    """Plays a browser through a sign-in, as `user` (claims' JSON) or declining (None): `GET start` through the
    application's client with no redirect followed; the issuer's answer to the authorisation request it redirects to;
    the return to the application, by its path and query, with the cookies it set. `request(method, target,
    headers)` sends through the client; the application's last response."""
    issuer = running(handle)
    with issuer.lock:
        issuer.user, issuer.declines = user, user is None
    status, headers, body = request("GET", start, [])
    location = next((v for k, v in headers if k.lower() == "location"), None)
    if status != 303 or location is None or not location.startswith(issuer.url + "/authorize"):
        return status, headers, body
    back = issuer.authorize(urlsplit(location).query)
    split = urlsplit(back)
    target = (split.path or "/") + ("?" + split.query if split.query else "")
    jar = cookies_of(headers)
    return request("GET", target, [("Cookie", "; ".join(jar))] if jar else [])
