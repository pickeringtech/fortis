//! fortis-types: declarations, types and refinements (Language Reference 6, 9), the typed walk of each body.

/// The stack of the thread that runs a toolchain command (`fortisc`, `fortisd`): the checkers recurse over a module's
/// nesting, up to the source quota (fortis_syntax::limits::MAX_NESTING), and a platform's main thread is too small for
/// that on some hosts: 8 MiB on Linux and macOS, whose ARM64 frames are larger (an expression nested 250 deep
/// overflowed it on Linux ARM64), and 1 MiB on Windows (D-2192). Reserved lazily by the platform.
pub const CHECK_STACK: usize = 64 << 20;

pub mod api;
pub mod check;
pub mod coercion_view;
pub mod conversions;
pub mod decls;
pub mod effects;
pub mod effect_report;
pub mod effect_worklist;
pub mod facts;
pub mod heads;
pub mod http;
pub mod incremental;
pub mod owners;
pub mod plans;
pub mod redundant;
pub mod typer;
pub mod intervals;
pub mod known_keys;
pub mod journal;
pub mod literals;
pub mod migrate;
pub mod types;

pub mod testing;

pub mod snapshots;

pub mod future_effects;

pub mod blocks;
pub mod html;
pub mod regex;

pub mod sql;

pub mod architecture;

pub mod diff;

pub mod card;
