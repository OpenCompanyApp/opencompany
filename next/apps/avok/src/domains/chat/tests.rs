//! Input and legacy mention compatibility before any database mutation.

use super::{MentionCandidate, MessageDraft, mentioned_participants};

#[test]
fn post_requires_text_or_distinct_staged_files() {
    assert!(MessageDraft::new("   ", None, &[]).is_err());
    assert!(MessageDraft::new("", None, &["file".into()]).is_ok());
    assert!(MessageDraft::new("ready", Some("root"), &["file".into(), "file".into()]).is_err());
    assert!(MessageDraft::new("ready", Some(""), &[]).is_err());
    assert!(MessageDraft::new("ready\0", None, &[]).is_err());
    assert!(MessageDraft::new(&"界".repeat(100_001), None, &[]).is_err());
}

#[test]
fn mentions_resolve_names_without_matching_emails_or_name_prefixes() {
    let people = [
        MentionCandidate {
            id: "ada",
            name: "Ada",
        },
        MentionCandidate {
            id: "ben",
            name: "Ben",
        },
        MentionCandidate {
            id: "lin",
            name: "Lin Chen",
        },
        MentionCandidate {
            id: "author",
            name: "Self",
        },
    ];
    assert_eq!(
        mentioned_participants(
            "ben@example.org @ADA, @Adaline and (@lin chen)! @ada @Self",
            "author",
            &people
        ),
        vec!["ada", "lin"]
    );
    assert!(mentioned_participants("someone@ben.test", "author", &people).is_empty());
}
