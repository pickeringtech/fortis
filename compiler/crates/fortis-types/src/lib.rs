//! fortis-types: declarations, types and refinements (Language Reference 6, 9), the typed walk of each body.

pub mod api;
pub mod check;
pub mod conversions;
pub mod decls;
pub mod effects;
pub mod effect_report;
pub mod effect_worklist;
pub mod facts;
pub mod incremental;
pub mod owners;
pub mod plans;
pub mod redundant;
pub mod typer;
pub mod intervals;
pub mod journal;
pub mod literals;
pub mod migrate;
pub mod types;

pub mod testing;

pub mod snapshots;

pub mod future_effects;
