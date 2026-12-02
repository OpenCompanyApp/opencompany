//! PHP prompt text projection. The authenticated raw update retains richer data
//! and provider-specific IDs independently of this display string.

use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::items;

/// Preserve the PHP renderer's precedence for messages with multiple media keys.
pub(super) fn message_text(body: &Value) -> String {
    let text = body["text"]
        .as_str()
        .or_else(|| body["caption"].as_str())
        .unwrap_or_default();
    let mut context = Vec::new();
    field(&mut context, "Telegram effect", &body["effect_id"]);
    if body["is_paid_post"] == true {
        context.push("Telegram paid post".into());
    }
    field(
        &mut context,
        "Telegram paid stars",
        &body["paid_star_count"],
    );
    if body["suggested_post_info"].is_object() {
        context.push(suggested_post(&body["suggested_post_info"]));
    }
    field(
        &mut context,
        "Reply to checklist task",
        &body["reply_to_checklist_task_id"],
    );
    if body["reply_to_story"].is_object() {
        context.push(format!("Reply to {}", story(&body["reply_to_story"])));
    }
    let (base, separator) = if text.is_empty() {
        (fallback(body), "\n")
    } else {
        (text.to_owned(), "\n\n")
    };
    if context.is_empty() {
        base.trim().into()
    } else {
        format!("{base}{separator}{}", context.join("\n"))
            .trim()
            .into()
    }
}

/// Render the first structured message type available, in PHP priority order.
fn fallback(body: &Value) -> String {
    for (key, render) in [
        ("checklist", checklist as fn(&Value) -> String),
        ("paid_media", paid_media),
        ("live_photo", live_photo),
        ("managed_bot_created", managed_bot),
        ("poll_option_added", poll_added),
        ("poll_option_deleted", poll_deleted),
        ("chat_owner_left", owner_left),
        ("chat_owner_changed", owner_changed),
    ] {
        if body[key].is_object() {
            return render(&body[key]);
        }
    }
    for (key, label) in [
        ("photo", "photo"),
        ("document", "document"),
        ("voice", "voice message"),
        ("audio", "audio"),
        ("video", "video"),
        ("video_note", "video note"),
        ("animation", "animation"),
        ("sticker", "sticker"),
    ] {
        if !body[key].is_null() {
            return format!("[Telegram {label}]");
        }
    }
    for (key, render) in [
        ("story", story as fn(&Value) -> String),
        ("location", location),
        ("venue", venue),
        ("contact", contact),
        ("poll", poll),
    ] {
        if body[key].is_object() {
            return render(&body[key]);
        }
    }
    "[Telegram message]".into()
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => Some(value.to_string()),
        Value::Bool(value) => Some(if *value { "1".into() } else { String::new() }),
        _ => None,
    }
}

fn field(lines: &mut Vec<String>, label: &str, value: &Value) {
    if let Some(value) = scalar(value) {
        lines.push(format!("{label}: {value}"));
    }
}

fn heading(text: &str) -> Vec<String> {
    vec![format!("Telegram {text}")]
}

fn checklist(data: &Value) -> String {
    let mut lines = heading("checklist");
    field(&mut lines, "Title", &data["title"]);
    for task in items(&data["tasks"])
        .iter()
        .take(20)
        .filter(|task| task.is_object())
    {
        let marker = if task["is_checked"] == true {
            "[x]"
        } else {
            "[ ]"
        };
        lines.push(format!(
            "{marker} {}",
            task["text"].as_str().unwrap_or("Task").trim()
        ));
    }
    lines.join("\n")
}

fn paid_media(data: &Value) -> String {
    let mut lines = heading("paid media");
    field(&mut lines, "Stars", &data["star_count"]);
    let items = items(&data["paid_media"]);
    if !items.is_empty() {
        let types: Vec<_> = items
            .iter()
            .filter_map(|item| item["type"].as_str())
            .collect();
        let types = if types.is_empty() {
            String::new()
        } else {
            format!(" ({})", types.join(", "))
        };
        lines.push(format!("Items: {}{types}", items.len()));
    }
    lines.join("\n")
}

fn live_photo(data: &Value) -> String {
    let mut lines = heading("live photo");
    for (label, key) in [
        ("Width", "width"),
        ("Height", "height"),
        ("Duration", "duration"),
    ] {
        field(&mut lines, label, &data[key]);
    }
    lines.join("\n")
}

fn name(data: &Value) -> String {
    format!(
        "{} {}",
        data["first_name"].as_str().unwrap_or_default().trim(),
        data["last_name"].as_str().unwrap_or_default().trim()
    )
    .trim()
    .into()
}

fn person(data: &Value) -> String {
    [
        (!name(data).is_empty()).then(|| name(data)),
        data["username"].as_str().map(|name| format!("@{name}")),
        scalar(&data["id"]).map(|id| format!("({id})")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

fn person_line(lines: &mut Vec<String>, label: &str, data: &Value) {
    let person = person(data);
    if !person.is_empty() {
        lines.push(format!("{label}: {person}"));
    }
}

fn managed_bot(data: &Value) -> String {
    let mut lines = heading("managed bot created");
    person_line(&mut lines, "Bot", &data["bot"]);
    field(&mut lines, "Manage URL", &data["manage_url"]);
    lines.join("\n")
}

fn poll_added(data: &Value) -> String {
    let mut lines = heading("poll option added");
    field(&mut lines, "Poll ID", &data["poll_id"]);
    field(&mut lines, "Option", &data["option"]["text"]);
    lines.join("\n")
}

fn poll_deleted(data: &Value) -> String {
    let mut lines = heading("poll option deleted");
    field(&mut lines, "Poll ID", &data["poll_id"]);
    field(&mut lines, "Option ID", &data["option_id"]);
    lines.join("\n")
}

fn owner_left(data: &Value) -> String {
    let mut lines = heading("chat owner left");
    person_line(&mut lines, "Previous owner", &data["old_owner"]);
    lines.join("\n")
}

fn owner_changed(data: &Value) -> String {
    let mut lines = heading("chat owner changed");
    person_line(&mut lines, "Previous owner", &data["old_owner"]);
    person_line(&mut lines, "New owner", &data["new_owner"]);
    lines.join("\n")
}

fn story(data: &Value) -> String {
    let chat = &data["chat"];
    let title = chat["title"]
        .as_str()
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let name = name(chat);
            if name.is_empty() {
                scalar(&chat["id"]).unwrap_or_else(|| "unknown chat".into())
            } else {
                name
            }
        });
    let id = scalar(&data["id"]).unwrap_or_else(|| "unknown".into());
    format!("Telegram story {id} from {title}")
}

fn suggested_post(data: &Value) -> String {
    let mut lines = heading("suggested post");
    field(&mut lines, "State", &data["state"]);
    if let Some(amount) = scalar(&data["price"]["amount"]) {
        let currency = data["price"]["currency"].as_str().unwrap_or("XTR");
        lines.push(format!("Price: {amount} {currency}"));
    }
    if let Some(date) = data["send_date"]
        .as_i64()
        .and_then(|date| OffsetDateTime::from_unix_timestamp(date).ok())
        && let Ok(date) = date.format(&Rfc3339)
    {
        // Carbon's ISO 8601 representation spells out UTC.
        lines.push(format!("Send date: {}+00:00", date.trim_end_matches('Z')));
    }
    lines.join("\n")
}

fn coordinates(data: &Value) -> Option<String> {
    let lat = scalar(&data["latitude"]).filter(|s| s.parse::<f64>().is_ok_and(f64::is_finite))?;
    let lon = scalar(&data["longitude"]).filter(|s| s.parse::<f64>().is_ok_and(f64::is_finite))?;
    Some(format!(
        "Telegram location\nLatitude: {lat}\nLongitude: {lon}\nMap: https://maps.google.com/?q={lat},{lon}"
    ))
}

fn location(data: &Value) -> String {
    coordinates(data).unwrap_or_else(|| "[Telegram location]".into())
}

fn venue(data: &Value) -> String {
    let mut lines = heading("venue");
    field(&mut lines, "Title", &data["title"]);
    field(&mut lines, "Address", &data["address"]);
    if let Some(location) = coordinates(&data["location"]) {
        lines.push(String::new());
        lines.push(location);
    }
    lines.join("\n")
}

fn contact(data: &Value) -> String {
    let mut lines = heading("contact");
    let name = name(data);
    if !name.is_empty() {
        lines.push(format!("Name: {name}"));
    }
    field(&mut lines, "Phone", &data["phone_number"]);
    field(&mut lines, "Telegram user ID", &data["user_id"]);
    lines.join("\n")
}

fn poll(data: &Value) -> String {
    let mut lines = heading("poll");
    field(&mut lines, "Question", &data["question"]);
    for option in items(&data["options"])
        .iter()
        .take(10)
        .filter(|option| option.is_object())
    {
        let text = option["text"].as_str().unwrap_or("Option");
        let votes = option["voter_count"]
            .as_i64()
            .map_or_else(String::new, |n| format!(" ({n} votes)"));
        lines.push(format!("- {text}{votes}"));
    }
    lines.join("\n")
}
