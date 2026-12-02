//! Framework-free syntax and command contracts for the OpenCompany VFS shell.
//!
//! The parser consumes a virtual command line and emits inert pipeline values.
//! It does not consult the host environment, spawn processes, or resolve paths.

mod awk;
mod budget;
mod diff;
mod effect;
mod error;
mod execute;
mod filesystem;
mod jq;
mod lexer;
mod options;
mod paging;
mod path;
mod printf;
mod redirect;
mod reference;
mod run_options;
mod sed;
mod session;
mod sql;
mod syntax;
mod transform;

pub use budget::DisplayBudget;
pub use diff::{DiffOptions, LineDiff};
pub use effect::{Effect, classify_effect, write_action};
pub use error::ShellError;
pub use execute::{
    CommandContext, CommandHelp, CommandRegistry, Execution, Limits, RuntimeCommand as Command,
    Segment as CommandOutput, execute, execute_registered, execute_with_cursor,
    execute_with_options,
};
pub use filesystem::{
    Content, Entry, FileKind, Filesystem, ListPage, LiteralSearch, Mutation, MutationResult,
    PageLimits, ReadPage, WriteAuthorization,
};
pub use lexer::{STATUS_PLACEHOLDER, parse};
pub use options::{Options, parse_options};
pub use paging::{CursorBinding, CursorPayload};
pub use path::normalize_path;
pub use printf::{PrintfValue, awk_printf, shell_printf};
pub use reference::{CommandSpec, Reference, reference};
pub use run_options::{
    ChangeDetail, ExecutionMode, ExecutionOptions, IntendedChange, ItemOutcome, ItemReceipt,
};
pub use sed::SedProgram;
pub use session::{Session, SessionOptions, Variable};
pub use sql::{SqlArgs, SqlOutputFormat, sql_segment};
pub use syntax::{
    Command as SimpleCommand, Connector, Group, Pipeline, Redirect, RedirectMode, Script, Stage,
    Stream, parse_script,
};
