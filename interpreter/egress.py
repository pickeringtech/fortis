"""Which hosts a `Network` reaches: `network.allowHosts(hosts)` (Platform 2.2, 4.6, 8.3; D-1061, X-1359).

A list is a set of hosts, each read once into the one form it is compared in, so a spelling never decides:

- an address, `("address", ...)`: an IPv4 address in its four decimal parts, or an IPv6 address in any spelling, with or
  without the brackets a URL writes; an IPv4-mapped IPv6 address is the IPv4 address it maps;
- a name, `("name", ...)`: letters, digits, `.` and `-` as a URL's host has them, in lower case, without the dot that may
  end it. A name whose last label is a number (`2130706433`, `0x7f.1`, `0177.0.0.1`, `127.1`) is no name: the system's
  resolver reads those as addresses, so none of them is a host here.

Anything else is no host. `None` stands for a `Network` that was never narrowed. fortis-runtime's egress.rs is the same
rule for the VM and native code; tests/cases/http/allowed_hosts.json checks both.

A narrowed `Network` also judges the addresses a listed name resolves to (Platform 2.2; D-1062, X-1420, for review):
each address is in one of six scopes (`scope`; an IPv6 address that carries IPv4 addresses is in the scope they share,
and in none when they do not; one under NAT64's local-use prefix is in none, X-1460), a
listed name never reaches a link-local or metadata address or one of scope "none", and a listed name keeps the scopes
of its first usable answer in the process (`Scopes`; public alone when that answer has a public address), so a later
answer cannot move it to another scope. tests/cases/http/resolved_hosts.json checks both languages."""
from __future__ import annotations

import ipaddress
import re
import threading
from typing import Dict, FrozenSet, Iterable, List, Optional, Tuple

NOT_ALLOWED = "network.not_allowed"
BAD_HOST = "network.bad_host"

NAME = re.compile(r"[A-Za-z0-9](?:[A-Za-z0-9.-]*[A-Za-z0-9])?")
NUMBER = re.compile(r"[0-9]+|0[xX][0-9A-Fa-f]*")
Host = Tuple[str, object]
Hosts = Optional[FrozenSet[Host]]


class BadHost(Exception):
    """An entry that is no host: its place in the list, never its text, which may hold a credential."""

    def __init__(self, index: int):
        super().__init__(BAD_HOST)
        self.index = index


def _address(text: str, kind) -> Optional[Host]:
    if "%" in text:                                      # a zone is no part of a host (Python's parser takes one)
        return None
    try:
        a = kind(text)
    except ValueError:
        return None
    mapped = a.ipv4_mapped if a.version == 6 else None
    return ("address", a if mapped is None else mapped)


def read(text: str) -> Optional[Host]:
    """The host `text` names, in the form it is compared in, or None when it is no host."""
    if text.startswith("[") and text.endswith("]"):
        return _address(text[1:-1], ipaddress.IPv6Address)
    if ":" in text:
        return _address(text, ipaddress.IPv6Address)
    name = text[:-1] if text.endswith(".") else text
    if NAME.fullmatch(name) is None or ".." in name:
        return None
    if NUMBER.fullmatch(name.rsplit(".", 1)[-1]) is not None:
        return _address(text, ipaddress.IPv4Address)
    return ("name", name.lower())


def narrow(within: Hosts, texts: Iterable[str]) -> Hosts:
    """The hosts in both `within` and the list: narrowing never widens. Raises `BadHost` for an entry that is no host."""
    hosts = set()
    for i, text in enumerate(texts):
        host = read(text)
        if host is None:
            raise BadHost(i)
        hosts.add(host)
    return frozenset(hosts) if within is None else within & hosts


def permits(hosts: Hosts, text: str) -> bool:
    """Whether a `Network` limited to `hosts` reaches the host `text` names; text that is no host is never permitted."""
    return hosts is None or read(text) in hosts


def tls_name(host: str) -> str:
    """The name TLS sends and checks a certificate for, for a host as a connection names it: without the dot that may
    end a name, as RFC 6066 3 sends a server's name and as a certificate names hosts, so every TLS client of every
    backend agrees (rustls drops the dot itself, OpenSSL refuses it; D-3134); an address as it is."""
    return host[:-1] if host.endswith(".") else host


def shown(text: str) -> str:
    """What a refusal says of `text`: the host, or nothing when it is no host (it may hold a credential)."""
    return "" if read(text) is None else text


# The scopes of an address (Platform 2.2; X-1420). An IPv6 address that carries IPv4 addresses (`carried`) is in the
# scope they share, and in none when they do not (D-3133). An address under NAT64's local-use prefix (64:ff9b:1::/48)
# is in none: RFC 8215 section 5 lets its translator use any mapping, RFC 7757's explicit ones included, so the address
# does not determine its destination (X-1460). The addresses clouds serve instance metadata at outside 169.254.0.0/16
# are of scope "metadata".
LOOPBACK, PRIVATE, LINK_LOCAL, METADATA, NONE, PUBLIC = "loopback", "private", "link-local", "metadata", "none", "public"
USABLE = (LOOPBACK, PRIVATE, PUBLIC)            # the scopes a listed name may reach
_SCOPES = tuple((ipaddress.ip_network(n), s) for n, s in (
    ("127.0.0.0/8", LOOPBACK), ("::1/128", LOOPBACK),
    ("10.0.0.0/8", PRIVATE), ("172.16.0.0/12", PRIVATE), ("192.168.0.0/16", PRIVATE), ("100.64.0.0/10", PRIVATE),
    ("fc00::/7", PRIVATE),
    ("169.254.0.0/16", LINK_LOCAL), ("fe80::/10", LINK_LOCAL),
    ("0.0.0.0/8", NONE), ("::/128", NONE), ("224.0.0.0/4", NONE), ("ff00::/8", NONE), ("240.0.0.0/4", NONE)))
# Instance metadata outside the link-local range: Alibaba Cloud, Oracle Cloud, Azure's WireServer, Amazon EC2,
# Google Cloud, Akamai (Linode) and Scaleway.
_METADATA = frozenset(ipaddress.ip_address(a) for a in (
    "100.100.100.200", "192.0.0.192", "168.63.129.16",
    "fd00:ec2::254", "fd20:ce::254", "fd00:a9fe:a9fe::1", "fd00:42::42"))
# The IPv6 prefixes whose addresses carry IPv4 addresses, and where each sits: a list of places, each the pieces of the
# address's bits, (first bit, width), that make the IPv4 address in order, and whether its bits are inverted.
# IPv4-mapped, IPv4-translated (RFC 2765), NAT64's well-known prefix (RFC 6052) and IPv4-compatible (RFC 4291) carry
# one, in their last 32 bits; 6to4 (RFC 3056) one, in bits 16 to 47; Teredo (RFC 4380) two, its client's (the last 32
# bits inverted) and its server's (bits 32 to 63). An address under NAT64's local-use prefix carries none that its bits
# determine (`scope` puts it in none, X-1460), and an operator's own translation prefix is read as ordinary IPv6.
# fortis-runtime's `carried` is the same table.
_CARRIERS = tuple((ipaddress.ip_network(n), places) for n, places in (
    ("::ffff:0:0/96", [([(96, 32)], False)]), ("::ffff:0:0:0/96", [([(96, 32)], False)]),
    ("64:ff9b::/96", [([(96, 32)], False)]), ("::/96", [([(96, 32)], False)]),
    ("2002::/16", [([(16, 32)], False)]),
    ("2001::/32", [([(96, 32)], True), ([(32, 32)], False)])))


def carried(a) -> List[ipaddress.IPv4Address]:
    """Every IPv4 address an IPv6 address may carry, one for each place a translator or tunnel may read one from
    (D-3133); none for any other address, and for `::` and `::1`."""
    if a.version != 6 or int(a) <= 1:
        return []
    n = int(a)
    for net, places in _CARRIERS:
        if a in net:
            out = []
            for pieces, inverted in places:
                v = 0
                for first, width in pieces:
                    v = (v << width) | ((n >> (128 - first - width)) & ((1 << width) - 1))
                out.append(ipaddress.IPv4Address(v ^ 0xFFFFFFFF if inverted else v))
            return out
    return []


_LOCAL_USE = ipaddress.ip_network("64:ff9b:1::/48")     # NAT64's local-use prefix (RFC 8215)


def _scope_of(a) -> str:
    if a in _METADATA:
        return METADATA
    return next((s for n, s in _SCOPES if a.version == n.version and a in n), PUBLIC)


def scope(text: str) -> str:
    """`loopback`, `private`, `link-local`, `metadata`, `none` or `public`: the scope of the address `text` writes (an
    IPv6 zone, `%...`, set aside). An IPv6 address that carries IPv4 addresses is in the scope they share, and in none
    when they do not; one under NAT64's local-use prefix is in none (X-1460)."""
    a = ipaddress.ip_address(text.split("%", 1)[0])
    if a.version == 6 and a in _LOCAL_USE:
        return NONE
    four = carried(a)
    if not four:
        return _scope_of(a)
    scopes = {_scope_of(f) for f in four}
    return scopes.pop() if len(scopes) == 1 else NONE


class Scopes:
    """The scopes of each listed name's first usable answer, kept for the process (rule 2 of Platform 2.2's resolved
    addresses), and the rule that judges an answer."""

    def __init__(self):
        self._lock = threading.Lock()
        self._first: Dict[str, FrozenSet[str]] = {}

    def kept(self, hosts: Hosts, host: str, addresses: List[str]) -> List[str]:
        """Those of `addresses`, the answer for `host`, that a `Network` limited to `hosts` connects to, in order. A
        `Network` never narrowed, and a listed address, keep them all. A listed name keeps only the scopes its first
        answer with a usable address recorded: public when that answer had a public address, else its loopback and
        private ones, so a name never moves from public to internal, or to a link-local, metadata or unusable address.
        An answer with no usable address records nothing, so a failure of the moment does not hold for the process."""
        name = read(host)
        if hosts is None or name is None or name[0] != "name":
            return list(addresses)
        scopes = [scope(a) for a in addresses]
        with self._lock:
            first = self._first.get(name[1])
            if first is None:
                usable = frozenset(s for s in scopes if s in USABLE)
                if not usable:
                    return []
                first = frozenset((PUBLIC,)) if PUBLIC in usable else usable
                self._first[name[1]] = first
        return [a for a, s in zip(addresses, scopes) if s in first]


RECORD = Scopes()
