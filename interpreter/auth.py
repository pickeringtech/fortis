"""API authentication (Platform 8.1, 8.2; v0.3 R19; X-887, X-926 to X-929): the token and key checks every backend
shares, as fortis-runtime's `auth.rs` implements them for the VM and native code on `ring`; the case table
tests/cases/auth/tokens.json is the arbiter.

Python's standard library has HMAC but no public-key signatures, so this module carries small verifiers for RSA
(PKCS #1 v1.5 and PSS, RFC 8017), ECDSA on P-256 (FIPS 186-4) and Ed25519 (RFC 8032). They only verify: nothing here
signs, and no secret or key byte ever reaches a failure, whose reason is one of a fixed set.

- `check_key(algorithm, key)` is the verifier's construction: `None`, or the failure code `auth.key` when the key does
  not suit the algorithm (an HMAC key shorter than its hash; a PEM `PUBLIC KEY` of the wrong kind or size).
- `verify(token, algorithm, key, issuer, audience, now)` checks a compact JWS (RFC 7515) strictly: the header's `alg`
  equals the verifier's (never `none`), no `crit`, the signature, `exp` (required) and `nbf` against `now` (whole
  seconds since the epoch) with LEEWAY seconds, then `iss` and `aud` exactly when configured. It returns
  ("ok", payload text) or ("fail", code).
- `claim(payload, name, kind)` reads one claim of a verified payload: a string, an integer or a boolean, else None.
- `same_key(presented, key)` compares an API key or bearer token with the configured one in constant time.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import re
from typing import Any, List, Optional, Tuple

ALGORITHMS = ("HS256", "HS384", "HS512", "RS256", "PS256", "ES256", "EdDSA")
HMAC_HASHES = {"HS256": hashlib.sha256, "HS384": hashlib.sha384, "HS512": hashlib.sha512}
LEEWAY = 60
CODES = ("auth.key", "auth.malformed", "auth.algorithm", "auth.signature", "auth.claims", "auth.expired",
         "auth.not_yet_valid", "auth.issuer", "auth.audience")
MAX_TOKEN = 8192          # bytes of a compact token; a longer one is malformed
MAX_DEPTH = 128           # how deep a member's value may nest: deeper is malformed (X-951)
MAX_DATE_DIGITS = 30      # the digits of an integer claim: longer is not an integer (X-951)
INT_TEXT = re.compile(r"-?(0|[1-9][0-9]*)")

# ---- base64url and PEM ------------------------------------------------------------------------------------------------
B64URL = re.compile(r"[A-Za-z0-9_-]*")


def b64url(text: str) -> Optional[bytes]:
    """The bytes of unpadded base64url text, or None (padding, another alphabet, a length of 1 modulo 4, or non-zero
    bits after the last byte, so each value has one text: fortis-runtime's json::base64url_decode)."""
    if len(text) % 4 == 1 or not B64URL.fullmatch(text):
        return None
    raw = base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))
    if base64.urlsafe_b64encode(raw).decode().rstrip("=") != text:
        return None
    return raw


def pem_public_key(text: str) -> Optional[bytes]:
    """The DER of a PEM `PUBLIC KEY` block (RFC 7468): one block, base64 lines, nothing but whitespace around it."""
    lines = [ln.strip() for ln in text.strip().splitlines()]
    if len(lines) < 3 or lines[0] != "-----BEGIN PUBLIC KEY-----" or lines[-1] != "-----END PUBLIC KEY-----":
        return None
    body = "".join(lines[1:-1])
    if not re.fullmatch(r"[A-Za-z0-9+/]*={0,2}", body) or len(body) % 4 != 0:
        return None
    try:
        raw = base64.b64decode(body, validate=True)
    except ValueError:
        return None
    if base64.b64encode(raw).decode() != body:
        return None
    return raw


# ---- DER (just enough for SubjectPublicKeyInfo and RSAPublicKey) ---------------------------------------------------
def der_read(data: bytes, at: int) -> Optional[Tuple[int, bytes, int]]:
    """(tag, contents, next index) of the DER element at `at`, with definite minimal lengths only."""
    if at + 2 > len(data):
        return None
    tag, first = data[at], data[at + 1]
    at += 2
    if first < 0x80:
        n = first
    else:
        k = first & 0x7F
        if k == 0 or k > 4 or at + k > len(data) or data[at] == 0:
            return None
        n = int.from_bytes(data[at:at + k], "big")
        if n < 0x80:
            return None
        at += k
    if at + n > len(data):
        return None
    return tag, data[at:at + n], at + n


def der_sequence(data: bytes) -> Optional[List[Tuple[int, bytes]]]:
    """The elements of one DER SEQUENCE that is the whole of `data`."""
    top = der_read(data, 0)
    if top is None or top[0] != 0x30 or top[2] != len(data):
        return None
    out, at, inner = [], 0, top[1]
    while at < len(inner):
        e = der_read(inner, at)
        if e is None:
            return None
        out.append((e[0], e[1]))
        at = e[2]
    return out


def der_uint(contents: bytes) -> Optional[int]:
    """A positive DER INTEGER, minimally encoded."""
    if not contents or contents[0] & 0x80 or (len(contents) > 1 and contents[0] == 0 and not contents[1] & 0x80):
        return None
    return int.from_bytes(contents, "big")


OID_RSA = bytes.fromhex("2a864886f70d010101")          # 1.2.840.113549.1.1.1
OID_EC = bytes.fromhex("2a8648ce3d0201")               # 1.2.840.10045.2.1
OID_P256 = bytes.fromhex("2a8648ce3d030107")           # 1.2.840.10045.3.1.7
OID_ED25519 = bytes.fromhex("2b6570")                  # 1.3.101.112


def spki(der: bytes) -> Optional[Tuple[bytes, Optional[bytes], bytes]]:
    """(algorithm OID, parameters OID or None, key bits) of a SubjectPublicKeyInfo."""
    top = der_sequence(der)
    if top is None or len(top) != 2 or top[0][0] != 0x30 or top[1][0] != 0x03:
        return None
    alg = der_sequence(bytes([0x30]) + der_len(len(top[0][1])) + top[0][1])
    if alg is None or not 1 <= len(alg) <= 2 or alg[0][0] != 0x06:
        return None
    params = None
    if len(alg) == 2:
        if alg[1][0] == 0x06:
            params = alg[1][1]
        elif alg[1] != (0x05, b""):
            return None
    bits = top[1][1]
    if not bits or bits[0] != 0:
        return None
    return alg[0][1], params, bits[1:]


def der_len(n: int) -> bytes:
    if n < 0x80:
        return bytes([n])
    b = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return bytes([0x80 | len(b)]) + b


# ---- keys ---------------------------------------------------------------------------------------------------------
class Key:
    def __init__(self, algorithm: str, material: Any):
        self.algorithm, self.material = algorithm, material


def parse_key(algorithm: str, key: str) -> Optional[Key]:
    """The verification key `key` names for `algorithm`, or None when it does not suit it."""
    if algorithm in HMAC_HASHES:
        raw = key.encode("utf-8")
        need = HMAC_HASHES[algorithm]().digest_size
        return Key(algorithm, raw) if len(raw) >= need else None
    der = pem_public_key(key)
    info = spki(der) if der is not None else None
    if info is None:
        return None
    oid, params, bits = info
    if algorithm in ("RS256", "PS256"):
        if oid != OID_RSA or params is not None:
            return None
        rsa = der_sequence(bits)
        if rsa is None or len(rsa) != 2 or rsa[0][0] != 0x02 or rsa[1][0] != 0x02:
            return None
        n, e = der_uint(rsa[0][1]), der_uint(rsa[1][1])
        # ring's rule: at least 2048 bits counted in whole bytes, at most 8192, odd; e odd in [3, 2^33 - 1]
        if n is None or e is None or (n.bit_length() + 7) // 8 * 8 < 2048 or n.bit_length() > 8192 or n % 2 == 0:
            return None
        if e < 3 or e % 2 == 0 or e >= 1 << 33:
            return None
        return Key(algorithm, (n, e))
    if algorithm == "ES256":
        if oid != OID_EC or params != OID_P256 or len(bits) != 65 or bits[0] != 4:
            return None
        return Key(algorithm, (int.from_bytes(bits[1:33], "big"), int.from_bytes(bits[33:], "big")))
    if algorithm == "EdDSA":
        if oid != OID_ED25519 or params is not None or len(bits) != 32:
            return None
        return Key(algorithm, bits)
    return None


def check_key(algorithm: str, key: str) -> Optional[str]:
    """None when `key` suits `algorithm`, else the failure code `auth.key` (never the key's text)."""
    if algorithm not in ALGORITHMS:
        return "auth.algorithm"
    return None if parse_key(algorithm, key) is not None else "auth.key"


# ---- RSA (RFC 8017) -----------------------------------------------------------------------------------------------
SHA256_INFO = bytes.fromhex("3031300d060960864801650304020105000420")


def rsa_pkcs1_verify(n: int, e: int, message: bytes, sig: bytes) -> bool:
    k = (n.bit_length() + 7) // 8
    if len(sig) != k:
        return False
    s = int.from_bytes(sig, "big")
    if s >= n:
        return False
    em = pow(s, e, n).to_bytes(k, "big")
    t = SHA256_INFO + hashlib.sha256(message).digest()
    if k < len(t) + 11:
        return False
    expected = b"\x00\x01" + b"\xff" * (k - len(t) - 3) + b"\x00" + t
    return hmac.compare_digest(em, expected)


def mgf1(seed: bytes, length: int) -> bytes:
    out = b""
    counter = 0
    while len(out) < length:
        out += hashlib.sha256(seed + counter.to_bytes(4, "big")).digest()
        counter += 1
    return out[:length]


def rsa_pss_verify(n: int, e: int, message: bytes, sig: bytes) -> bool:
    """RSASSA-PSS with SHA-256, MGF1-SHA-256 and a 32-byte salt (RFC 7518 3.5)."""
    k = (n.bit_length() + 7) // 8
    if len(sig) != k:
        return False
    s = int.from_bytes(sig, "big")
    if s >= n:
        return False
    mod_bits = n.bit_length()
    em_bits = mod_bits - 1
    em_len = (em_bits + 7) // 8
    m = pow(s, e, n)
    if m.bit_length() > em_bits:
        return False
    em = m.to_bytes(em_len, "big")
    h_len = s_len = 32
    if em_len < h_len + s_len + 2 or em[-1] != 0xBC:
        return False
    masked, h = em[:em_len - h_len - 1], em[em_len - h_len - 1:-1]
    zero_bits = 8 * em_len - em_bits
    if masked[0] >> (8 - zero_bits) if zero_bits else 0:
        return False
    db = bytes(a ^ b for a, b in zip(masked, mgf1(h, len(masked))))
    if zero_bits:
        db = bytes([db[0] & (0xFF >> zero_bits)]) + db[1:]
    ps_len = em_len - h_len - s_len - 2
    if db[:ps_len] != b"\x00" * ps_len or db[ps_len] != 1:
        return False
    salt = db[ps_len + 1:]
    m_hash = hashlib.sha256(message).digest()
    return hmac.compare_digest(hashlib.sha256(b"\x00" * 8 + m_hash + salt).digest(), h)


# ---- ECDSA on P-256 (FIPS 186-4, SEC 1) ------------------------------------------------------------------------------
P256_P = 0xFFFFFFFF00000001000000000000000000000000FFFFFFFFFFFFFFFFFFFFFFFF
P256_A = P256_P - 3
P256_B = 0x5AC635D8AA3A93E7B3EBBD55769886BC651D06B0CC53B0F63BCE3C3E27D2604B
P256_N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
P256_G = (0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296,
          0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5)


def ec_add(p1, p2):
    if p1 is None:
        return p2
    if p2 is None:
        return p1
    (x1, y1), (x2, y2) = p1, p2
    if x1 == x2:
        if (y1 + y2) % P256_P == 0:
            return None
        lam = (3 * x1 * x1 + P256_A) * pow(2 * y1, -1, P256_P) % P256_P
    else:
        lam = (y2 - y1) * pow(x2 - x1, -1, P256_P) % P256_P
    x3 = (lam * lam - x1 - x2) % P256_P
    return x3, (lam * (x1 - x3) - y1) % P256_P


def ec_mul(k: int, point):
    out = None
    while k:
        if k & 1:
            out = ec_add(out, point)
        point = ec_add(point, point)
        k >>= 1
    return out


def ecdsa_p256_verify(q, message: bytes, sig: bytes) -> bool:
    x, y = q
    if not (x < P256_P and y < P256_P and (y * y - (x * x * x + P256_A * x + P256_B)) % P256_P == 0):
        return False
    if len(sig) != 64:
        return False
    r, s = int.from_bytes(sig[:32], "big"), int.from_bytes(sig[32:], "big")
    if not (1 <= r < P256_N and 1 <= s < P256_N):
        return False
    z = int.from_bytes(hashlib.sha256(message).digest(), "big")
    w = pow(s, -1, P256_N)
    point = ec_add(ec_mul(z * w % P256_N, P256_G), ec_mul(r * w % P256_N, q))
    return point is not None and point[0] % P256_N == r


# ---- Ed25519 (RFC 8032) ------------------------------------------------------------------------------------------------
ED_P = 2 ** 255 - 19
ED_L = 2 ** 252 + 27742317777372353535851937790883648493
ED_D = -121665 * pow(121666, -1, ED_P) % ED_P
ED_I = pow(2, (ED_P - 1) // 4, ED_P)


def ed_add(a, b):
    x1, y1, z1, t1 = a
    x2, y2, z2, t2 = b
    aa = (y1 - x1) * (y2 - x2) % ED_P
    bb = (y1 + x1) * (y2 + x2) % ED_P
    c = 2 * t1 * t2 * ED_D % ED_P
    d = 2 * z1 * z2 % ED_P
    e, f, g, h = bb - aa, d - c, d + c, bb + aa
    return e * f % ED_P, g * h % ED_P, f * g % ED_P, e * h % ED_P


def ed_mul(k: int, point):
    out = (0, 1, 1, 0)
    while k:
        if k & 1:
            out = ed_add(out, point)
        point = ed_add(point, point)
        k >>= 1
    return out


def ed_decode(b: bytes):
    """The point a 32-byte encoding names, or None (RFC 8032 5.1.3; a y of p or more is refused)."""
    y = int.from_bytes(b, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    if y >= ED_P:
        return None
    x2 = (y * y - 1) * pow(ED_D * y * y + 1, -1, ED_P) % ED_P
    x = pow(x2, (ED_P + 3) // 8, ED_P)
    if (x * x - x2) % ED_P:
        x = x * ED_I % ED_P
    if (x * x - x2) % ED_P:
        return None
    if x == 0 and sign:
        return None
    if x & 1 != sign:
        x = ED_P - x
    return x, y, 1, x * y % ED_P


def ed_encode(point) -> bytes:
    x, y, z, _ = point
    zi = pow(z, -1, ED_P)
    x, y = x * zi % ED_P, y * zi % ED_P
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


ED_B = ed_decode(bytes.fromhex("5866666666666666666666666666666666666666666666666666666666666666"))


def ed25519_verify(public: bytes, message: bytes, sig: bytes) -> bool:
    """R' = [S]B - [k]A, encoded and compared with R, as ring (BoringSSL) does; S must be below L."""
    if len(sig) != 64 or len(public) != 32:
        return False
    a = ed_decode(public)
    if a is None:
        return False
    s = int.from_bytes(sig[32:], "little")
    if s >= ED_L:
        return False
    k = int.from_bytes(hashlib.sha512(sig[:32] + public + message).digest(), "little") % ED_L
    x, y, z, t = ed_mul(k, a)
    r = ed_add(ed_mul(s, ED_B), ((ED_P - x) % ED_P, y, z, (ED_P - t) % ED_P))
    return ed_encode(r) == sig[:32]


# ---- signatures ---------------------------------------------------------------------------------------------------
def verify_signature(key: Key, message: bytes, sig: bytes) -> bool:
    a = key.algorithm
    if a in HMAC_HASHES:
        return hmac.compare_digest(hmac.new(key.material, message, HMAC_HASHES[a]).digest(), sig)
    if a == "RS256":
        return rsa_pkcs1_verify(*key.material, message, sig)
    if a == "PS256":
        return rsa_pss_verify(*key.material, message, sig)
    if a == "ES256":
        return ecdsa_p256_verify(key.material, message, sig)
    if a == "EdDSA":
        return ed25519_verify(key.material, message, sig)
    return False


# ---- JSON objects, read strictly -------------------------------------------------------------------------------------
class _Number:
    def __init__(self, text: str):
        self.text = text


def _pairs(pairs):
    keys = [k for k, _ in pairs]
    if len(set(keys)) != len(keys):
        raise ValueError("duplicate key")
    return dict(pairs)


def _refuse(_):
    raise ValueError("not JSON")


def json_object(raw: bytes) -> Optional[dict]:
    """A JSON object (RFC 8259) from UTF-8 bytes, a key at most once; numbers keep their text. Every string is
    Unicode scalars, so an escaped surrogate that is not half of a pair refuses the object, and no member's value
    nests deeper than MAX_DEPTH, as fortis-runtime's `json::string` and `skip_value` decide (X-951)."""
    try:
        text = raw.decode("utf-8")
        value = json.loads(text, object_pairs_hook=_pairs, parse_int=_Number, parse_float=_Number, parse_constant=_refuse)
    except (ValueError, UnicodeDecodeError, RecursionError):
        return None
    if not isinstance(value, dict) or not all(_scalars(k) and _sound(v, 0) for k, v in value.items()):
        return None
    return value


def _scalars(text: str) -> bool:
    return not any("\ud800" <= c <= "\udfff" for c in text)


def _sound(v, depth: int) -> bool:
    """Whether a member's value, at `depth` (a member of the object itself is 0), has only scalar strings and nests
    no deeper than MAX_DEPTH."""
    if depth > MAX_DEPTH:
        return False
    if isinstance(v, str):
        return _scalars(v)
    if isinstance(v, dict):
        return all(_scalars(k) and _sound(x, depth + 1) for k, x in v.items())
    if isinstance(v, list):
        return all(_sound(x, depth + 1) for x in v)
    return True


def numeric_date(v) -> Optional[int]:
    """An integer NumericDate (RFC 7519 2) of at most MAX_DATE_DIGITS digits: fractions, exponents and longer
    numbers are refused."""
    if isinstance(v, _Number) and INT_TEXT.fullmatch(v.text) and len(v.text.lstrip("-")) <= MAX_DATE_DIGITS:
        return int(v.text)
    return None


# ---- tokens -------------------------------------------------------------------------------------------------------
def verify(token: str, algorithm: str, key: str, issuer: Optional[str], audience: Optional[str], now: int) -> Tuple[str, str]:
    """("ok", the payload's JSON text) or ("fail", code), checked in a fixed order so every backend names the same
    reason: shape, header, algorithm, signature, then the claims."""
    k = parse_key(algorithm, key)
    if k is None:
        return "fail", "auth.key"
    if len(token.encode("utf-8")) > MAX_TOKEN:
        return "fail", "auth.malformed"
    parts = token.split(".")
    if len(parts) != 3:
        return "fail", "auth.malformed"
    raw = [b64url(p) for p in parts]
    if any(r is None for r in raw) or not parts[0] or not parts[1]:
        return "fail", "auth.malformed"
    header = json_object(raw[0])
    if header is None:
        return "fail", "auth.malformed"
    alg = header.get("alg")
    if not isinstance(alg, str) or alg != algorithm:
        return "fail", "auth.algorithm"
    if "crit" in header:
        return "fail", "auth.malformed"
    if not verify_signature(k, (parts[0] + "." + parts[1]).encode("ascii"), raw[2]):
        return "fail", "auth.signature"
    claims = json_object(raw[1])
    if claims is None:
        return "fail", "auth.malformed"
    if "exp" not in claims:
        return "fail", "auth.claims"
    exp = numeric_date(claims["exp"])
    if exp is None:
        return "fail", "auth.claims"
    if now >= exp + LEEWAY:
        return "fail", "auth.expired"
    if "nbf" in claims:
        nbf = numeric_date(claims["nbf"])
        if nbf is None:
            return "fail", "auth.claims"
        if now < nbf - LEEWAY:
            return "fail", "auth.not_yet_valid"
    if issuer is not None and claims.get("iss") != issuer:
        return "fail", "auth.issuer"
    if audience is not None:
        aud = claims.get("aud")
        if not (aud == audience or (isinstance(aud, list) and audience in aud)):
            return "fail", "auth.audience"
    return "ok", raw[1].decode("utf-8")


ISSUED_CODES = ("auth.malformed", "auth.algorithm", "auth.key_unknown", "auth.signature", "auth.claims", "auth.expired",
                "auth.not_yet_valid", "auth.issuer", "auth.audience")
MAX_ISSUED_TOKEN = 16384          # the largest token any issuer check reads: an ID token (design-auth 0.3)
TYPES = ("jwt", "at+jwt", "application/at+jwt")       # `typ` of an access token, in any case (RFC 9068 2.1)
KEY_LOCATORS = ("crit", "jku", "jwk", "x5u", "x5c")   # a token never names where its key comes from (design-auth 0.3)


def verify_issued(token: str, lookup, issuer: str, audience: str, algorithms, now: int,
                  max_size: int = MAX_TOKEN, types=TYPES, issuers_also=()) -> Tuple[str, str]:
    """("ok", the payload's JSON text) or ("fail", code) for a token from an issuer (design-auth 0.3; X-1417), checked
    in this order: the shape (at most `max_size` bytes); the header: `alg` among `algorithms` (never `none` or an
    HMAC algorithm), no `crit`, `jku`, `jwk`, `x5u` or `x5c`, a `typ`, when present, among `types` in any case, a
    `kid`, when present, that is text; the key `lookup(kid, alg)` gives (None: `auth.key_unknown`); the signature; `exp`
    (required) and `nbf` against `now` with LEEWAY seconds; `iss` equal to `issuer`; `aud` naming `audience`."""
    if len(token.encode("utf-8")) > max_size:
        return "fail", "auth.malformed"
    parts = token.split(".")
    if len(parts) != 3:
        return "fail", "auth.malformed"
    raw = [b64url(p) for p in parts]
    if any(r is None for r in raw) or not parts[0] or not parts[1]:
        return "fail", "auth.malformed"
    header = json_object(raw[0])
    if header is None:
        return "fail", "auth.malformed"
    alg = header.get("alg")
    if not isinstance(alg, str) or alg not in algorithms or alg in HMAC_HASHES or alg not in ALGORITHMS:
        return "fail", "auth.algorithm"
    if any(k in header for k in KEY_LOCATORS):
        return "fail", "auth.malformed"
    typ = header.get("typ")
    if "typ" in header and not (isinstance(typ, str) and typ.lower() in types):
        return "fail", "auth.malformed"
    kid = header.get("kid")
    if "kid" in header and not isinstance(kid, str):
        return "fail", "auth.malformed"
    found = lookup(kid, alg)
    if found is None:
        return "fail", "auth.key_unknown"
    if not verify_signature(found.key(alg), (parts[0] + "." + parts[1]).encode("ascii"), raw[2]):
        return "fail", "auth.signature"
    claims = json_object(raw[1])
    if claims is None:
        return "fail", "auth.malformed"
    if "exp" not in claims:
        return "fail", "auth.claims"
    exp = numeric_date(claims["exp"])
    if exp is None:
        return "fail", "auth.claims"
    if now >= exp + LEEWAY:
        return "fail", "auth.expired"
    if "nbf" in claims:
        nbf = numeric_date(claims["nbf"])
        if nbf is None:
            return "fail", "auth.claims"
        if now < nbf - LEEWAY:
            return "fail", "auth.not_yet_valid"
    if claims.get("iss") != issuer and (not isinstance(claims.get("iss"), str) or claims.get("iss") not in issuers_also):
        return "fail", "auth.issuer"
    aud = claims.get("aud")
    if not (aud == audience or (isinstance(aud, list) and audience in aud)):
        return "fail", "auth.audience"
    return "ok", raw[1].decode("utf-8")


def claim(payload: str, name: str, kind: str):
    """The claim `name` of a verified payload when it is of `kind` ("text", "integer" or "flag"), else None."""
    obj = json_object(payload.encode("utf-8"))
    if obj is None or name not in obj:
        return None
    v = obj[name]
    if kind == "text":
        return v if isinstance(v, str) else None
    if kind == "integer":
        n = numeric_date(v)
        return n if n is not None and -(1 << 63) <= n < 1 << 63 else None
    if kind == "flag":
        return v if isinstance(v, bool) else None
    return None


def claim_texts(payload: str, name: str) -> List[str]:
    """The strings of the claim `name` of a verified payload when it is an array of strings, each as it is; else empty,
    so a rule that looks for a role fails closed (X-1417)."""
    obj = json_object(payload.encode("utf-8"))
    v = obj.get(name) if obj is not None else None
    return list(v) if isinstance(v, list) and all(isinstance(x, str) for x in v) else []


def claim_scopes(payload: str) -> List[str]:
    """A verified payload's scopes (RFC 8693 4.2; X-1417): its `scope` claim, then its `scp` claim (Entra ID's string,
    Okta's array), each a string split on spaces, empty pieces dropped, or an array of strings taken as it is; a claim
    of any other form gives none."""
    obj = json_object(payload.encode("utf-8"))
    out: List[str] = []
    for name in ("scope", "scp"):
        v = obj.get(name) if obj is not None else None
        if isinstance(v, str):
            out.extend(s for s in v.split(" ") if s)
        elif isinstance(v, list) and all(isinstance(x, str) for x in v):
            out.extend(v)
    return out


def bearer(authorization: Optional[str]) -> Optional[str]:
    """The token of an `Authorization: Bearer <token>` header (RFC 6750 2.1; the scheme in any case), else None."""
    if authorization is None:
        return None
    scheme, _, token = authorization.partition(" ")
    if scheme.lower() != "bearer" or not token or not re.fullmatch(r"[A-Za-z0-9\-._~+/]+=*", token):
        return None
    return token


def same_key(presented: str, key: str) -> bool:
    """Whether an API key or bearer token equals the configured one, in time that does not depend on where they
    differ (X-887)."""
    return hmac.compare_digest(presented.encode("utf-8"), key.encode("utf-8"))
