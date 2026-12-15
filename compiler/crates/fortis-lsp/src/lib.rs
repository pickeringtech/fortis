//! `fortis lsp` (v0.9 R9; Platform 11.4; X-347: "a thin protocol over [the daemon]"): the language server, LSP 3.17
//! over standard input and output with Content-Length framing, one `fortis_query_db::workspace::Workspace` per
//! package root (the nearest directory holding a `project.yaml`).
//!
//! It serves what the checker's facts support (the integrator's reading of Q3, option A; the hover and definition of
//! a coerced parameter only):
//!
//! - **diagnostics**: each record of the batch check, ranged over the token at its position and carrying the record
//!   itself as the diagnostic's `data`: for an open module of a package, `fortisc check FILE`'s records (the one
//!   per-module path, with its fallbacks; D-1742), each published for the file it names, except a record the package
//!   check does not give, which is about the module and is published on it; for every other file of the package,
//!   `fortisc check DIR`'s records that name it; for a module outside any package, `fortisc check FILE`'s. An open
//!   `.ft` buffer under a package's `src/` or `tests/` that is not on disk is checked as an added module (D-1743). A
//!   document the server cannot check is never left blank: it shows one diagnostic saying why, without `data`, and
//!   the editor is sent the reason (`window/showMessage`);
//! - **quick fixes**: each record's `correction`, as one code action applying its edits;
//! - **formatting**: the whole document as `fortis fmt` prints it, refused as `fmt` refuses;
//! - **the outline**: `fortis view --decls`'s declarations, members under their owner;
//! - **a coerced parameter** (Language Reference 8.5, X-1413): the hover on `name: T coerced by c` shows the type the
//!   body sees, the coercion's head, what callers pass and how it fails, and "go to definition" opens the coercion.
//!
//! Documents are synchronised whole. Changes queued while a check runs are applied together before the next check,
//! and a request is answered after the checks of every change sent before it.

mod outline;
mod rpc;
mod server;
mod text;

pub use outline::symbols;
pub use rpc::{read_message, write_message, ReadError, Reader};
pub use server::{serve, CoercionAt, Host, Server};
pub use text::{lsp_pos, path_of_uri, uri_of_path, Encoding, Pos, Range};
