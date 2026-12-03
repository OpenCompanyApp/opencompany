//! Adapt argv and governed input streams to the standalone awk and jq engines.

use super::{Result, Run, Segment};
use crate::{
    Options, ShellError, awk, jq,
    printf::escapes,
    transform::{Meter, ident_len},
};
use std::borrow::Cow;

type Input<'a> = (String, Cow<'a, [u8]>);

impl Run<'_> {
    /// Parse options and the awk program before resolving file operands.
    pub(super) fn awk(&mut self, args: &Options<'_>, stdin: &[u8]) -> Result<Segment> {
        let source = args.operands.first().ok_or_else(|| {
            ShellError::invalid("awk requires a program, e.g. awk '{print $1}' file.")
        })?;
        let separator = match args.value("-F") {
            None => " ".into(),
            Some("t") => "\t".into(),
            Some(text) => expand_escape(text),
        };
        let mut assignments = Vec::new();
        for &arg in args.values.get("-v").into_iter().flatten() {
            let Some((name, value)) = arg.split_once('=').filter(|(name, _)| {
                let bytes = name.as_bytes();
                bytes
                    .first()
                    .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
                    && ident_len(bytes) == bytes.len()
            }) else {
                return Err(ShellError::invalid(format!(
                    "awk -v expects NAME=VALUE, got \"{arg}\"."
                )));
            };
            assignments.push((name.to_owned(), expand_escape(value)));
        }
        let program = awk::Program::parse(source)?;
        let inputs = self.transform_inputs(args, stdin)?;
        let (stdout, status) = program.run(
            &inputs,
            separator,
            assignments,
            Meter::new(&mut self.budget, self.limits.content_bytes),
        )?;
        Ok(Segment {
            stdout,
            status,
            ..Segment::default()
        })
    }

    /// With null input the jq command deliberately skips all file reads.
    pub(super) fn jq(&mut self, args: &Options<'_>, stdin: &[u8]) -> Result<Segment> {
        let program = jq::Program::parse(args.operands.first().copied().unwrap_or("."))?;
        let flags = jq::OutputFlags {
            raw: args.has("-r"),
            compact: args.has("-c"),
            slurp: args.has("-s"),
            null_input: args.has("-n"),
            exit_status: args.has("-e"),
            join: args.has("-j"),
        };
        let inputs = if flags.null_input {
            Vec::new()
        } else {
            self.transform_inputs(args, stdin)?
        };
        let (stdout, status) = program.run(
            &inputs,
            flags,
            Meter::new(&mut self.budget, self.limits.content_bytes),
        )?;
        Ok(Segment {
            stdout,
            status,
            ..Segment::default()
        })
    }

    /// Resolve file operands through the normal mount facade. Bound their
    /// aggregate size before retaining a second file in memory.
    fn transform_inputs<'a>(
        &mut self,
        args: &Options<'_>,
        stdin: &'a [u8],
    ) -> Result<Vec<Input<'a>>> {
        let mut paths = self.paths(args, 1)?;
        if paths.is_empty() {
            paths.push("-".to_owned());
        }
        let mut out = Vec::new();
        let mut bytes = 0_usize;
        for path in paths {
            self.budget.step()?;
            let content = if path == "-" {
                Cow::Borrowed(stdin)
            } else {
                Cow::Owned(self.read(&path)?.bytes)
            };
            bytes = bytes.saturating_add(content.len());
            self.check_pipe(bytes)?;
            out.push((path, content));
        }
        Ok(out)
    }
}

fn expand_escape(text: &str) -> String {
    String::from_utf8_lossy(&escapes(text.as_bytes(), false).0).into_owned()
}
