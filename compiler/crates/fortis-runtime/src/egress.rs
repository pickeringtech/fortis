//! Which hosts a `Network` reaches: `network.allowHosts(hosts)` (Platform 2.2, 4.6, 8.3; D-1061, X-1359), for the VM
//! and native code. `interpreter/egress.py` is the same rule, and its docstring states it; `tests/cases/http/
//! allowed_hosts.json` checks both.
//!
//! A list is a set of hosts, each read once into the one form it is compared in, so a spelling never decides. What is
//! no host is refused where the list is given, and is never permitted where a connection is made.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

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

/// What a refusal says of `text`: the host, or nothing when it is no host (it may hold a credential).
pub fn shown(text: &str) -> &str {
    if Host::read(text).is_some() { text } else { "" }
}
