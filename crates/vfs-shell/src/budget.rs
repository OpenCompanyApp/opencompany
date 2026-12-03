//! Byte accounting for stdout across shell groups. Pipe and file bytes bypass
//! this display-only buffer and remain the executor's responsibility.

/// Display buffer for one shell run, preserving a prefix of aggregate stdout.
pub struct DisplayBudget {
    cap: usize,
    kept: Vec<u8>,
    dropped: usize,
}

impl DisplayBudget {
    /// An explicit cap wins. Otherwise leave room for a display read's
    /// truncation marker if the caller raised that operation's byte budget.
    pub fn new(explicit: Option<i64>, configured: i64, read_limit: i64) -> Self {
        let output_cap = explicit.unwrap_or(configured).clamp(100, 2_000_000) as usize;
        let read_cap = read_limit.clamp(1, 2_000_000) as usize;
        let cap = if explicit.is_some() {
            output_cap
        } else {
            output_cap.max(read_cap + 1_024)
        };
        Self {
            cap,
            kept: Vec::new(),
            dropped: 0,
        }
    }

    /// Bytes available to a command that encodes complete display records.
    pub(crate) fn remaining(&self) -> usize {
        let separator = !self.kept.is_empty() && !self.kept.ends_with(b"\n");
        self.cap
            .saturating_sub(self.kept.len() + usize::from(separator))
    }

    /// Append the visible stream of one completed pipeline. PHP inserts a
    /// separating newline when the previous display chunk lacks one.
    ///
    /// The caller validates final displayability after buffering, because
    /// pipes and command engines may operate on binary content.
    pub fn append(&mut self, stdout: &[u8]) {
        if stdout.is_empty() {
            return;
        }
        let separator = !self.kept.is_empty() && !self.kept.ends_with(b"\n");
        let length = usize::from(separator).saturating_add(stdout.len());
        let room = self.cap.saturating_sub(self.kept.len());
        if self.dropped != 0 || length > room {
            let take = if separator && room > 0 {
                self.kept.push(b'\n');
                self.prefix_len(stdout, room - 1, true) + 1
            } else {
                self.prefix_len(stdout, room, false)
            };
            self.kept
                .extend_from_slice(&stdout[..take - usize::from(separator && room > 0)]);
            self.dropped = self.dropped.saturating_add(length - take);
        } else {
            if separator {
                self.kept.push(b'\n');
            }
            self.kept.extend_from_slice(stdout);
        }
    }

    /// Prefer complete lines when at least one full line fits. A separator at
    /// offset zero cannot cause all of the new pipeline's text to be dropped.
    fn prefix_len(&self, stdout: &[u8], room: usize, separator: bool) -> usize {
        let mut end = stdout.len().min(room);
        if end < stdout.len() {
            while end > 0 && stdout[end] & 0b1100_0000 == 0b1000_0000 {
                end -= 1;
            }
        }
        match stdout[..end].iter().rposition(|&byte| byte == b'\n') {
            Some(index) if index > 0 || separator => index + 1,
            _ => end,
        }
    }

    /// Finish the display stream and attach the stable truncation diagnostic.
    pub fn finish(mut self) -> (Vec<u8>, bool) {
        if self.dropped == 0 {
            return (self.kept, false);
        }
        let shown = self.kept.len();
        let total = shown.saturating_add(self.dropped);
        if shown != 0 && !self.kept.ends_with(b"\n") {
            self.kept.push(b'\n');
        }
        self.kept.extend(
            format!("[truncated: output exceeded {shown} bytes ({total} total) — narrow the command, pipe through head, or redirect to a /files path]\n")
                .into_bytes(),
        );
        (self.kept, true)
    }
}

/// A single script's execution meter. Future nested scripts, loop iterations,
/// function calls and expansion must debit the same meter.
pub(crate) struct ScriptBudget {
    remaining: usize,
    started: std::time::Instant,
    wall_time: std::time::Duration,
}

impl ScriptBudget {
    pub(crate) fn new(steps: usize, wall_time: std::time::Duration) -> Self {
        Self {
            remaining: steps,
            started: std::time::Instant::now(),
            wall_time,
        }
    }

    /// Check time independently so a mount or builtin that returned after its
    /// deadline cannot proceed into a new mutation.
    pub(crate) fn check_time(&self) -> Result<(), crate::ShellError> {
        if self.started.elapsed() >= self.wall_time {
            return Err(crate::ShellError::hint(
                "VFS script exceeded its wall-time budget.",
                "Narrow the input or split the script into smaller calls.",
            ));
        }
        Ok(())
    }

    pub(crate) fn step(&mut self) -> Result<(), crate::ShellError> {
        self.check_time()?;
        self.remaining = self.remaining.checked_sub(1).ok_or_else(|| {
            crate::ShellError::hint(
                "VFS script exceeded its execution step budget.",
                "Simplify the script or split it into smaller calls.",
            )
        })?;
        Ok(())
    }
}
