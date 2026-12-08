"""Fixed scrypt password storage (Platform 8.2; X-999, X-1010)."""
import base64
import hashlib
import hmac
import os
import re

PREFIX = '$scrypt$ln=17,r=8,p=1$'


def derive(password, salt):
    return hashlib.scrypt(password.encode('utf-8'), salt=salt, n=1 << 17, r=8, p=1,
                          maxmem=256 * 1024 * 1024, dklen=32)


def encode(raw):
    return base64.b64encode(raw).decode('ascii').rstrip('=')


def parse(text):
    if not isinstance(text, str) or not text.startswith(PREFIX) or len(text) != len(PREFIX) + 66:
        return None
    parts = text[len(PREFIX):].split('$')
    if len(parts) != 2 or [len(p) for p in parts] != [22, 43]:
        return None
    if any(not re.fullmatch('[A-Za-z0-9+/]+', p) for p in parts):
        return None
    raw = [base64.b64decode(p + '=' * (-len(p) % 4), validate=True) for p in parts]
    return raw if all(encode(r) == p for r, p in zip(raw, parts)) else None


def hash_password(password):
    salt = os.urandom(16)
    return PREFIX + encode(salt) + '$' + encode(derive(password, salt))


def matches(text, password):
    parts = parse(text)
    return parts is not None and hmac.compare_digest(derive(password, parts[0]), parts[1])


def dummy_match(password):
    derive(password, bytes(16))
    return False
