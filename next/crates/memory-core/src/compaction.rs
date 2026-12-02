//! Conversation compaction, ported from the planning parts of
//! `ConversationCompactionService`.
//!
//! Compaction is a model-visible data-loss boundary: older messages stop
//! being carried verbatim and are replaced by a summary, optionally with a
//! few durable facts copied into the agent's memory log. This module owns the
//! decisions and the state transitions; the application owns the database, the
//! model call and the memory log document.
//!
//! A compaction runs in three steps:
//!
//! 1. [`prepare`] decides whether there is anything to do. A tripped circuit
//!    breaker, fewer than [`MIN_MESSAGES`] new messages or a transcript that
//!    fits the recent window all mean "skip". Otherwise it returns the plan
//!    and the exact prompt to send.
//! 2. The application sends the prompt and waits for the summary.
//! 3. [`finish`] turns the model's answer into the next
//!    [`SummaryRecord`]: a success advances the counters and clears the
//!    failure state, a failure counts towards the circuit breaker.
//!
//! The circuit breaker exists because compaction depends on a model call. If
//! that call keeps failing, every further message would pay another slow
//! failing attempt before the agent could respond; after
//! `after_failures` failures compaction pauses for the cooldown.

use chrono::{DateTime, Duration, Utc};

use crate::{
    config::{CircuitBreakerConfig, CompactionConfig, MemoryExtractionConfig},
    php, tokens,
};

/// Fewer messages than this are never compacted, whatever their size.
pub const MIN_MESSAGES: usize = 5;

/// A conversation message as the compaction planner sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionMessage<'a> {
    /// Message id, stored as the compaction point on success.
    pub id: &'a str,
    /// Message text; empty for messages without content.
    pub content: &'a str,
    /// Author id, compared with the agent to tell assistant turns from user turns.
    pub author_id: Option<&'a str>,
    /// Author name, placed on user turns. Missing authors become "User".
    pub author_name: Option<&'a str>,
}

/// Which older messages are summarized and which are kept verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionPlan<'a> {
    messages: &'a [CompactionMessage<'a>],
    /// Index of the first message kept verbatim.
    split_index: usize,
    tokens_to_summarize: i64,
    tokens_to_keep: i64,
}

impl<'a> CompactionPlan<'a> {
    /// Index of the first message kept verbatim.
    pub fn split_index(&self) -> usize {
        self.split_index
    }

    /// Estimated tokens of the summarized messages.
    pub fn tokens_to_summarize(&self) -> i64 {
        self.tokens_to_summarize
    }

    /// Estimated tokens of the kept messages.
    pub fn tokens_to_keep(&self) -> i64 {
        self.tokens_to_keep
    }

    /// The messages replaced by the summary.
    pub fn messages_to_summarize(&self) -> &'a [CompactionMessage<'a>] {
        &self.messages[..self.split_index]
    }

    /// The messages kept verbatim after the split.
    pub fn messages_to_keep(&self) -> &'a [CompactionMessage<'a>] {
        &self.messages[self.split_index..]
    }

    /// The id of the last summarized message, which becomes the new compaction point.
    pub fn last_summarized_message_id(&self) -> Option<&'a str> {
        self.messages_to_summarize()
            .last()
            .map(|message| message.id)
    }
}

/// Plans a split: the newest messages are kept verbatim until they exceed
/// `keep_recent_tokens`, but never fewer than `min_keep_messages`.
///
/// Returns `None` when the whole conversation fits in the recent window. A
/// single message is never summarized on its own because of its size: walking
/// backwards, the split is only made once enough newer messages are kept.
pub fn build_plan<'a>(
    messages: &'a [CompactionMessage<'a>],
    config: &CompactionConfig,
) -> Option<CompactionPlan<'a>> {
    let mut kept_tokens = 0i64;
    let mut split_index = 0usize;
    // Walk backward so the most recent context remains verbatim. The model
    // needs exact recent tool outputs and user instructions more than it
    // needs exact wording from older turns.
    for index in (0..messages.len()).rev() {
        let message_tokens = tokens::estimate(messages[index].content);
        let kept_messages = (messages.len() - index - 1) as i64;
        if kept_tokens.saturating_add(message_tokens) > config.keep_recent_tokens
            && kept_messages >= config.min_keep_messages
        {
            split_index = index + 1;
            break;
        }
        kept_tokens = kept_tokens.saturating_add(message_tokens);
    }
    if split_index == 0 {
        return None;
    }
    Some(CompactionPlan {
        messages,
        split_index,
        tokens_to_summarize: tokens::estimate_total(
            messages[..split_index]
                .iter()
                .map(|message| message.content),
        ),
        tokens_to_keep: tokens::estimate_total(
            messages[split_index..]
                .iter()
                .map(|message| message.content),
        ),
    })
}

/// The messages still to be summarized: everything after the message the
/// previous compaction ended on. The existing summary already represents the
/// older history, so summarizing it again would compound abstraction loss.
///
/// `messages` is the conversation in chronological order. When the previous
/// compaction point is not among them, every message is returned.
pub fn unsummarized_messages<'a>(
    existing: Option<&SummaryRecord>,
    messages: &'a [CompactionMessage<'a>],
) -> &'a [CompactionMessage<'a>] {
    match existing.and_then(|record| record.last_message_id.as_deref()) {
        Some(last_id) => match messages.iter().position(|message| message.id == last_id) {
            Some(index) => &messages[index + 1..],
            None => messages,
        },
        None => messages,
    }
}

/// The role a summarized message is shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryRole {
    /// A turn of the agent itself.
    Assistant,
    /// A turn of anyone else, with the author's name in front.
    User,
}

/// One line of the transcript sent to the summarizing model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryTurn {
    /// Role the message is presented as.
    pub role: SummaryRole,
    /// Text sent for the message.
    pub content: String,
}

/// Builds the transcript for the model from the messages to summarize.
///
/// Messages without content are left out. Author names are kept on user
/// turns: they are often the only durable clue about who made a decision once
/// the messages are no longer sent verbatim.
pub fn summary_turns(plan: &CompactionPlan<'_>, agent_id: &str) -> Vec<SummaryTurn> {
    plan.messages_to_summarize()
        .iter()
        .filter(|message| !php::is_empty(message.content))
        .map(|message| {
            if message.author_id == Some(agent_id) {
                SummaryTurn {
                    role: SummaryRole::Assistant,
                    content: message.content.to_owned(),
                }
            } else {
                SummaryTurn {
                    role: SummaryRole::User,
                    content: format!(
                        "[{}]: {}",
                        message.author_name.unwrap_or("User"),
                        message.content
                    ),
                }
            }
        })
        .collect()
}

/// The prompt for the summarizing model.
///
/// `previous_summary` is quoted when it is not empty; PHP's truthiness treats
/// `"0"` as empty as well.
pub fn summary_prompt(
    previous_summary: &str,
    turns: &[SummaryTurn],
    plan: &CompactionPlan<'_>,
) -> String {
    let mut prompt = String::from(
        "You are summarizing older OpenCompany conversation history for later retrieval.\n\n",
    );
    if !php::is_empty(previous_summary) {
        prompt.push_str("Previous summary of even older messages:\n");
        prompt.push_str(previous_summary);
        prompt.push_str("\n\n");
    }
    prompt.push_str("Compaction plan:\n");
    prompt.push_str(&format!(
        "- Messages being summarized: {}\n",
        plan.messages_to_summarize().len()
    ));
    prompt.push_str(&format!(
        "- Messages kept verbatim after the split: {}\n",
        plan.messages_to_keep().len()
    ));
    prompt.push_str(&format!(
        "- Tokens kept verbatim: {}\n\n",
        plan.tokens_to_keep()
    ));
    prompt.push_str("Messages to summarize:\n");
    for turn in turns {
        let role = match turn.role {
            SummaryRole::Assistant => "assistant",
            SummaryRole::User => "user",
        };
        prompt.push_str(&format!("[{role}]: {}\n", turn.content));
    }
    prompt.push_str(
        "\nReturn markdown with these exact headings:\n## Objectives\n## Decisions\n## Open Work\n## Durable Facts\n## References\n\nRules:\n- Use short bullet lists under every heading.\n- Include names, dates, tool outputs, IDs, and file paths when they matter.\n- Put reusable preferences, standing decisions, and durable facts under Durable Facts.\n- If a section has nothing important, write a single bullet: - none\n- Do not invent anything.\n",
    );
    prompt
}

/// The stored compaction state of one agent in one channel.
///
/// This is the `ConversationSummary` row. The application loads and persists
/// it; every field is replaced by the transitions below.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummaryRecord {
    /// Summary of everything summarized so far.
    pub summary: String,
    /// Tokens replaced by the last compaction.
    pub tokens_before: i64,
    /// Estimated tokens of the summary.
    pub tokens_after: i64,
    /// Compactions since the beginning.
    pub compaction_count: i64,
    /// Flushes since the last compaction.
    pub flush_count: i64,
    /// Messages summarized in total.
    pub messages_summarized: i64,
    /// Last message the summary covers; everything after it is still verbatim.
    pub last_message_id: Option<String>,
    /// Consecutive failures of the summarizing model.
    pub compaction_failure_count: i64,
    /// When the summarizing model last failed.
    pub last_compaction_failed_at: Option<DateTime<Utc>>,
    /// Until when compaction is paused by the circuit breaker.
    pub compaction_circuit_open_until: Option<DateTime<Utc>>,
    /// Error of the last failed attempt, as stored.
    pub last_compaction_error: Option<String>,
}

impl SummaryRecord {
    /// Whether the circuit breaker pauses compaction at `now`.
    pub fn is_circuit_open(&self, now: DateTime<Utc>) -> bool {
        self.compaction_circuit_open_until
            .is_some_and(|until| until > now)
    }
}

/// The compaction work prepared for one agent turn.
#[derive(Clone, Debug, PartialEq)]
pub enum PreparedCompaction<'a> {
    /// Nothing to do: the circuit is open, there are too few new messages, or
    /// the conversation fits the recent window.
    Skipped,
    /// A summary is due.
    Summarize(PreparedSummary<'a>),
}

/// A summary that is due and fully described.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedSummary<'a> {
    /// Transcript lines sent to the model.
    pub turns: Vec<SummaryTurn>,
    /// The prompt to send.
    pub prompt: String,
    /// The plan the prompt describes.
    pub plan: CompactionPlan<'a>,
}

/// How a compaction attempt ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompactionOutcome {
    /// The summary replaced the older messages.
    Summarized {
        /// The record to persist.
        record: SummaryRecord,
        /// Entry for the agent's daily memory log, when the summary held
        /// durable facts and extraction is enabled.
        memory_log_entry: Option<String>,
    },
    /// The model call failed. The failure is recorded and may have tripped
    /// the circuit breaker.
    Failed(SummaryRecord),
}

/// Decides whether compaction is due and builds the prompt when it is.
///
/// `messages` are the messages after the previous compaction point, in
/// chronological order (see [`unsummarized_messages`]).
pub fn prepare<'a>(
    existing: Option<&SummaryRecord>,
    messages: &'a [CompactionMessage<'a>],
    agent_id: &str,
    config: &CompactionConfig,
    now: DateTime<Utc>,
) -> PreparedCompaction<'a> {
    if existing.is_some_and(|record| record.is_circuit_open(now)) || messages.len() < MIN_MESSAGES {
        return PreparedCompaction::Skipped;
    }
    let Some(plan) = build_plan(messages, config) else {
        return PreparedCompaction::Skipped;
    };
    let turns = summary_turns(&plan, agent_id);
    let prompt = summary_prompt(
        existing.map_or("", |record| record.summary.as_str()),
        &turns,
        &plan,
    );
    PreparedCompaction::Summarize(PreparedSummary {
        turns,
        prompt,
        plan,
    })
}

/// Turns the model's answer into the next summary record.
///
/// `answer` is the summary text, or the error message when the call failed.
pub fn finish(
    prepared: PreparedSummary<'_>,
    existing: Option<&SummaryRecord>,
    answer: Result<&str, &str>,
    config: &CompactionConfig,
    now: DateTime<Utc>,
) -> CompactionOutcome {
    match answer {
        Ok(summary) => CompactionOutcome::Summarized {
            record: record_success(existing, prepared.turns.len(), summary, &prepared.plan),
            memory_log_entry: memory_log_entry(summary, &config.memory_extraction, now),
        },
        Err(error) => CompactionOutcome::Failed(record_failure(
            existing,
            error,
            &config.circuit_breaker,
            now,
        )),
    }
}

/// Whether compaction is due for a conversation.
///
/// `enabled` combines the workspace setting and the configuration; an open
/// circuit blocks compaction whatever the budget says. `snapshot` is `None`
/// when the budget could not be computed, which also means "not due".
pub fn needs_compaction(
    enabled: bool,
    circuit_open: bool,
    snapshot: Option<&crate::budget::ContextSnapshot>,
) -> bool {
    enabled && !circuit_open && snapshot.is_some_and(|snapshot| snapshot.is_above_compaction)
}

/// The record after a successful compaction.
///
/// The flush counter restarts, the failure state is cleared and the compaction
/// point moves to the last summarized message.
pub fn record_success(
    existing: Option<&SummaryRecord>,
    turns_sent: usize,
    summary_text: &str,
    plan: &CompactionPlan<'_>,
) -> SummaryRecord {
    let previous = existing.cloned().unwrap_or_default();
    SummaryRecord {
        summary: summary_text.to_owned(),
        tokens_before: plan.tokens_to_summarize(),
        tokens_after: tokens::estimate(summary_text),
        compaction_count: previous.compaction_count.saturating_add(1),
        flush_count: 0,
        compaction_failure_count: 0,
        last_compaction_failed_at: None,
        compaction_circuit_open_until: None,
        last_compaction_error: None,
        messages_summarized: previous
            .messages_summarized
            .saturating_add(i64::try_from(turns_sent).unwrap_or(i64::MAX)),
        last_message_id: plan
            .last_summarized_message_id()
            .map(str::to_owned)
            .or(previous.last_message_id),
    }
}

/// The record after a failed compaction attempt.
///
/// The summary and its counters stay as they were; only the failure state
/// moves on. The circuit opens once `after_failures` failures have piled up.
/// Counters and circuit deadlines saturate at their representable bounds.
pub fn record_failure(
    existing: Option<&SummaryRecord>,
    error: &str,
    config: &CircuitBreakerConfig,
    now: DateTime<Utc>,
) -> SummaryRecord {
    let mut record = existing.cloned().unwrap_or_default();
    record.compaction_failure_count = record.compaction_failure_count.saturating_add(1);
    record.last_compaction_failed_at = Some(now);
    record.compaction_circuit_open_until =
        (record.compaction_failure_count >= config.after_failures).then(|| {
            Duration::try_minutes(config.cooldown_minutes)
                .and_then(|duration| now.checked_add_signed(duration))
                .unwrap_or(if config.cooldown_minutes < 0 {
                    DateTime::<Utc>::MIN_UTC
                } else {
                    DateTime::<Utc>::MAX_UTC
                })
        });
    // PHP caps the stored error at 4000 display columns; the application
    // applies that when it persists the record.
    record.last_compaction_error = Some(error.to_owned());
    record
}

/// The entry for the agent's daily memory log after a compaction.
///
/// Durable memories are capped and written to the agent's memory log, never
/// injected into the identity prompt: human review or later promotion decides
/// what becomes permanent.
pub fn memory_log_entry(
    summary: &str,
    config: &MemoryExtractionConfig,
    now: DateTime<Utc>,
) -> Option<String> {
    if !config.enabled {
        return None;
    }
    let items = extract_durable_memories(summary);
    let items = &items[..items.len().min(config.max_items)];
    if items.is_empty() {
        return None;
    }
    // PHP formats the time in the application timezone, UTC by default.
    let mut entry = format!("### [compaction] {}\n\n", now.format("%H:%M"));
    entry.push_str(
        &items
            .iter()
            .map(|item| format!("- {item}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    Some(entry)
}

/// The durable facts a summary carries: the bullets under `## Durable Facts`
/// followed by those under `## Decisions`.
///
/// Heading matches are case-insensitive, bullets are lines that start with a
/// dash, bullet text is whitespace-collapsed, empty bullets and `"0"` are
/// dropped, and duplicates keep their first position.
pub fn extract_durable_memories(summary: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for heading in ["Durable Facts", "Decisions"] {
        for bullet in section_bullets(summary, heading) {
            let item = php::trim(&php::collapse_whitespace(bullet)).to_owned();
            if !item.is_empty() && item != "0" && !items.contains(&item) {
                items.push(item);
            }
        }
    }
    items
}

/// The body of the first `## heading` section, cut before the next `## ` at a
/// line start, and the bullets inside it.
///
/// This mirrors `/^##\s+HEADING\s*$([\s\S]*?)(?=^##\s+|\z)/mi` followed by
/// `/^\-\s+(.*)$/m`: a heading may sit on the line after `##`, whitespace
/// after the heading may run over newlines, and a bullet's whitespace may run
/// into the next line, which is then captured instead.
fn section_bullets<'a>(summary: &'a str, heading: &str) -> Vec<&'a str> {
    let Some(body) = section_body(summary, heading) else {
        return Vec::new();
    };
    let body = php::trim(body);
    let bytes = body.as_bytes();
    let mut bullets = Vec::new();
    let mut line_start = 0usize;
    loop {
        if bytes.get(line_start) == Some(&b'-') {
            let mut text_start = line_start + 1;
            while bytes.get(text_start).is_some_and(|byte| is_space(*byte)) {
                text_start += 1;
            }
            if text_start > line_start + 1 {
                let line_end = text_start
                    + bytes[text_start..]
                        .iter()
                        .position(|byte| *byte == b'\n')
                        .unwrap_or(bytes.len() - text_start);
                bullets.push(&body[text_start..line_end]);
                if line_end == bytes.len() {
                    break;
                }
                line_start = line_end + 1;
                continue;
            }
        }
        match bytes[line_start..].iter().position(|byte| *byte == b'\n') {
            Some(offset) => line_start += offset + 1,
            None => break,
        }
    }
    bullets
}

/// PCRE's `\s` in byte mode.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r')
}

fn section_body<'a>(summary: &'a str, heading: &str) -> Option<&'a str> {
    let bytes = summary.as_bytes();
    for start in std::iter::once(0).chain(newlines(bytes).map(|index| index + 1)) {
        if let Some(body_start) = match_heading(bytes, start, heading) {
            let mut cursor = body_start;
            while cursor < bytes.len() && !is_section_heading(bytes, cursor) {
                cursor += 1;
            }
            return Some(&summary[body_start..cursor]);
        }
    }
    None
}

fn newlines(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'\n')
        .map(|(index, _)| index)
}

/// Whether `## ` starts a line at `position`.
fn is_section_heading(bytes: &[u8], position: usize) -> bool {
    (position == 0 || bytes[position - 1] == b'\n')
        && bytes.get(position) == Some(&b'#')
        && bytes.get(position + 1) == Some(&b'#')
        && bytes.get(position + 2).is_some_and(|byte| is_space(*byte))
}

/// Matches `^##\s+HEADING\s*$` at a line start and returns where the body
/// begins. Greedy whitespace is matched with PHP's backtracking: the trailing
/// run ends before the last newline it swallowed when the line continues.
fn match_heading(bytes: &[u8], start: usize, heading: &str) -> Option<usize> {
    if bytes.get(start..start + 2) != Some(b"##") {
        return None;
    }
    let mut cursor = start + 2;
    let whitespace_start = cursor;
    while bytes.get(cursor).is_some_and(|byte| is_space(*byte)) {
        cursor += 1;
    }
    if cursor == whitespace_start {
        return None;
    }
    let expected = heading.as_bytes();
    let actual = bytes.get(cursor..cursor + expected.len())?;
    if !actual.eq_ignore_ascii_case(expected) {
        return None;
    }
    cursor += expected.len();
    let whitespace_end = cursor
        + bytes[cursor..]
            .iter()
            .take_while(|byte| is_space(**byte))
            .count();
    if whitespace_end == bytes.len() || bytes[whitespace_end] == b'\n' {
        return Some(whitespace_end);
    }
    (cursor..whitespace_end)
        .rev()
        .find(|position| bytes[*position] == b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message<'a>(id: &'a str, content: &'a str) -> CompactionMessage<'a> {
        CompactionMessage {
            id,
            content,
            author_id: Some("human-1"),
            author_name: Some("Ada"),
        }
    }

    fn config(keep_recent_tokens: i64) -> CompactionConfig {
        CompactionConfig {
            keep_recent_tokens,
            ..CompactionConfig::default()
        }
    }

    #[test]
    fn failure_counters_and_cooldowns_saturate_at_representable_bounds() {
        // A persisted counter or a configured cooldown may be larger than
        // the next record or chrono timestamp can represent.
        let existing = SummaryRecord {
            compaction_failure_count: i64::MAX,
            ..SummaryRecord::default()
        };
        let config = CircuitBreakerConfig {
            cooldown_minutes: i64::MAX,
            ..CircuitBreakerConfig::default()
        };
        let failed = record_failure(Some(&existing), "error", &config, DateTime::<Utc>::MAX_UTC);
        assert_eq!(failed.compaction_failure_count, i64::MAX);
        assert_eq!(
            failed.compaction_circuit_open_until,
            Some(DateTime::<Utc>::MAX_UTC)
        );
    }

    #[test]
    fn a_short_conversation_is_never_split() {
        let messages = [
            message("m1", "a"),
            message("m2", "b"),
            message("m3", "c"),
            message("m4", "d"),
        ];
        assert_eq!(build_plan(&messages, &config(50)), None);
    }

    #[test]
    fn the_newest_messages_are_kept_up_to_the_limit() {
        let big = "word ".repeat(100);
        let messages = [
            message("m1", &big),
            message("m2", "small"),
            message("m3", "small"),
            message("m4", "small"),
            message("m5", "small"),
        ];
        let plan = build_plan(&messages, &config(100)).unwrap();
        assert_eq!(plan.split_index(), 1);
        assert_eq!(plan.tokens_to_keep(), 8);
        assert_eq!(plan.tokens_to_summarize(), 130);
        assert_eq!(plan.last_summarized_message_id(), Some("m1"));
        assert_eq!(plan.messages_to_keep().len(), 4);
    }

    #[test]
    fn nothing_is_summarized_before_the_minimum_is_kept() {
        let big = "word ".repeat(100);
        // Only two newer messages: the minimum of three keeps m1 verbatim.
        let messages = [
            message("m1", &big),
            message("m2", "small"),
            message("m3", "small"),
        ];
        assert_eq!(build_plan(&messages, &config(100)), None);
    }

    #[test]
    fn messages_after_the_previous_point_are_returned() {
        let messages = [message("m1", "a"), message("m2", "b"), message("m3", "c")];
        let existing = SummaryRecord {
            last_message_id: Some("m1".into()),
            ..SummaryRecord::default()
        };
        assert_eq!(
            unsummarized_messages(Some(&existing), &messages),
            &messages[1..]
        );
        assert_eq!(unsummarized_messages(None, &messages), messages);
    }

    #[test]
    fn prepare_skips_closed_conversations_and_open_circuits() {
        let now = DateTime::parse_from_rfc3339("2026-01-02T03:04:05+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let small = ["a", "b", "c", "d", "e"].map(|text| message("m", text));
        assert_eq!(
            prepare(None, &small, "agent-1", &CompactionConfig::default(), now),
            PreparedCompaction::Skipped
        );
        assert_eq!(
            prepare(None, &small[..3], "agent-1", &config(1), now),
            PreparedCompaction::Skipped
        );

        let open = SummaryRecord {
            compaction_circuit_open_until: Some(now + Duration::minutes(1)),
            ..SummaryRecord::default()
        };
        assert_eq!(
            prepare(Some(&open), &small, "agent-1", &config(1), now),
            PreparedCompaction::Skipped
        );
        let expired = SummaryRecord {
            compaction_circuit_open_until: Some(now),
            ..SummaryRecord::default()
        };
        assert!(matches!(
            prepare(Some(&expired), &small, "agent-1", &config(1), now),
            PreparedCompaction::Summarize(_)
        ));
    }

    #[test]
    fn success_advances_the_counters_and_clears_failures() {
        let now = DateTime::parse_from_rfc3339("2026-01-02T03:04:05+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let big = "word ".repeat(100);
        let messages = [
            message("m1", &big),
            CompactionMessage {
                author_id: Some("agent-1"),
                ..message("m2", "sure")
            },
            message("m3", "small"),
            message("m4", "small"),
            message("m5", "small"),
        ];
        let existing = SummaryRecord {
            summary: "old".into(),
            compaction_count: 2,
            flush_count: 1,
            messages_summarized: 7,
            compaction_failure_count: 2,
            last_compaction_error: Some("boom".into()),
            ..SummaryRecord::default()
        };
        // A window of seven tokens keeps the three small messages and summarizes the first two.
        let PreparedCompaction::Summarize(prepared) =
            prepare(Some(&existing), &messages, "agent-1", &config(7), now)
        else {
            panic!("expected a summary");
        };
        assert_eq!(prepared.turns.len(), 2);
        assert_eq!(prepared.turns[1].role, SummaryRole::Assistant);
        assert!(
            prepared
                .prompt
                .contains("Previous summary of even older messages:\nold\n\n")
        );
        assert!(prepared.prompt.contains("[user]: [Ada]: "));
        assert!(!prepared.prompt.contains("[user]: [Ada]: sure"));
        let CompactionOutcome::Summarized {
            record,
            memory_log_entry,
        } = finish(
            prepared,
            Some(&existing),
            Ok("## Objectives\n- none"),
            &config(7),
            now,
        )
        else {
            panic!("expected success");
        };
        assert_eq!(record.compaction_count, 3);
        assert_eq!(record.flush_count, 0);
        assert_eq!(record.messages_summarized, 9);
        assert_eq!(record.compaction_failure_count, 0);
        assert_eq!(record.last_compaction_error, None);
        assert_eq!(record.last_message_id.as_deref(), Some("m2"));
        assert!(memory_log_entry.is_none());
    }

    #[test]
    fn failures_trip_the_circuit_after_the_configured_count() {
        let now = DateTime::parse_from_rfc3339("2026-01-02T03:04:05+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let breaker = CircuitBreakerConfig::default();
        let first = record_failure(None, "boom", &breaker, now);
        assert_eq!(first.compaction_failure_count, 1);
        assert_eq!(first.compaction_circuit_open_until, None);
        let second = record_failure(Some(&first), "boom", &breaker, now);
        let third = record_failure(Some(&second), "boom", &breaker, now);
        assert_eq!(third.compaction_failure_count, 3);
        assert_eq!(
            third.compaction_circuit_open_until,
            Some(now + Duration::minutes(30))
        );
        assert_eq!(third.last_compaction_error.as_deref(), Some("boom"));
    }

    #[test]
    fn extraction_reads_both_sections_and_deduplicates() {
        let summary = "## Objectives\n- none\n## Decisions\n- Ship   on\n  Friday\n- 0\n## Durable Facts\n- Likes tea\n- Ship on Friday\n- Likes tea";
        // "Ship   on" is one bullet; its continuation line is not a bullet.
        // Durable facts come first, then decisions.
        assert_eq!(
            extract_durable_memories(summary),
            ["Likes tea", "Ship on Friday", "Ship on"]
        );
        let now = DateTime::parse_from_rfc3339("2026-01-02T03:04:05+00:00")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            memory_log_entry(summary, &MemoryExtractionConfig::default(), now).unwrap(),
            "### [compaction] 03:04\n\n- Likes tea\n- Ship on Friday\n- Ship on"
        );
        assert_eq!(
            memory_log_entry(
                summary,
                &MemoryExtractionConfig {
                    max_items: 2,
                    ..MemoryExtractionConfig::default()
                },
                now
            )
            .unwrap(),
            "### [compaction] 03:04\n\n- Likes tea\n- Ship on Friday"
        );
        assert_eq!(
            memory_log_entry(
                summary,
                &MemoryExtractionConfig {
                    enabled: false,
                    ..MemoryExtractionConfig::default()
                },
                now
            ),
            None
        );
    }

    #[test]
    fn headings_need_the_exact_marker_at_a_line_start() {
        assert!(extract_durable_memories("## Decisions (final)\n- x").is_empty());
        assert!(extract_durable_memories("### Decisions\n- x").is_empty());
        assert_eq!(extract_durable_memories("## dEcIsIoNs\n- x"), ["x"]);
        // A bullet whose whitespace runs into the next line captures that line.
        assert_eq!(
            extract_durable_memories("## Decisions\n- \nnext line\n- normal"),
            ["next line", "normal"]
        );
    }
}
