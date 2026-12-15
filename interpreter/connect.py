"""Looking a host up and connecting to it: the one connect function of the HTTP client, the mailer and
`network.resolve` (Platform 2.2, 4.6; D-1062, X-1420, for review). fortis-runtime's connect.rs is the same algorithm
for the VM and native code; tests/cases/http/connect.json and resolved_hosts.json check both through the seams below.

1. **No lookup** for an address, or for `localhost` and names ending in `.localhost` (with or without a final dot),
   which are 127.0.0.1 and ::1, in that order (RFC 6761 6.3).
2. **The system's resolver** otherwise (`getaddrinfo` for a stream socket in any family), so `/etc/hosts`, search
   domains and the name service switch apply as for every other program; Fortis keeps no cache of its own.
3. **Off the calling thread**, on a helper thread, so the call's deadline bounds the lookup: past it the call fails
   (`Late`) and the answer, when it comes, is dropped. At most `MAX_LOOKUPS` lookups run at once in a process; one
   more waits for a helper within its own deadline. No address, or a resolver's failure, is `Unreachable`.
4. **The `Network`'s rules on the addresses** (egress.py's `Scopes`): a test's `Network` keeps loopback addresses only,
   a narrowed one judges a listed name's addresses; none left is `NotAllowed` (`Unreachable` for a test's). The
   addresses judged are the addresses raced: the HTTP client, the mailer and PostgreSQL connect through here.
5. **Happy eyeballs** (RFC 8305 section 4, a first address family count of 1): the addresses in the system's order,
   interleaved by family, at most `MAX_ATTEMPTS`; each attempt starts `ATTEMPT_DELAY_NS` after the one before, or at once
   when one fails; attempts already started go on, the first connection made wins and the others are closed. Every
   attempt failing before the deadline is `Unreachable`; the deadline passing first is `Late`. The attempts are
   non-blocking sockets on the calling thread, and those still under way when the race ends are closed; connect.rs
   makes each on a thread of its own, at most `MAX_CONNECTING` at once in the process (D-3131)."""
from __future__ import annotations

import errno
import ipaddress
import selectors
import socket
import threading
import time
from typing import Callable, List, Optional, Tuple

from interpreter import egress

MAX_LOOKUPS = 16
ATTEMPT_DELAY_NS = 250_000_000  # between the starts of two attempts
MAX_ATTEMPTS = 8
RESOLVE_TIMEOUT_NS = 10 * 10**9  # `network.resolve`'s deadline, or the enclosing request's when that is sooner
LOCALHOST = ("127.0.0.1", "::1")
# a non-blocking connect that has started (Windows says WSAEWOULDBLOCK, 10035)
_PENDING = {errno.EINPROGRESS, errno.EWOULDBLOCK, errno.EAGAIN, errno.EALREADY, 10035}

Address = Tuple[int, tuple]     # (family, sockaddr), as getaddrinfo gives them
Resolver = Callable[[str, int], List[Address]]


class Late(Exception):
    """The deadline passed."""


class Unreachable(Exception):
    """No address, or no connection to any."""


class NotAllowed(Exception):
    """The `Network`'s rules left no address of the name."""


def text_of(addr: Address) -> str:
    """The address an (family, sockaddr) pair names, as text without a zone: an IPv4-mapped IPv6 address ends in its
    IPv4 form, as fortis-runtime writes it."""
    a = ipaddress.ip_address(addr[1][0].split("%", 1)[0])
    if a.version == 6 and a.ipv4_mapped is not None:
        return f"::ffff:{a.ipv4_mapped}"
    return str(a)


def sockaddr(text: str, port: int) -> Address:
    """The (family, sockaddr) pair of an address written as text."""
    a = ipaddress.ip_address(text)
    return (socket.AF_INET6, (str(a), port, 0, 0)) if a.version == 6 else (socket.AF_INET, (str(a), port))


def localhost(host: str) -> bool:
    """`localhost` or a name ending in `.localhost`, in any case and with or without the dot that may end a name, as
    `allowHosts` reads a name: loopback without a lookup (RFC 6761 6.3)."""
    h = host.lower()
    h = h[:-1] if h.endswith(".") else h
    return h == "localhost" or h.endswith(".localhost")


def literal(host: str) -> Optional[List[str]]:
    """The addresses `host` has without a lookup, or None when it needs one."""
    if localhost(host):
        return list(LOCALHOST)
    try:
        a = ipaddress.ip_address(host)
    except ValueError:
        return None
    return [f"::ffff:{a.ipv4_mapped}" if a.version == 6 and a.ipv4_mapped is not None else str(a)]


def system(host: str, port: int) -> List[Address]:
    """The system's resolver: each address once, in its order."""
    out: List[Address] = []
    for family, _, _, _, addr in socket.getaddrinfo(host, port, type=socket.SOCK_STREAM):
        if family in (socket.AF_INET, socket.AF_INET6) and (family, addr) not in out:
            out.append((family, addr))
    return out


SLOTS = threading.BoundedSemaphore(MAX_LOOKUPS)     # the helpers a process's lookups share


def lookup(host: str, port: int, deadline: float, resolver: Optional[Resolver] = None,
           slots: Optional[threading.BoundedSemaphore] = None) -> List[Address]:
    """The addresses of `host`, by the deadline (`time.monotonic()` seconds)."""
    fixed = literal(host)
    if fixed is not None:
        return [sockaddr(t, port) for t in fixed]
    resolver = resolver or system
    slots = slots or SLOTS
    if time.monotonic() >= deadline:                # past it, no helper is taken and nothing is asked
        raise Late()
    if not slots.acquire(timeout=max(0.0, deadline - time.monotonic())):
        raise Late()
    answer: dict = {}
    done = threading.Event()

    def work():
        try:
            answer["addresses"] = resolver(host, port)
        except (OSError, UnicodeError, ValueError):
            answer["addresses"] = []
        finally:
            slots.release()
            done.set()
    try:
        threading.Thread(target=work, name="fortis-lookup", daemon=True).start()
    except RuntimeError:
        slots.release()
        raise Unreachable()
    if not done.wait(max(0.0, deadline - time.monotonic())):
        raise Late()
    if not answer["addresses"]:
        raise Unreachable()
    return answer["addresses"]


def permitted(addresses: List[Address], host: str, hosts: egress.Hosts, loopback: bool,
              record: Optional[egress.Scopes] = None) -> List[Address]:
    """Those of `addresses` the `Network`'s rules let a connection reach, in order; raises when none is left."""
    if loopback:
        addresses = [a for a in addresses if egress.scope(text_of(a)) == egress.LOOPBACK]
        if not addresses:
            raise Unreachable()
    texts = (record or egress.RECORD).kept(hosts, host, [text_of(a) for a in addresses])
    kept = [a for a in addresses if text_of(a) in texts]
    if not kept:
        raise NotAllowed()
    return kept


def interleaved(addresses: List[Address]) -> List[Address]:
    """The first address, then the first of the other family, then the second of the first, and so on, at most
    `MAX_ATTEMPTS` of them."""
    if not addresses:
        return []
    first = [a for a in addresses if a[0] == addresses[0][0]]
    other = [a for a in addresses if a[0] != addresses[0][0]]
    out: List[Address] = []
    for i in range(max(len(first), len(other))):
        out.extend(x[i] for x in (first, other) if i < len(x))
    return out[:MAX_ATTEMPTS]


class Sockets:
    """The connector: non-blocking sockets, watched with a selector."""

    def __init__(self):
        self.selector = selectors.DefaultSelector()

    @staticmethod
    def now() -> int:
        return time.monotonic_ns()

    def start(self, index: int, addr: Address):
        """A socket connected at once, None for an attempt under way, or False for one that failed at once."""
        s = None
        try:
            s = socket.socket(addr[0], socket.SOCK_STREAM)
            s.setblocking(False)
            err = s.connect_ex(addr[1])
            if err == 0:
                return s
            if err in _PENDING:
                self.selector.register(s, selectors.EVENT_WRITE, index)
                return None
        except (OSError, ValueError):
            pass
        if s is not None:
            s.close()
        return False

    def wait(self, timeout_ns: int) -> List[Tuple[int, Optional[socket.socket]]]:
        """The attempts that finished within the timeout: each its index and its socket, or None when it failed."""
        out = []
        for key, _ in self.selector.select(max(0, timeout_ns) / 1e9):
            s = key.fileobj
            self.selector.unregister(s)
            try:
                err = s.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR)
            except OSError:
                err = -1
            if err == 0:
                out.append((key.data, s))
            else:
                s.close()
                out.append((key.data, None))
        return out

    def close(self, conn) -> None:
        conn.close()

    def finish(self) -> None:
        """Closes the attempts still under way."""
        for key in list(self.selector.get_map().values()):
            key.fileobj.close()
        self.selector.close()


def race(addresses: List[Address], deadline_ns: int, connector=None):
    """The first connection made to one of `addresses` (happy eyeballs), by the deadline on the connector's clock (its
    `now()`, in nanoseconds)."""
    connector = connector or Sockets()
    order = interleaved(addresses)
    started = running = 0
    next_at = connector.now()
    try:
        while True:
            now = connector.now()
            if started < len(order) and (running == 0 or now >= next_at):
                if now >= deadline_ns:
                    raise Late()
                got = connector.start(started, order[started])
                started += 1
                if got is None:
                    running += 1
                    next_at = now + ATTEMPT_DELAY_NS
                elif got is False:
                    next_at = now
                else:
                    return got
                continue
            if running == 0:                        # the last attempt failed: as the deadline passed, or before it
                raise Late() if now >= deadline_ns else Unreachable()
            left = deadline_ns - now
            if left <= 0:
                raise Late()
            finished = connector.wait(left if started == len(order) else min(left, next_at - now))
            won = None
            for _, conn in finished:
                running -= 1
                if conn is None:
                    next_at = connector.now()
                elif won is None:
                    won = conn
                else:
                    connector.close(conn)
            if won is not None:
                return won
    finally:
        connector.finish()


def connect(host: str, port: int, deadline: float, hosts: egress.Hosts = None, loopback: bool = False,
            resolver: Optional[Resolver] = None, connector=None, record: Optional[egress.Scopes] = None):
    """A blocking socket connected to `host` (a URL's host: a name in lower case or an address), by the deadline
    (`time.monotonic()` seconds), within the `Network`'s rules. The caller has judged the host's name already (its list,
    a test's loopback limit). Raises `Late`, `Unreachable` or `NotAllowed`."""
    addresses = permitted(lookup(host, port, deadline, resolver), host, hosts, loopback, record)
    s = race(addresses, int(deadline * 1e9), connector)
    s.setblocking(True)
    return s


def resolve(hosts: egress.Hosts, loopback: bool, host: str, timeout_ns: int = RESOLVE_TIMEOUT_NS,
            resolver: Optional[Resolver] = None, record: Optional[egress.Scopes] = None):
    """`network.resolve(host)`: the first address the system's resolver gives for `host` that the `Network`'s rules
    permit, as text, or a failure (code, host): `network.not_allowed` for a host outside the list or one whose every
    address the rules refuse, `network.unreachable` for no address, a lookup past its deadline, or with a test's
    `Network` a host that is not loopback (before any lookup)."""
    if not egress.permits(hosts, host):
        return None, (egress.NOT_ALLOWED, egress.shown(host))
    unreachable = (None, ("network.unreachable", host))
    read = egress.read(host)
    if read is None:
        return unreachable
    if read[0] == "address":
        name = str(read[1])
    else:
        name = read[1]
    if loopback and not (localhost(name) or (read[0] == "address" and read[1].is_loopback)):
        return unreachable
    if timeout_ns <= 0:
        return unreachable
    try:
        found = lookup(name, 0, time.monotonic() + timeout_ns / 1e9, resolver)
        return text_of(permitted(found, host, hosts, loopback, record)[0]), None
    except NotAllowed:
        return None, (egress.NOT_ALLOWED, host)
    except (Late, Unreachable):
        return unreachable
