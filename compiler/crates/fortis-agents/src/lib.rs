//! `fortis agents` (Platform 11.4; X-1416, for review): a package's briefing for AI agents, the part of its
//! `AGENTS.md` between a `<!-- BEGIN fortis agents v1 ... -->` line and a `<!-- END fortis agents -->` line, generated
//! from the checked package. It states facts other tools already derive, from the same derivations (`gather`): what
//! the package is and the authority it takes; its routes with their `auth:`, caller, parameters, answers and
//! `failures:`; its errors; its modules with their summaries and authority; its checked architecture; the schemas its
//! `/metrics` counts; and the commands to run. Nothing in it changes on a routine edit (no line number, count, effect,
//! version or date), the same package gives the same bytes on every host, and the part of a package named N is the
//! part of one named `starter` with every `starter` replaced by N.
//!
//! - `gather` reads the facts; `render` writes the part (`part`) or one section whole (`section`);
//! - `caps` holds the limits: the cells' caps, the tables' row caps and the 16 KiB ceiling;
//! - `markers` finds the part in `AGENTS.md`, says what `--check` finds there, and writes it (`--write`), keeping every
//!   byte outside the markers.
//!
//! The command is fortisc's (`agents_cmd`), the MCP tool `agents` fortis-mcp's; both call this crate in process, so
//! nothing starts a process or opens a connection.

pub mod caps;
pub mod facts;
pub mod gather;
pub mod markers;
pub mod render;

pub use facts::Facts;
pub use gather::gather;
pub use render::{part, section, SECTIONS};
