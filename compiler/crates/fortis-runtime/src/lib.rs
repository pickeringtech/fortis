//! The Fortis core runtime, implemented once (Delivery Programme 5.3): the exact semantics of the primitive
//! values that both the development VM and native code use, so that the two cannot drift apart.

pub mod auth;
#[cfg(feature = "tokens")]
pub mod auth_ring;
#[cfg(feature = "tokens")]
pub mod passwords;
/// OpenID Connect issuers' key sets for the token verifiers (design-auth 0.2; X-1417).
#[cfg(feature = "tokens")]
pub mod issuers;
/// `fortis.security.testing`'s local issuer (design-auth 0.6; X-1417): test builds alone.
#[cfg(feature = "testing")]
pub mod test_issuer;
#[cfg(all(feature = "http", feature = "data"))]
pub mod sessions;
/// OpenID Connect sign-in (`fortis.security.openid`; Platform 8.4; X-1418): the flows, through the data kit's SQLite,
/// and the token request, through the HTTP client.
#[cfg(all(feature = "http", feature = "data"))]
pub mod openid;
pub mod big;
pub mod boundary;
pub mod client;
/// Looking hosts up and connecting to them, for the client, the mailer and `network.resolve` (Platform 2.2; X-1420).
#[forbid(unsafe_code)]
pub mod connect;
pub mod config;
pub mod csrf;
pub mod convert;
/// The cron text of `@schedule(cron:)`: its parser and next occurrence, shared by the checker and the job runner
/// (Platform 5.5; v1.1, X-1410).
#[forbid(unsafe_code)]
pub mod cron;
pub mod dispatch;
#[cfg(feature = "data")]
#[forbid(unsafe_code)]
pub mod data;
pub mod decimal;
pub mod egress;
pub mod failure;
/// The files an application serves beside its routes (`files:`; Platform 4.2; X-1366).
#[forbid(unsafe_code)]
pub mod files;
pub mod float;
mod grapheme_data;
pub mod graphemes;
/// Unicode case mapping and normalisation from one pinned Unicode version, 15.1 (LR 6.6; v0.8 R2 to R4).
pub mod case;
pub mod normalise;
mod unicode_data;
pub mod lifecycle;
/// The mail kit: addresses, messages, the outbox and the SMTP session (Platform 4.7; X-1419).
pub mod mail;
/// The mail kit's SMTP session (Platform 4.7; X-1419).
pub mod smtp;
/// The host's jobs and schedules, kept in memory (Platform 5.5; X-1410): the runner and a test's driver.
#[forbid(unsafe_code)]
pub mod jobs;
pub mod metrics;
/// The HTTP client's connections, kept for later requests (Platform 4.6.1; X-1420).
#[forbid(unsafe_code)]
pub mod pool;
/// Multipart form bodies: uploads (Platform 4.2; X-1408).
#[forbid(unsafe_code)]
pub mod multipart;
pub mod record_text;
pub mod records;
/// The `regex` binding's engine: parser, checker and Pike VM (LR 16.2; X-145, X-1405).
pub mod regex;
/// The HTTP host on the vendored Tokio and hyper (v0.3 R1, R3), only with the `http` feature (X-930).
#[cfg(feature = "http")]
#[forbid(unsafe_code)]
pub mod server;
/// The program's thread as the host's handlers, for the VM and native code (v0.3 R1, R5; X-923).
#[cfg(feature = "http")]
#[forbid(unsafe_code)]
pub mod relay;
/// What an HTTPS listener presents: a certificate chain and its key (v0.3 Q10; X-942).
#[cfg(feature = "http")]
#[forbid(unsafe_code)]
pub mod tls;

pub mod json;
pub mod telemetry;
pub mod tracing;
pub mod timing;
pub mod output;
pub mod text;
pub mod time;

pub use decimal::{DecError, Decimal, Rounding};

pub mod testing;

pub mod snapshot;

/// Test resources and the file-system confinement whose opens follow no link (D-1305): standard library only.
#[forbid(unsafe_code)]
pub mod test_capabilities;

pub mod web;

pub mod request_limits;
