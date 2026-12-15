"""OpenID Connect sign-in for `fortis.security.openid` (Platform 8.4; design-auth.md 1.3; X-1418, for review): the
provider, the flow table, `begin`, `complete` and `signOut`. fortis-runtime's `openid.rs` implements the same rules for
the VM and native code; tests/cases/auth/openid.json is the arbiter, every step of the return refused once and passed
once.

Nothing secret reaches a record, a response, a page or a failure (design 0.7): the client secret goes only into the
token request; the PKCE verifier, the code and the tokens are never returned; and the state, the nonce and the binding
value leave only where the protocol puts them, `begin`'s redirect to the issuer and its binding cookie (D-2877). A refusal of `complete` is one of two declared errors, and its reason, one fixed code, goes to the request's
`warn` record `sign-in refused`.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import re
import secrets
import sqlite3
import threading
from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional, Tuple
from urllib.parse import quote

from interpreter import auth, issuers, web

TABLE = ("CREATE TABLE IF NOT EXISTS fortis_openid_flows(state_hash TEXT PRIMARY KEY NOT NULL, binding_hash TEXT NOT NULL, "
         "nonce TEXT NOT NULL, verifier TEXT NOT NULL, issuer TEXT NOT NULL, client_id TEXT NOT NULL, "
         "redirect_uri TEXT NOT NULL, next TEXT, session_hash TEXT, expires INTEGER NOT NULL) STRICT")
# The flows stay in a SQLite database (D-3035): on a PostgreSQL one (X-1407) the table, `begin` and `complete` fail
# `data.unavailable` with this detail, as fortis-runtime's data/openid.rs `SQLITE_ONLY` does.
SQLITE_ONLY = "sign-in keeps its flows in a SQLite database"
BINDING = "__Host-fortis-openid"
BINDING_ATTRS = "; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=600"
FLOW_LIFETIME = 600                 # seconds a sign-in in progress lives
CODE_MAX = 2048
ID_TOKEN_MAX = 16384
TOKEN_BODY_MAX = 64 * 1024
REFUSED = "sign-in refused"
CANCELLED, FAILED = "auth.cancelled", "auth.sign_in"
# the error codes of RFC 6749 4.1.2.1 and OpenID Connect Core 3.1.2.6 a provider may send back; any other is `other`
PROVIDER_ERRORS = ("invalid_request", "unauthorized_client", "access_denied", "unsupported_response_type", "invalid_scope",
                   "server_error", "temporarily_unavailable", "interaction_required", "login_required",
                   "account_selection_required", "consent_required", "invalid_request_uri", "invalid_request_object",
                   "request_not_supported", "request_uri_not_supported", "registration_not_supported")
TOKEN_ERRORS = ("invalid_request", "invalid_client", "invalid_grant", "unauthorized_client", "unsupported_grant_type", "invalid_scope")
UNRESERVED = "-._~"
B64_43 = re.compile(r"[A-Za-z0-9_-]{43}")


def b64u(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).decode().rstrip("=")


def sha256_hex(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def draw() -> str:
    """32 bytes from the operating system, in unpadded base64url: 43 characters."""
    return b64u(secrets.token_bytes(32))


def pct(text: str) -> str:
    """Percent-encoding with RFC 3986's unreserved characters kept."""
    return quote(text, safe=UNRESERVED)


class Refusal(Exception):
    """A refused `create` (`auth.client`, `network.not_allowed`) or `complete` step: the code, and the reason it logs."""

    def __init__(self, code: str, reason: Optional[str] = None, **payload):
        super().__init__(code)
        self.code, self.reason, self.payload = code, reason, payload


# ---- the provider -----------------------------------------------------------------------------------------------------
def site_ok(site: str) -> bool:
    """An origin: `https://` and a host, with a port or not, or `http://` and a loopback host; nothing after it."""
    parts = issuers.split_url(site)
    if parts is None or len(site) > issuers.URL_MAX:
        return False
    scheme, host, path, query = parts
    return path == "" and query is None and (scheme == "https" or host in issuers.LOOPBACK)


@dataclass
class Provider:
    issuer: issuers.Issuer
    database: Any
    client_id: str
    client_secret: str
    site: str
    scopes: List[str]
    algorithms: List[str]
    basic: bool                     # client_secret_basic, else client_secret_post
    settings: Any                   # the issuer's client, for the token request


def create(issuer_handle: str, settings, database, client_id: str, client_secret: str, site: str, scopes: List[str],
           algorithms: List[str]) -> Provider:
    """`OpenIdProvider.create`: the provider, or raises Refusal (`auth.client`, `network.not_allowed`)."""
    from checker.http import is_scope
    from interpreter import egress
    issuer = issuers.held(issuer_handle)
    meta = issuer.meta
    if not client_id.strip() or not site_ok(site):
        raise Refusal("auth.client")
    if "openid" not in scopes or not all(is_scope(s) for s in scopes):
        raise Refusal("auth.client")
    if not algorithms or any(a.startswith("HS") for a in algorithms):
        raise Refusal("auth.client")
    if meta.authorization_endpoint is None or meta.token_endpoint is None:
        raise Refusal("auth.client")
    if meta.code_challenge_methods is not None and "S256" not in meta.code_challenge_methods:
        raise Refusal("auth.client")
    methods = meta.token_auth_methods
    if methods is None or "client_secret_basic" in methods:
        basic = True
    elif "client_secret_post" in methods:
        basic = False
    else:
        raise Refusal("auth.client")
    if meta.id_token_algorithms is not None:
        algorithms = [a for a in algorithms if a in meta.id_token_algorithms]
        if not algorithms:
            raise Refusal("auth.client")
    host = issuers.split_url(meta.token_endpoint)[1]
    if not egress.permits(settings.hosts, host):
        raise Refusal("network.not_allowed", host=egress.shown(host))
    return Provider(issuer, database, client_id, client_secret, site, list(scopes), list(algorithms), basic, settings)


# ---- begin --------------------------------------------------------------------------------------------------------------
def local_next(text: Optional[str]) -> Optional[str]:
    """`next` kept when it is a local path (`LocalPath`'s rule), else dropped."""
    from interpreter import web
    if text is None:
        return None
    return text if web.local_path(text) else None


def binding_of(cookie_header_values: List[str]) -> Optional[str]:
    """The one `__Host-fortis-openid` cookie of the right form the request carries, or None."""
    found = [v.strip() for value in cookie_header_values for part in value.split(";")
             for k, sep, v in [part.strip().partition("=")] if k == BINDING and sep]
    return found[0] if len(found) == 1 and B64_43.fullmatch(found[0]) else None


def begin(p: Provider, cookies: List[str], session_id: Optional[str], return_to: str, next_: Optional[str], now: int) -> Tuple[str, str]:
    """(Location, the binding cookie to set): records the flow, in one write transaction that also deletes expired ones
    (design 1.3.2). The cookie keeps the value of the one the request carries, so that a second click of "sign in" does
    not spoil the first, and is set every time, so that its `Max-Age` is this flow's: a cookie kept from a sign-in begun
    nearly 10 minutes before would expire before this one returns (D-3146)."""
    state, nonce, verifier = draw(), draw(), draw()
    challenge = b64u(hashlib.sha256(verifier.encode("ascii")).digest())
    binding = binding_of(cookies)
    if binding is None:
        binding = draw()
    set_cookie = BINDING + "=" + binding + BINDING_ATTRS
    redirect_uri = p.site + return_to
    row = (sha256_hex(state), sha256_hex(binding), nonce, verifier, p.issuer.meta.issuer, p.client_id, redirect_uri,
           local_next(next_), sha256_hex(session_id) if session_id else None, now + FLOW_LIFETIME)
    transact(p.database, lambda conn: (conn.execute("DELETE FROM fortis_openid_flows WHERE expires<=?", (now,)),
                                       conn.execute("INSERT INTO fortis_openid_flows VALUES(?,?,?,?,?,?,?,?,?,?)", row)))
    query = [("response_type", "code"), ("client_id", p.client_id), ("redirect_uri", redirect_uri), ("scope", " ".join(p.scopes)),
             ("state", state), ("nonce", nonce), ("code_challenge", challenge), ("code_challenge_method", "S256")]
    endpoint = p.issuer.meta.authorization_endpoint
    joined = "&".join(f"{k}={pct(v)}" for k, v in query)
    # `Location` is ASCII on the wire, as `Page.redirect`'s is (Platform 4.2; D-2873)
    return web.location(endpoint + ("&" if "?" in endpoint else "?") + joined), set_cookie


def create_table(db):
    """`OpenIdProvider.createTable(db)`: the table of sign-ins in progress, on a SQLite database (D-3035)."""
    from interpreter import data
    if db.engine == data.POSTGRES:
        data.unavailable(SQLITE_ONLY)
    return db.execute(TABLE, [])


def transact(database, work):
    """`work(conn)` in one write transaction of the application's database, as `Session.start` writes; raises
    data.DataError (`data.busy`, `data.unavailable`) as the data kit does."""
    from interpreter import data
    if database.engine == data.POSTGRES:
        data.unavailable(SQLITE_ONLY)
    db = database.connect()
    conn = db._conn
    try:
        conn.execute("BEGIN IMMEDIATE")
        out = work(conn)
        conn.execute("COMMIT")
        return out
    except sqlite3.Error as e:
        if conn.in_transaction:
            conn.execute("ROLLBACK")
        raise data.failure(e) from e
    finally:
        db.close()


# ---- complete -----------------------------------------------------------------------------------------------------------
@dataclass
class Completed:
    issuer: str
    subject: str
    payload: str
    next: Optional[str]


def route_of(redirect_uri: str) -> str:
    """A redirect URI without its query and fragment: the route a return arrives at."""
    return redirect_uri.split("#", 1)[0].split("?", 1)[0]


def returns_to(redirect_uri: str, site: str, path: str, query: List[Tuple[str, str]]) -> bool:
    """Whether a return at `path` with `query` comes back to the flow's `redirect_uri`, all of it: its route (`site`
    joined with the path, D-2876), and each key of its query with exactly the values it has there, in order, which the
    issuer keeps while it appends its own (RFC 6749 3.1.2; D-3146). A key the redirect URI does not name is the
    issuer's."""
    from interpreter import dispatch
    if route_of(redirect_uri) != site + path:
        return False
    own = redirect_uri.split("#", 1)[0].partition("?")[2]
    expected = dispatch.query_pairs(own)
    if expected is None:
        return False
    return all([v for k, v in query if k == key] == [v for k, v in expected if k == key] for key, _ in expected)


def query_once(query: List[Tuple[str, str]], name: str) -> Tuple[bool, Optional[str]]:
    """(well formed, the value): a key given twice is not well formed."""
    values = [v for k, v in query if k == name]
    if len(values) > 1:
        return False, None
    return True, values[0] if values else None


def complete(p: Provider, query: List[Tuple[str, str]], path: str, cookies: List[str], session_id: Optional[str], now: int,
             exchange) -> Completed:
    """The return from the issuer (design 1.3.3), each step refused on its own: raises Refusal(`auth.cancelled` or
    `auth.sign_in`, reason). `exchange(form, headers)` posts the token request and gives (status, body) or raises
    Refusal with the client's code."""
    def refuse(reason):
        raise Refusal(FAILED, reason)
    ok_state, state = query_once(query, "state")
    if not ok_state or state is None or not B64_43.fullmatch(state):
        refuse("auth.state")
    taken = []
    def take(conn):
        row = conn.execute("SELECT binding_hash,nonce,verifier,issuer,client_id,redirect_uri,next,session_hash,expires "
                           "FROM fortis_openid_flows WHERE state_hash=?", (sha256_hex(state),)).fetchone()
        conn.execute("DELETE FROM fortis_openid_flows WHERE state_hash=?", (sha256_hex(state),))
        taken.append(row)
    transact(p.database, take)
    row = taken[0]
    if row is None or row[8] <= now:
        refuse("auth.state")
    binding_hash, nonce, verifier, issuer_id, client_id, redirect_uri, next_, session_hash, _ = row
    binding = binding_of(cookies)
    if binding is None or not hmac.compare_digest(sha256_hex(binding), binding_hash):
        refuse("auth.state")
    # the return: the flow's redirect URI, its route and the values of its own query, which the issuer returns with the
    # code and state appended (RFC 6749 3.1.2; D-2876, D-3146)
    if issuer_id != p.issuer.meta.issuer or client_id != p.client_id or not returns_to(redirect_uri, p.site, path, query):
        refuse("auth.state")
    if session_hash is not None and (session_id is None or not hmac.compare_digest(sha256_hex(session_id), session_hash)):
        refuse("auth.state")
    ok_error, error = query_once(query, "error")
    if not ok_error:
        refuse("auth.provider")
    if error is not None:
        if error == "access_denied":
            raise Refusal(CANCELLED, CANCELLED)
        refuse("auth.provider")
    ok_iss, iss = query_once(query, "iss")
    if not ok_iss or (iss is not None and iss != p.issuer.meta.issuer) or (iss is None and p.issuer.meta.iss_parameter):
        refuse("auth.issuer")
    ok_code, code = query_once(query, "code")
    if not ok_code or code is None or not 1 <= len(code) <= CODE_MAX or not all(0x21 <= ord(c) <= 0x7E for c in code):
        refuse("auth.provider")
    form = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", redirect_uri), ("code_verifier", verifier)]
    headers = [("Content-Type", "application/x-www-form-urlencoded"), ("Accept", "application/json")]
    if p.basic:
        pair = pct(p.client_id) + ":" + pct(p.client_secret)          # RFC 6749 2.3.1: each form-encoded, then Basic
        headers.append(("Authorization", "Basic " + base64.b64encode(pair.encode("utf-8")).decode()))
    else:
        form += [("client_id", p.client_id), ("client_secret", p.client_secret)]
    status, body = exchange("&".join(f"{k}={pct(v)}" for k, v in form), headers)
    answer = auth.json_object(body.encode("utf-8")) if status == 200 else None
    token_type = answer.get("token_type") if answer is not None else None
    id_token = answer.get("id_token") if answer is not None else None
    if not isinstance(id_token, str) or not isinstance(token_type, str) or token_type.lower() != "bearer":
        refuse("auth.provider")
    unavailable = p.issuer.refresh(id_token, auth.MAX_ISSUED_TOKEN)
    if unavailable is not None:
        refuse(unavailable)
    status, payload = p.issuer.verify_id_token(id_token, p.client_id, p.algorithms, now)
    if status != "ok":
        refuse(payload)
    claims = auth.json_object(payload.encode("utf-8"))
    aud = claims.get("aud")
    others = isinstance(aud, list) and any(a != p.client_id for a in aud)
    azp = claims.get("azp")
    if (others and "azp" not in claims) or ("azp" in claims and azp != p.client_id):
        refuse("auth.audience")
    iat = auth.numeric_date(claims.get("iat")) if "iat" in claims else None
    if iat is None or iat > now + auth.LEEWAY:
        refuse("auth.claims")
    got_nonce = claims.get("nonce")
    if not isinstance(got_nonce, str) or not hmac.compare_digest(got_nonce.encode("utf-8"), nonce.encode("utf-8")):
        refuse("auth.nonce")
    sub = claims.get("sub")
    if not isinstance(sub, str) or not 1 <= len(sub) <= 255:
        refuse("auth.claims")
    return Completed(p.issuer.meta.issuer, sub, payload, next_)


def sign_out(p: Provider, then: str) -> str:
    """Where `signOut(then)` sends the browser: the end-session endpoint with `client_id` and
    `post_logout_redirect_uri`, or `then` when the issuer names none."""
    end = p.issuer.meta.end_session_endpoint
    if end is None:
        return web.location(then)             # ASCII on the wire, as `Page.redirect`'s (Platform 4.2; D-2873)
    query = f"client_id={pct(p.client_id)}&post_logout_redirect_uri={pct(p.site + then)}"
    return web.location(end + ("&" if "?" in end else "?") + query)


def verified_email(payload: str) -> Optional[str]:
    claims = auth.json_object(payload.encode("utf-8")) or {}
    email = claims.get("email")
    return email if isinstance(email, str) and claims.get("email_verified") is True else None


# ---- the backend's registry -----------------------------------------------------------------------------------------
_PROVIDERS: Dict[str, Provider] = {}
_LOCK = threading.Lock()


def register(p: Provider) -> str:
    handle = secrets.token_hex(16)
    with _LOCK:
        _PROVIDERS[handle] = p
    return handle


def held(handle: str) -> Provider:
    with _LOCK:
        return _PROVIDERS[handle]
