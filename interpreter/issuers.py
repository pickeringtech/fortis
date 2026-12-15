"""OpenID Connect issuers for `fortis.security.issuers` (Platform 8.2; design-auth.md 0.2, 0.3; X-1417, for review):
discovery, the issuer's key set, its freshness and rotation, and the tokens checked against it. fortis-runtime's
`issuers.rs` implements the same rules for the VM and native code; the case tables tests/cases/auth/discovery.json,
jwks.json, rotation.json and the `issued` rows of tokens.json are the arbiter.

- `url_ok(url, query)` is the rule for an issuer's URL (no query) and its endpoints (a query allowed): `https` with a
  host, or `http` on a loopback host, visible ASCII, no fragment, no user information.
- `metadata(url, status, body)` reads the discovery document (OpenID Connect Discovery 1.0, 4): ("ok", Metadata) or
  ("fail", "auth.discovery").
- `key_set(status, cache_control, body)` reads a JWK set (RFC 7517, 7518): ("ok", (keys, lifetime)) or ("fail",
  "auth.keys"); a key that is not usable is skipped.
- `Issuer` holds an issuer's metadata and key set; `refresh(token)` brings the set up to date for a token, and
  `verify(...)` checks a token against the set it holds (`auth.verify_issued`).

No failure or record carries a token, a key or a claim: each is one of a fixed set of codes. The key set's times are
the host's monotonic clock; a token's times are the application's clock, as for every token the host checks.
"""
from __future__ import annotations

import re
import secrets
import threading
import time
from dataclasses import dataclass, field
from typing import Any, Callable, Dict, List, Optional, Tuple

from interpreter import auth

URL_MAX = 255                         # an issuer's identifier (SignIn.issuer is String<scalars: 1..255>)
ENDPOINT_MAX = 2048                   # an endpoint named in the metadata
FETCH_TIMEOUT_NS = 10_000_000_000     # each exchange with an issuer, or the client's own shorter timeout
FETCH_MAX_BODY = 1 << 20              # bytes read of a discovery document or a key set
MAX_KEYS = 64                         # keys in a set
MIN_LIFETIME, MAX_LIFETIME, DEFAULT_LIFETIME = 300, 86_400, 3_600       # seconds a fetched set is fresh
UNKNOWN_KID_COOLDOWN = 300            # a `kid` a fetch did not find is not fetched for again in this many seconds
UNKNOWN_KID_BACKOFF = 30              # fetches for unknown `kid`s are at least this many seconds apart (D-3145)
MISSING_MAX = 64                      # `kid`s remembered as not found, the oldest forgotten first
RETRY_AFTER_FAILURE = 60              # a failed fetch is tried again no sooner than this
GRACE = 86_400                        # a set this long past its expiry is not used: `auth.keys_unavailable`
LOOPBACK = ("127.0.0.1", "[::1]", "localhost")
WELL_KNOWN = "/.well-known/openid-configuration"
GOOGLE = "https://accounts.google.com"
ASYMMETRIC = ("RS256", "PS256", "ES256", "EdDSA")
DISCOVERY, KEYS, KEY_UNKNOWN, UNAVAILABLE = "auth.discovery", "auth.keys", "auth.key_unknown", "auth.keys_unavailable"
NOT_REFRESHED = "issuer keys not refreshed"

_HOST = re.compile(r"[A-Za-z0-9.-]+|\[[0-9A-Fa-f:.]+\]")
_PORT = re.compile(r"[1-9][0-9]{0,4}")


# ---- URLs ---------------------------------------------------------------------------------------------------------
def split_url(url: str) -> Optional[Tuple[str, str, str, str]]:
    """(scheme, host, path, query) of an absolute `http` or `https` URL of visible ASCII with no fragment and no user
    information, its host a name, an IPv4 address or a bracketed IPv6 address with an optional port; else None."""
    if not url or any(not 0x21 <= ord(c) <= 0x7E for c in url) or "#" in url:
        return None
    scheme, sep, rest = url.partition("://")
    if not sep or scheme not in ("https", "http"):
        return None
    cut = min([i for i in (rest.find("/"), rest.find("?")) if i >= 0], default=len(rest))
    authority, tail = rest[:cut], rest[cut:]
    if "@" in authority:
        return None
    host, port = authority, None
    if authority.startswith("["):
        close = authority.find("]")
        if close < 0:
            return None
        host, after = authority[:close + 1], authority[close + 1:]
        if after:
            if not after.startswith(":"):
                return None
            port = after[1:]
    elif ":" in authority:
        host, port = authority.split(":", 1)
    if not _HOST.fullmatch(host) or (port is not None and (not _PORT.fullmatch(port) or int(port) > 65535)):
        return None
    path, _, query = tail.partition("?")
    return scheme, host.lower(), path, query if "?" in tail else None


def url_ok(url: str, query: bool) -> bool:
    """An issuer's URL (`query` False) or an endpoint's (`query` True): `https` with a host, or `http` on a loopback
    host (127.0.0.1, [::1], localhost), so that a local issuer needs no certificate; at most 255 characters for an
    issuer, 2048 for an endpoint."""
    parts = split_url(url)
    if parts is None or len(url) > (ENDPOINT_MAX if query else URL_MAX):
        return False
    scheme, host, _, q = parts
    if q is not None and not query:
        return False
    return scheme == "https" or host in LOOPBACK


def discovery_url(url: str) -> str:
    """Where an issuer's metadata is (Discovery 4.1): its URL without a final `/`, then `/.well-known/...`."""
    return (url[:-1] if url.endswith("/") else url) + WELL_KNOWN


# ---- the metadata ---------------------------------------------------------------------------------------------------
@dataclass
class Metadata:
    issuer: str
    jwks_uri: str
    authorization_endpoint: Optional[str] = None
    token_endpoint: Optional[str] = None
    end_session_endpoint: Optional[str] = None
    id_token_algorithms: Optional[List[str]] = None
    code_challenge_methods: Optional[List[str]] = None
    token_auth_methods: Optional[List[str]] = None
    iss_parameter: bool = False


def _strings(v) -> bool:
    return isinstance(v, list) and all(isinstance(x, str) for x in v)


def metadata(url: str, status: int, body: str) -> Tuple[str, Any]:
    """The discovery document an issuer at `url` answered: ("ok", Metadata) or ("fail", "auth.discovery")."""
    doc = auth.json_object(body.encode("utf-8")) if status == 200 else None
    if doc is None:
        return "fail", DISCOVERY
    if doc.get("issuer") != url or not isinstance(doc.get("jwks_uri"), str) or not url_ok(doc["jwks_uri"], True):
        return "fail", DISCOVERY
    got = Metadata(url, doc["jwks_uri"])
    for member in ("authorization_endpoint", "token_endpoint"):
        if member in doc:
            if not isinstance(doc[member], str) or not url_ok(doc[member], True):
                return "fail", DISCOVERY
            setattr(got, member, doc[member])
    end = doc.get("end_session_endpoint")
    if isinstance(end, str) and url_ok(end, True):
        got.end_session_endpoint = end
    for member, attr in (("id_token_signing_alg_values_supported", "id_token_algorithms"),
                         ("code_challenge_methods_supported", "code_challenge_methods"),
                         ("token_endpoint_auth_methods_supported", "token_auth_methods")):
        if member in doc:
            if not _strings(doc[member]):
                return "fail", DISCOVERY
            setattr(got, attr, list(doc[member]))
    if "authorization_response_iss_parameter_supported" in doc:
        if not isinstance(doc["authorization_response_iss_parameter_supported"], bool):
            return "fail", DISCOVERY
        got.iss_parameter = doc["authorization_response_iss_parameter_supported"]
    return "ok", got


# ---- the key set ----------------------------------------------------------------------------------------------------
@dataclass
class Jwk:
    """A usable key of a set: its `kid` (or None), its `kty`, its `alg` (or None) and its material: (n, e) for RSA, the
    point (x, y) for P-256, the 32 bytes for Ed25519."""
    kid: Optional[str]
    kty: str
    alg: Optional[str]
    material: Any

    def suits(self, alg: str) -> bool:
        kind = {"RS256": "RSA", "PS256": "RSA", "ES256": "EC", "EdDSA": "OKP"}.get(alg)
        return kind == self.kty and (self.alg is None or self.alg == alg)

    def key(self, alg: str) -> auth.Key:
        return auth.Key(alg, self.material)


def _b64(v) -> Optional[bytes]:
    return auth.b64url(v) if isinstance(v, str) else None


def usable(k: dict) -> Optional[Jwk]:
    """The key a JWK names when it is usable for verifying signatures (design-auth 0.2), else None."""
    kid = k.get("kid")
    if kid is not None and not isinstance(kid, str):
        return None
    if "use" in k and k["use"] != "sig":
        return None
    if "key_ops" in k and not (_strings(k["key_ops"]) and "verify" in k["key_ops"]):
        return None
    alg = k.get("alg")
    if alg is not None and alg not in ASYMMETRIC:
        return None
    kty = k.get("kty")
    if kty == "RSA" and alg in (None, "RS256", "PS256"):
        n, e = _b64(k.get("n")), _b64(k.get("e"))
        if n is None or e is None:
            return None
        n, e = int.from_bytes(n, "big"), int.from_bytes(e, "big")
        # ring's rule, as for a PEM key: 2048 to 8192 bits counted in whole bytes, odd; e odd in [3, 2^33 - 1]
        if (n.bit_length() + 7) // 8 * 8 < 2048 or n.bit_length() > 8192 or n % 2 == 0 or e < 3 or e % 2 == 0 or e >= 1 << 33:
            return None
        return Jwk(kid, "RSA", alg, (n, e))
    if kty == "EC" and alg in (None, "ES256") and k.get("crv") == "P-256":
        x, y = _b64(k.get("x")), _b64(k.get("y"))
        if x is None or y is None or len(x) != 32 or len(y) != 32:
            return None
        return Jwk(kid, "EC", alg, (int.from_bytes(x, "big"), int.from_bytes(y, "big")))
    if kty == "OKP" and alg in (None, "EdDSA") and k.get("crv") == "Ed25519":
        x = _b64(k.get("x"))
        if x is None or len(x) != 32:
            return None
        return Jwk(kid, "OKP", alg, x)
    return None


def lifetime(cache_control: Optional[str]) -> int:
    """Seconds a fetched set stays fresh: the first `max-age` of `Cache-Control`, within 5 minutes and 24 hours, else
    one hour."""
    for directive in (cache_control or "").split(","):
        name, eq, value = directive.strip().partition("=")
        if name.strip().lower() == "max-age" and eq:
            value = value.strip()
            if value.isascii() and value.isdigit():
                return max(MIN_LIFETIME, min(MAX_LIFETIME, int(value)))
            break
    return DEFAULT_LIFETIME


def key_set(status: int, cache_control: Optional[str], body: str) -> Tuple[str, Any]:
    """A JWK set an issuer answered: ("ok", (its usable keys in order, lifetime)) or ("fail", "auth.keys")."""
    doc = auth.json_object(body.encode("utf-8")) if status == 200 else None
    keys = doc.get("keys") if doc is not None else None
    if not isinstance(keys, list) or len(keys) > MAX_KEYS or not all(isinstance(k, dict) for k in keys):
        return "fail", KEYS
    found = [j for j in (usable(k) for k in keys) if j is not None]
    if not found:
        return "fail", KEYS
    return "ok", (found, lifetime(cache_control))


def select(keys: List[Jwk], kid: Optional[str], alg: str) -> Optional[Jwk]:
    """The held key a token's header names: the first whose `kid` is the header's and that suits its `alg`; with no
    `kid`, the one key that suits `alg` when the set holds exactly one."""
    suited = [k for k in keys if k.suits(alg)]
    if kid is not None:
        return next((k for k in suited if k.kid == kid), None)
    return suited[0] if len(suited) == 1 else None


def token_kid(token: str, max_size: int) -> Tuple[bool, Optional[str]]:
    """(whether the token's header names a `kid` as text, the `kid`), read loosely: only to decide on a fetch, never to
    accept a token. A token longer than `max_size` bytes, which its check refuses as `auth.malformed`, names none: a
    bearer token's limit is 8 KiB (`auth.MAX_TOKEN`), an ID token's 16 KiB (D-3145)."""
    head = token.split(".", 1)[0]
    raw = auth.b64url(head) if len(token.encode("utf-8")) <= max_size else None
    header = auth.json_object(raw) if raw is not None else None
    kid = header.get("kid") if header is not None else None
    return (isinstance(kid, str), kid if isinstance(kid, str) else None)


# ---- an issuer and its freshness ----------------------------------------------------------------------------------------
@dataclass
class Fetched:
    """What one fetch of the key set gave: the set and its lifetime, or a failure's code."""
    keys: Optional[List[Jwk]] = None
    lifetime: int = DEFAULT_LIFETIME
    failure: Optional[str] = None


@dataclass
class Issuer:
    """An issuer: its metadata, the set it holds, when that was fetched (monotonic seconds), when it last fetched for an
    unknown `kid` and last failed, and the `kid`s a fetch did not find, with when. `fetch` gets the set again; `clock`
    reads monotonic seconds; `warn` writes a record's reason. The lock guards the state alone: a fetch runs without it,
    one at a time per issuer (`refreshing`), so a check of a key the set holds never waits for one (D-3145)."""
    meta: Metadata
    keys: List[Jwk]
    fetched_at: float
    lifetime: int
    fetch: Callable[[], Fetched]
    clock: Callable[[], float] = time.monotonic
    warn: Callable[[str], None] = lambda reason: None
    unknown_at: Optional[float] = None
    failed_at: Optional[float] = None
    settings: Any = None                  # the client's settings for an exchange with the issuer (no redirect, 10 s, 1 MiB)
    lock: Any = field(default_factory=threading.Lock)
    missing: Dict[str, float] = field(default_factory=dict)
    refreshing: bool = False

    def __post_init__(self):
        self.done = threading.Condition(self.lock)

    def _missing(self, kid: str, now: float) -> bool:
        at = self.missing.get(kid)
        return at is not None and now - at < UNKNOWN_KID_COOLDOWN

    def _remember_missing(self, kid: str, now: float) -> None:
        self.missing = {k: at for k, at in self.missing.items() if k != kid and now - at < UNKNOWN_KID_COOLDOWN}
        while len(self.missing) >= MISSING_MAX:
            del self.missing[next(iter(self.missing))]
        self.missing[kid] = now

    def refresh(self, token: str, max_size: int) -> Optional[str]:
        """Bring the set up to date for `token` before it is checked: fetched again when it has expired, or when the
        token's `kid` names no key it holds, unless a fetch for an unknown `kid` ran within UNKNOWN_KID_BACKOFF or one
        within UNKNOWN_KID_COOLDOWN did not find this `kid` (so a made-up `kid` costs one fetch, and holds back a
        rotated key's for UNKNOWN_KID_BACKOFF at most); a failed fetch keeps the set, writes one `warn` record and is
        tried again no sooner than RETRY_AFTER_FAILURE. One fetch runs at a time, without the lock: a token the set
        cannot check meanwhile (its `kid` unknown, or the set past GRACE) waits for that fetch, any other goes on with
        the set held. A token over `max_size` bytes names no `kid`. None, or `auth.keys_unavailable` when the set is
        more than GRACE past its expiry (D-3145)."""
        has_kid, kid = token_kid(token, max_size)
        failure = None
        with self.lock:
            now = self.clock()
            expired = now >= self.fetched_at + self.lifetime
            known = has_kid and any(k.kid == kid for k in self.keys)
            unknown = (not expired and has_kid and not known and not self._missing(kid, now)
                       and (self.unknown_at is None or now - self.unknown_at >= UNKNOWN_KID_BACKOFF))
            due = (expired or unknown) and (self.failed_at is None or now - self.failed_at >= RETRY_AFTER_FAILURE)
            if self.refreshing:
                if (has_kid and not known) or now >= self.fetched_at + self.lifetime + GRACE:
                    self.done.wait_for(lambda: not self.refreshing)
            elif due:
                if unknown:
                    self.unknown_at = now
                self.refreshing = True
                self.lock.release()
                try:
                    got = self.fetch()
                finally:
                    self.lock.acquire()
                    self.refreshing = False
                    self.done.notify_all()
                if got.failure is None:
                    self.keys, self.fetched_at, self.lifetime, self.failed_at = got.keys, now, got.lifetime, None
                    if has_kid and all(k.kid != kid for k in self.keys):
                        self._remember_missing(kid, now)
                else:
                    self.failed_at, failure = now, got.failure
            stale = now >= self.fetched_at + self.lifetime + GRACE
        if failure is not None:
            self.warn(failure)               # the record is written outside the lock
        return UNAVAILABLE if stale else None

    def verify(self, token: str, audience: str, algorithms: List[str], now: int) -> Tuple[str, str]:
        """("ok", payload) or ("fail", code): `token` against the set held now; fetches nothing."""
        with self.lock:
            keys = list(self.keys)
        return auth.verify_issued(token, lambda kid, alg: select(keys, kid, alg), self.meta.issuer, audience, algorithms, now)

    def verify_id_token(self, token: str, client_id: str, algorithms: List[str], now: int) -> Tuple[str, str]:
        """An ID token (OpenID Connect Core 3.1.3.7) against the set held now: 0.3's checks, up to 16 KiB, a `typ` of
        `JWT` when present, the client as the audience. Google documents that its ID tokens' `iss` may also be
        `accounts.google.com` without the scheme, so for that issuer alone that spelling is accepted too (design 1.6
        item 15)."""
        with self.lock:
            keys = list(self.keys)
        also = ("accounts.google.com",) if self.meta.issuer == GOOGLE else ()
        return auth.verify_issued(token, lambda kid, alg: select(keys, kid, alg), self.meta.issuer, client_id, algorithms, now,
                                  max_size=auth.MAX_ISSUED_TOKEN, types=("jwt",), issuers_also=also)


# ---- the backend's registry -----------------------------------------------------------------------------------------
_ISSUERS: Dict[str, Issuer] = {}
_LOCK = threading.Lock()


def register(issuer: Issuer) -> str:
    """A fresh handle for `issuer`, by which an `Issuer` value and its verifiers find it."""
    handle = secrets.token_hex(16)
    with _LOCK:
        _ISSUERS[handle] = issuer
    return handle


def held(handle: str) -> Issuer:
    with _LOCK:
        found = _ISSUERS.get(handle)
    if found is None:
        raise KeyError("no issuer is held as this handle")
    return found


def fetch_settings(settings):
    """The client's settings for an exchange with an issuer: no redirect followed, 10 seconds or the client's shorter
    timeout, at most 1 MiB read."""
    import dataclasses
    return dataclasses.replace(settings, max_redirects=0, max_body=FETCH_MAX_BODY, timeout_ns=min(settings.timeout_ns, FETCH_TIMEOUT_NS))


def get(settings, url: str):
    """(status, headers, body) of `GET url` through the client, or raises http_client.Refused with the client's code."""
    from interpreter import http_client, server
    with server.outside():                 # a started server's handler may answer meanwhile (D-1126)
        return http_client.request(settings, "GET", url, [], "")


def get_or_post(settings, method: str, url: str, headers, body: str, max_body: int = FETCH_MAX_BODY):
    """(status, headers, body) of one exchange with the issuer through its client (the token request posts here), or
    raises http_client.Refused with the client's code."""
    import dataclasses
    from interpreter import http_client, server
    with server.outside():
        return http_client.request(dataclasses.replace(settings, max_body=max_body), method, url, headers, body)


def fetch_keys(settings, jwks_uri: str) -> Fetched:
    """The issuer's key set fetched again, or the failure's code: the client's, or `auth.keys`."""
    from interpreter import http_client
    try:
        status, headers, body = get(settings, jwks_uri)
    except http_client.Refused as r:
        return Fetched(failure=r.code)
    state, value = key_set(status, http_client.header(headers, "cache-control"), body)
    if state != "ok":
        return Fetched(failure=value)
    return Fetched(keys=value[0], lifetime=value[1])


def create(settings, url: str, warn: Callable[[str], None]) -> Tuple[str, Any]:
    """`Issuer.create(client, url)`: ("ok", handle) or ("fail", (code, payload)): the URL, then the metadata, then the
    key set, each fetched once."""
    from interpreter import http_client
    if not url_ok(url, False):
        return "fail", (DISCOVERY, {})
    settings = fetch_settings(settings)
    try:
        status, _, body = get(settings, discovery_url(url))
    except http_client.Refused as r:
        return "fail", (r.code, r.payload)
    state, meta = metadata(url, status, body)
    if state != "ok":
        return "fail", (meta, {})
    try:
        status, headers, body = get(settings, meta.jwks_uri)
    except http_client.Refused as r:
        return "fail", (r.code, r.payload)
    state, value = key_set(status, http_client.header(headers, "cache-control"), body)
    if state != "ok":
        return "fail", (value, {})
    keys, life = value
    issuer = Issuer(meta, keys, time.monotonic(), life, lambda: fetch_keys(settings, meta.jwks_uri), warn=warn, settings=settings)
    return "ok", register(issuer)
