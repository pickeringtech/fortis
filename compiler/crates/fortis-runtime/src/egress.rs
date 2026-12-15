//! Which hosts a `Network` reaches: `network.allowHosts(hosts)` (Platform 2.2, 4.6, 8.3; D-1061, X-1359), for the VM
//! and native code. `interpreter/egress.py` is the same rule, and its docstring states it; `tests/cases/http/
//! allowed_hosts.json` checks both.
//!
//! A list is a set of hosts, each read once into the one form it is compared in, so a spelling never decides. What is
//! no host is refused where the list is given, and is never permitted where a connection is made.
//!
//! A narrowed `Network` also judges the addresses a listed name resolves to (Platform 2.2; D-1062, X-1420, for review):
//! each address is in one of six scopes (`Scope`; an IPv6 address that carries IPv4 addresses is in the scope they share,
//! and in none when they do not; one under NAT64's local-use prefix is in none, X-1460),
//! a listed name never reaches a link-local or metadata address or one of scope "none", and a listed name keeps the
//! scopes of its first usable answer in the process (`Scopes`; public alone when that answer has a public address).
//! `tests/cases/http/resolved_hosts.json` checks both languages.

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};

pub const NOT_ALLOWED: &str = "network.not_allowed";
pub const BAD_HOST: &str = "network.bad_host";

/// A host in the form it is compared in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Host {
    /// an IPv4 address, or an IPv6 address that maps none
    Address(IpAddr),
    /// a name in lower case, without the dot that may end it
    Name(String),
}

impl Host {
    /// The host `text` names, or None when it is no host: an IPv4 address in its four decimal parts, an IPv6 address
    /// with or without a URL's brackets, or a name of letters, digits, `.` and `-`. A name whose last label is a number
    /// (`2130706433`, `0x7f.1`, `0177.0.0.1`, `127.1`) is none: the system's resolver reads those as addresses.
    pub fn read(text: &str) -> Option<Host> {
        let v6 = |t: &str| t.parse::<Ipv6Addr>().ok().map(|a| Host::Address(IpAddr::V6(a).to_canonical()));
        if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            return v6(inner);
        }
        if text.contains(':') {
            return v6(text);
        }
        let name = text.strip_suffix('.').unwrap_or(text);
        let b = name.as_bytes();
        let plain = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-');
        let edge = |c: Option<&u8>| c.is_some_and(u8::is_ascii_alphanumeric);
        if !edge(b.first()) || !edge(b.last()) || !b.iter().all(plain) || name.contains("..") {
            return None;
        }
        if number(name.rsplit('.').next().unwrap_or(name)) {
            return text.parse::<Ipv4Addr>().ok().map(|a| Host::Address(IpAddr::V4(a)));
        }
        Some(Host::Name(name.to_ascii_lowercase()))
    }
}

/// Decimal or octal digits, or `0x` and hexadecimal ones: a label the system's resolver reads as a number.
fn number(label: &str) -> bool {
    let digits = !label.is_empty() && label.bytes().all(|c| c.is_ascii_digit());
    let hex = label.strip_prefix("0x").or_else(|| label.strip_prefix("0X")).is_some_and(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
    digits || hex
}

/// The hosts a narrowed `Network` reaches, in order and without repeats. An empty list reaches none.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hosts(Arc<[Host]>);

/// An entry that is no host: its place in the list, never its text, which may hold a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadHost(pub usize);

impl Hosts {
    /// The hosts in both `within` (None: every host) and the list, so narrowing never widens.
    pub fn narrow<T: AsRef<str>>(within: Option<&Hosts>, texts: &[T]) -> Result<Hosts, BadHost> {
        let mut hosts = Vec::with_capacity(texts.len());
        for (i, text) in texts.iter().enumerate() {
            hosts.push(Host::read(text.as_ref()).ok_or(BadHost(i))?);
        }
        hosts.sort_unstable();
        hosts.dedup();
        if let Some(outer) = within {
            hosts.retain(|h| outer.0.binary_search(h).is_ok());
        }
        Ok(Hosts(hosts.into()))
    }

    /// Each host as text that reads back as it: how the VM keeps a list in its values.
    pub fn texts(&self) -> Vec<String> {
        self.0.iter().map(|h| match h {
            Host::Address(a) => a.to_string(),
            Host::Name(n) => n.clone(),
        }).collect()
    }

    /// Whether the list holds the host `text` names; text that is no host is never permitted.
    pub fn permit(&self, text: &str) -> bool {
        Host::read(text).is_some_and(|h| self.0.binary_search(&h).is_ok())
    }
}

/// Whether a `Network` limited to `hosts` (None: one never narrowed) reaches the host `text` names.
pub fn permits(hosts: Option<&Hosts>, text: &str) -> bool {
    hosts.map_or(true, |h| h.permit(text))
}

/// The name TLS sends and checks a certificate for, for a host as a connection names it: without the dot that may end
/// a name, as RFC 6066 3 sends a server's name and as a certificate names hosts, so every TLS client of every backend
/// agrees (rustls drops the dot itself, OpenSSL refuses it; D-3134); an address as it is.
pub fn tls_name(host: &str) -> &str {
    host.strip_suffix('.').unwrap_or(host)
}

/// What a refusal says of `text`: the host, or nothing when it is no host (it may hold a credential).
pub fn shown(text: &str) -> &str {
    if Host::read(text).is_some() { text } else { "" }
}

/// The scope of an address (Platform 2.2; X-1420). An IPv6 address that carries IPv4 addresses (`carried`) is in the
/// scope they share, and in none when they do not (D-3133). An address under NAT64's local-use prefix (64:ff9b:1::/48)
/// is in none: RFC 8215 section 5 lets its translator use any mapping, RFC 7757's explicit ones included, so the address
/// does not determine its destination (X-1460).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    /// 127.0.0.0/8, ::1
    Loopback,
    /// 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 100.64.0.0/10, fc00::/7
    Private,
    /// 169.254.0.0/16, fe80::/10
    LinkLocal,
    /// the addresses clouds serve instance metadata at outside 169.254.0.0/16 (`METADATA`)
    Metadata,
    /// 0.0.0.0/8, ::, 224.0.0.0/4, 240.0.0.0/4 (255.255.255.255 with it), ff00::/8
    Unusable,
    /// every other address
    Public,
}

/// Instance metadata outside the link-local range: Alibaba Cloud, Oracle Cloud, Azure's WireServer, Amazon EC2,
/// Google Cloud, Akamai (Linode) and Scaleway.
const METADATA: [IpAddr; 7] = [
    IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200)),
    IpAddr::V4(Ipv4Addr::new(192, 0, 0, 192)),
    IpAddr::V4(Ipv4Addr::new(168, 63, 129, 16)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)),
    IpAddr::V6(Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xa9fe, 0xa9fe, 0, 0, 0, 0, 1)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0x42, 0, 0, 0, 0, 0, 0x42)),
];

/// Every IPv4 address an IPv6 address may carry, one for each place a translator or tunnel may read one from (D-3133):
/// - the last 32 bits of an IPv4-mapped (::ffff:0:0/96), IPv4-translated (::ffff:0:0:0/96, RFC 2765), NAT64
///   well-known-prefix (64:ff9b::/96, RFC 6052) or IPv4-compatible (::/96, RFC 4291; `::` and `::1` carry none) address;
/// - bits 16 to 47 of a 6to4 address (2002::/16, RFC 3056);
/// - two of a Teredo address (2001::/32, RFC 4380): its client's (the last 32 bits inverted) and its server's (bits 32
///   to 63).
///
/// Every other address carries none, one under NAT64's local-use prefix (64:ff9b:1::/48) included: no reading of its
/// bits determines where its translator sends it, so `Scope::of` puts it in none (X-1460). An operator's own
/// translation prefix is read as ordinary IPv6. tests/cases/http/resolved_hosts.json checks each form in both
/// languages.
pub fn carried(address: Ipv6Addr) -> Vec<Ipv4Addr> {
    let bits = u128::from(address);
    // the 32 bits that start at bit `start`, counted from the address's first
    let at = |start: u32| (bits >> (96 - start)) as u32;
    let four = |n: u32| Ipv4Addr::from(n);
    match address.segments() {
        _ if bits <= 1 => vec![],
        [0, 0, 0, 0, 0, 0xffff, _, _] | [0, 0, 0, 0, 0xffff, 0, _, _] | [0x64, 0xff9b, 0, 0, 0, 0, _, _] | [0, 0, 0, 0, 0, 0, _, _] => vec![four(at(96))],
        [0x2002, ..] => vec![four(at(16))],
        [0x2001, 0, ..] => vec![four(!at(96)), four(at(32))],
        _ => vec![],
    }
}

/// Whether an address is under NAT64's local-use prefix, 64:ff9b:1::/48 (RFC 8215).
fn local_use(address: Ipv6Addr) -> bool {
    matches!(address.segments(), [0x64, 0xff9b, 1, ..])
}

impl Scope {
    pub fn of(address: IpAddr) -> Scope {
        if let IpAddr::V6(a) = address {
            if local_use(a) {
                return Scope::Unusable;
            }
            let mut scopes = carried(a).into_iter().map(|four| Scope::of(IpAddr::V4(four)));
            if let Some(first) = scopes.next() {
                return if scopes.all(|s| s == first) { first } else { Scope::Unusable };
            }
        }
        if METADATA.contains(&address) {
            return Scope::Metadata;
        }
        match address {
            IpAddr::V4(a) => match a.octets() {
                [127, ..] => Scope::Loopback,
                [10, ..] | [192, 168, ..] => Scope::Private,
                [172, b, ..] if (16..=31).contains(&b) => Scope::Private,
                [100, b, ..] if (64..=127).contains(&b) => Scope::Private,
                [169, 254, ..] => Scope::LinkLocal,
                [0, ..] => Scope::Unusable,
                [first, ..] if first >= 224 => Scope::Unusable,
                _ => Scope::Public,
            },
            IpAddr::V6(a) => {
                let first = a.segments()[0];
                if a == Ipv6Addr::LOCALHOST {
                    Scope::Loopback
                } else if a.is_unspecified() || first & 0xff00 == 0xff00 {
                    Scope::Unusable
                } else if first & 0xfe00 == 0xfc00 {
                    Scope::Private
                } else if first & 0xffc0 == 0xfe80 {
                    Scope::LinkLocal
                } else {
                    Scope::Public
                }
            }
        }
    }

    /// The scope's name in the Platform's table: `loopback`, `private`, `link-local`, `metadata`, `none` or `public`.
    pub fn name(self) -> &'static str {
        match self {
            Scope::Loopback => "loopback",
            Scope::Private => "private",
            Scope::LinkLocal => "link-local",
            Scope::Metadata => "metadata",
            Scope::Unusable => "none",
            Scope::Public => "public",
        }
    }

    /// Whether a listed name may reach an address of this scope.
    fn usable(self) -> bool {
        matches!(self, Scope::Loopback | Scope::Private | Scope::Public)
    }
}

/// The scopes of each listed name's first usable answer, kept for the process (rule 2 of Platform 2.2's resolved
/// addresses), and the rule that judges an answer.
#[derive(Debug, Default)]
pub struct Scopes(Mutex<HashMap<String, BTreeSet<Scope>>>);

impl Scopes {
    pub fn new() -> Scopes {
        Scopes::default()
    }

    /// Those of `addresses`, the answer for `host`, that a `Network` limited to `hosts` connects to, in order. A
    /// `Network` never narrowed, and a listed address, keep them all. A listed name keeps only the scopes its first
    /// answer with a usable address recorded: public when that answer had a public address, else its loopback and
    /// private ones, so a name never moves from public to internal, or to a link-local, metadata or unusable address.
    /// An answer with no usable address records nothing, so a failure of the moment does not hold for the process.
    pub fn kept(&self, hosts: Option<&Hosts>, host: &str, addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
        let (Some(_), Some(Host::Name(name))) = (hosts, Host::read(host)) else { return addresses };
        let mut first = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !first.contains_key(&name) {
            let usable: BTreeSet<Scope> = addresses.iter().map(|a| Scope::of(a.ip())).filter(|s| s.usable()).collect();
            if usable.is_empty() {
                return Vec::new();
            }
            first.insert(name.clone(), if usable.contains(&Scope::Public) { BTreeSet::from([Scope::Public]) } else { usable });
        }
        let scopes = &first[&name];
        addresses.into_iter().filter(|a| scopes.contains(&Scope::of(a.ip()))).collect()
    }
}

/// The process's record of first answers.
pub fn record() -> &'static Scopes {
    static RECORD: OnceLock<Scopes> = OnceLock::new();
    RECORD.get_or_init(Scopes::new)
}
