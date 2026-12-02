//! Framework-free syntax and command contracts for the OpenCompany VFS shell.
//!
//! The parser consumes a virtual command line and emits inert pipeline values.
//! It does not consult the host environment, spawn processes, or resolve paths.

mod budget;
mod diff;
mod effect;
mod error;
mod execute;
mod filesystem;
mod lexer;
mod options;
mod paging;
mod path;
mod printf;
mod redirect;
mod reference;
mod sed;
mod syntax;

pub use budget::DisplayBudget;
pub use diff::{DiffOptions, LineDiff};
pub use effect::{Effect, classify_effect};
pub use error::ShellError;
pub use execute::{Execution, Limits, execute};
pub use filesystem::{Content, Entry, FileKind, Filesystem, WriteAuthorization};
pub use lexer::{STATUS_PLACEHOLDER, parse};
pub use options::{Options, parse_options};
pub use paging::{CursorBinding, CursorPayload};
pub use path::normalize_path;
pub use printf::{PrintfValue, awk_printf, shell_printf};
pub use reference::{CommandSpec, Reference, reference};
pub use sed::SedProgram;
pub use syntax::{Command, Connector, Group, Redirect, RedirectMode, Stream};
