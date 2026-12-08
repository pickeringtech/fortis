"""Which hosts a `Network` reaches: `network.allowHosts(hosts)` (Platform 2.2, 4.6, 8.3; D-1061, X-1359).

A list is a set of hosts, each read once into the one form it is compared in, so a spelling never decides:

- an address, `("address", ...)`: an IPv4 address in its four decimal parts, or an IPv6 address in any spelling, with or
  without the brackets a URL writes; an IPv4-mapped IPv6 address is the IPv4 address it maps;
- a name, `("name", ...)`: letters, digits, `.` and `-` as a URL's host has them, in lower case, without the dot that may
  end it. A name whose last label is a number (`2130706433`, `0x7f.1`, `0177.0.0.1`, `127.1`) is no name: the system's
  resolver reads those as addresses, so none of them is a host here.

Anything else is no host. `None` stands for a `Network` that was never narrowed. fortis-runtime's egress.rs is the same
rule for the VM and native code; tests/cases/http/allowed_hosts.json checks both."""
from __future__ import annotations

import ipaddress
import re
from typing import FrozenSet, Iterable, Optional, Tuple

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


def shown(text: str) -> str:
    """What a refusal says of `text`: the host, or nothing when it is no host (it may hold a credential)."""
    return "" if read(text) is None else text
