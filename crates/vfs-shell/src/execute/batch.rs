//! xargs dispatches only through the virtual registry. Input-derived words
//! are always literal operands and cannot introduce options or globbing.

use super::{
    CommandContext, Result, Segment, fatal, preflight, registry, resolve, search::byte_lines,
};
use crate::{ShellError, SimpleCommand, printf::escapes, reference};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Validate the explicitly named command before executing any script branch.
pub(super) fn inner<'a>(
    words: &'a [String],
    literal: &[bool],
    glob: &[bool],
) -> Result<(usize, crate::Options<'a>)> {
    let (_, spec) = reference()?
        .resolve("xargs")
        .ok_or_else(|| ShellError::invalid("xargs is not registered."))?;
    let start =
        crate::effect::inner_command(words, literal).ok_or_else(|| {
            match registry::args("xargs", Some(spec), words, literal, glob) {
                Err(error) => error,
                Ok(_) => ShellError::invalid("Invalid xargs options."),
            }
        })?;
    let args = registry::args(
        "xargs",
        Some(spec),
        &words[..start],
        &literal[..start],
        &glob[..start],
    )?;
    if let Some(max) = args.value("-n")
        && (max.starts_with('0') || max.is_empty() || !max.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(ShellError::invalid("xargs -n requires a positive integer."));
    }
    Ok((start, args))
}

/// Preflight nested invocations iteratively so a chain of xargs cannot exhaust
/// the Rust stack. Only the typed prefix can name the invoked command.
pub(super) fn validate(
    command: &SimpleCommand,
    commands: &crate::CommandRegistry<'_>,
    mode: crate::ExecutionMode,
) -> Result<()> {
    let mut index = 0;
    for _ in 0..32 {
        let start = 1 + inner(
            &command.words[index + 1..],
            &command.literal[index + 1..],
            &command.glob[index + 1..],
        )?
        .0;
        index += start;
        if index == command.words.len() {
            return Ok(());
        }
        let name = registry::bin_name(&command.words[index]);
        if name != "xargs" || commands.app_command(name).is_some() {
            let nested = SimpleCommand {
                words: command.words[index..].to_vec(),
                literal: command.literal[index..].to_vec(),
                glob: command.glob[index..].to_vec(),
                redirections: Vec::new(),
                stdin: None,
                negate: false,
                source: command.source.clone(),
            };
            return preflight(&nested, reference()?, commands, mode);
        }
    }
    Err(ShellError::invalid("xargs: too many nested invocations."))
}

pub(super) fn dispatch(cx: &mut CommandContext<'_, '_>) -> Result<Segment> {
    let (start, args) = inner(cx.argv, cx.literal, cx.glob)?;
    let base = &cx.argv[start..];
    let (invocation, base) = if let Some((name, base)) = base.split_first() {
        (registry::bin_name(name), base)
    } else {
        ("echo", &[][..])
    };
    let (name, spec, command) = if let Some(command) = cx.commands.app_command(invocation) {
        (invocation, None, command)
    } else {
        let (canonical, spec) = resolve(reference()?, invocation)?;
        let command = registry::builtin(canonical).ok_or_else(|| {
            ShellError::unsupported(format!(
                "The Rust VFS shell does not implement {canonical} yet."
            ))
        })?;
        (canonical, Some(spec), command)
    };
    if cx.mode() == crate::ExecutionMode::DryRun && spec.is_none() && !command.supports_dry_run() {
        return Err(ShellError::unsupported(
            "This command cannot run in dry-run mode.",
        ));
    }
    let input = std::str::from_utf8(cx.stdin)
        .map_err(|_| ShellError::invalid("xargs requires UTF-8 input."))?;
    let delimiter = args
        .value("-d")
        .map(|raw| {
            String::from_utf8(escapes(raw.as_bytes(), false).0)
                .map_err(|_| ShellError::invalid("xargs -d requires a valid UTF-8 delimiter."))
        })
        .transpose()?;
    let items: Vec<_> = if args.has("-0") {
        input.split('\0').filter(|item| !item.is_empty()).collect()
    } else if let Some(delimiter) = delimiter.as_deref() {
        if delimiter.is_empty() {
            return Err(ShellError::invalid(
                "xargs -d requires a nonempty delimiter.",
            ));
        }
        input
            .split(delimiter)
            .filter(|item| !item.is_empty())
            .collect()
    } else {
        byte_lines(input.as_bytes())
            .filter_map(|line| std::str::from_utf8(line).ok())
            .map(|line| line.trim_matches([' ', '\t', '\r', '\n', '\x0b', '\0']))
            .filter(|item| !item.is_empty())
            .collect()
    };
    let limit = cx.run.limits.max_entries;
    let returned = limit.min(items.len());
    let mut result = Segment {
        class: Some("read-transform"),
        ..Segment::default()
    };
    if items.len() > limit {
        result.truncated = true;
        result.stderr = format!(
            "[truncated: xargs ran {returned} of {} items (maxEntries).]\n",
            items.len()
        );
    }
    if returned == 0 && args.has("-r") {
        result.result = json!({"returned":0});
        return Ok(result);
    }
    let placeholder = args
        .value("-I")
        .filter(|placeholder| !placeholder.is_empty());
    let width = if placeholder.is_some() {
        1
    } else {
        args.value("-n")
            .map(|n| n.parse().unwrap_or(usize::MAX))
            .unwrap_or(usize::MAX)
    };
    let chunks = items[..returned].chunks(width);
    let count = chunks.len();
    let invocations = if count == 0 {
        vec![&[][..]]
    } else {
        chunks.collect()
    };
    // Receipt identity includes the source stage, its enclosing batch item,
    // the chunk index and its exact literal words. The host scopes receipts
    // to the authenticated batch and releases them after durable apply.
    let mut identity = Sha256::new();
    identity.update(cx.run.source.as_bytes());
    identity.update(cx.stage.0.to_le_bytes());
    identity.update(cx.stage.1.to_le_bytes());
    if let Some(parent) = &cx.run.item_key {
        identity.update(parent.as_bytes());
    }
    let offset = start.saturating_add(1).min(cx.argv.len());
    let literal_base = cx.literal[offset..].to_vec();
    let glob_base = cx.glob[offset..].to_vec();
    let commands = cx.commands;
    let displaying = cx.displaying;
    for (index, chunk) in invocations.into_iter().enumerate() {
        let mut argv = base.to_vec();
        let mut literal = literal_base.clone();
        let mut glob = glob_base.clone();
        let mut suffix = chunk.to_vec();
        if let Some(placeholder) = placeholder {
            let item = chunk.first().copied().unwrap_or("");
            let mut replaced = false;
            for (i, word) in argv.iter_mut().enumerate() {
                if word.contains(placeholder) {
                    let replacements = word.matches(placeholder).count();
                    let expanded = word
                        .len()
                        .saturating_add(replacements.saturating_mul(item.len()));
                    cx.run.check_pipe(expanded)?;
                    *word = word.replace(placeholder, item);
                    literal[i] = true;
                    glob[i] = false;
                    replaced = true;
                }
            }
            suffix = if replaced { Vec::new() } else { vec![item] };
        }
        for item in suffix {
            argv.push(item.to_owned());
            literal.push(true);
            glob.push(false);
        }
        let mut digest = identity.clone();
        digest.update(index.to_le_bytes());
        for arg in &argv {
            digest.update(arg.len().to_le_bytes());
            digest.update(arg);
        }
        let key = format!("xargs:{}", hex::encode(digest.finalize()));
        let stage = cx.stage;
        let mut failed_output = None;
        let run = cx.run_item(&key, |outer| {
            let mut inner = CommandContext {
                run: outer.run,
                commands,
                name,
                invocation,
                spec,
                argv: &argv,
                literal: &literal,
                glob: &glob,
                stdin: &[],
                has_stdin: false,
                displaying,
                stage,
                redirects: None,
            };
            inner.run.glob_was_cut = false;
            let response = command.run(&mut inner)?;
            // Nonzero nested shell statuses cannot become resumable successes.
            if response.status != 0 {
                let status = response.status;
                failed_output = Some(response);
                return Err(ShellError::new(
                    "command_failed",
                    "A batch command returned a nonzero status.",
                    json!({"exit_code":status}),
                ));
            }
            Ok(response)
        });
        let piece = match (run, failed_output) {
            (Ok(piece), _) => piece,
            (Err(error), _) if fatal(&error) => return Err(error),
            (Err(_), Some(piece)) => {
                result.status = 123;
                Some(piece)
            }
            (Err(error), None) => {
                result.status = 123;
                append_stderr(&mut result.stderr, &error.message);
                None
            }
        };
        if let Some(piece) = piece {
            if !piece.stdout.is_empty()
                && !result.stdout.is_empty()
                && !result.stdout.ends_with(b"\n")
            {
                result.stdout.push(b'\n');
            }
            cx.run
                .check_pipe(result.stdout.len().saturating_add(piece.stdout.len()))?;
            result.stdout.extend(piece.stdout);
            result.truncated |= piece.truncated;
            append_stderr(&mut result.stderr, &piece.stderr);
        }
    }
    result.result = json!({"returned":returned,"limit":limit});
    Ok(result)
}

fn append_stderr(stderr: &mut String, message: &str) {
    if !message.is_empty() {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str(message);
    }
}
