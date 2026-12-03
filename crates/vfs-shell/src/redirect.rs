//! Descriptor duplication, stream delivery, and redirect write ordering.

use crate::{Redirect, RedirectMode, Stream};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination<'a> {
    Output,
    Error,
    Null,
    File(&'a str, RedirectMode),
}

/// Each duplication snapshots the destination as it exists at that point.
pub(crate) struct Descriptors<'a> {
    stdout: Destination<'a>,
    stderr: Destination<'a>,
}

impl<'a> Descriptors<'a> {
    pub(crate) fn resolve(redirects: &'a [Redirect]) -> Self {
        let mut plan = Self {
            stdout: Destination::Output,
            stderr: Destination::Error,
        };
        for redirect in redirects {
            if redirect.stream == Stream::Stdin {
                continue;
            }
            let destination = if redirect.mode == RedirectMode::Merge {
                if redirect.path == "&1" {
                    plan.stdout
                } else {
                    plan.stderr
                }
            } else if redirect.path == "/dev/null" {
                Destination::Null
            } else {
                Destination::File(&redirect.path, redirect.mode)
            };
            match redirect.stream {
                Stream::Stdout => plan.stdout = destination,
                Stream::Stderr => plan.stderr = destination,
                Stream::Stdin => {}
            }
        }
        plan
    }

    pub(crate) fn shows_stdout(&self) -> bool {
        self.stdout == Destination::Output
    }

    pub(crate) fn handles_error(&self) -> bool {
        self.stderr != Destination::Error
    }

    /// The shell opens even superseded targets, in first-appearance order.
    /// Empty writes on failure are skipped, preserving the existing files.
    pub(crate) fn deliver(
        &self,
        output: &[u8],
        warning: &str,
        error: Option<&str>,
        redirects: &'a [Redirect],
    ) -> Delivery<'a> {
        let mut delivery = Delivery::default();
        for r in redirects {
            if r.stream != Stream::Stdin
                && r.mode != RedirectMode::Merge
                && r.path != "/dev/null"
                && !delivery.writes.iter().any(|w| w.path == r.path)
            {
                delivery.writes.push(Write {
                    path: &r.path,
                    mode: r.mode,
                    bytes: Vec::new(),
                    bound: false,
                });
            }
        }
        let error = error.map_or_else(
            || warning.to_owned(),
            |message| format!("{message}\n{warning}"),
        );
        let error = error.trim_matches('\n');
        let error = if error.is_empty() {
            String::new()
        } else {
            format!("{error}\n")
        };
        for (destination, bytes, original_error_stream) in [
            (self.stdout, output, false),
            (self.stderr, error.as_bytes(), true),
        ] {
            match destination {
                Destination::Output => delivery.stdout.extend(bytes),
                Destination::Error if original_error_stream => delivery.stderr.push_str(warning),
                Destination::Error => delivery.stderr.push_str(&String::from_utf8_lossy(bytes)),
                Destination::Null => {}
                Destination::File(path, mode) => {
                    if let Some(write) = delivery.writes.iter_mut().find(|write| write.path == path)
                    {
                        if !write.bound {
                            write.mode = mode;
                            write.bound = true;
                        }
                        write.bytes.extend(bytes);
                    }
                }
            }
        }
        delivery
    }
}

#[derive(Default)]
pub(crate) struct Delivery<'a> {
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
    pub(crate) writes: Vec<Write<'a>>,
}

pub(crate) struct Write<'a> {
    pub(crate) path: &'a str,
    pub(crate) mode: RedirectMode,
    pub(crate) bytes: Vec<u8>,
    bound: bool,
}
