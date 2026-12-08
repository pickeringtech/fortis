//! The Fortis core runtime, implemented once (Delivery Programme 5.3): the exact semantics of the primitive
//! values that both the development VM and native code use, so that the two cannot drift apart.

pub mod auth;
#[cfg(feature = "tokens")]
pub mod auth_ring;
#[cfg(feature = "tokens")]
pub mod passwords;
#[cfg(all(feature = "http", feature = "data"))]
pub mod sessions;
pub mod big;
pub mod boundary;
pub mod client;
pub mod config;
pub mod csrf;
pub mod convert;
pub mod dispatch;
#[cfg(feature = "data")]
#[forbid(unsafe_code)]
pub mod data;
pub mod decimal;
pub mod egress;
pub mod failure;
pub mod float;
mod grapheme_data;
pub mod graphemes;
/// Unicode case mapping and normalisation from one pinned Unicode version, 15.1 (LR 6.6; v0.8 R2 to R4).
pub mod case;
pub mod normalise;
mod unicode_data;
pub mod lifecycle;
pub mod metrics;
pub mod records;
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
