//! Project Telegram media onto connection-scoped file references. Never access
//! the network or derive an operator filesystem path from a Telegram filename.

use serde_json::Value;

use super::{items, string};
use crate::FileRef;

/// Preserve the PHP extractor's stable ordering and highest-size photo choice.
pub(super) fn files(body: &Value) -> Vec<FileRef> {
    let mut files = Vec::new();
    push(
        &mut files,
        largest(&body["photo"]),
        "photo",
        "image/jpeg",
        None,
    );
    for (key, mime) in [
        ("document", "application/octet-stream"),
        ("voice", "audio/ogg"),
        ("audio", "audio/mpeg"),
        ("video", "video/mp4"),
        ("video_note", "video/mp4"),
        ("animation", "video/mp4"),
        ("sticker", "image/webp"),
    ] {
        push(&mut files, &body[key], key, mime, None);
    }
    live_photo(&mut files, &body["live_photo"], "");
    for (index, item) in items(&body["paid_media"]["paid_media"]).iter().enumerate() {
        match item["type"].as_str() {
            Some("photo") => push(
                &mut files,
                largest(&item["photo"]),
                "paid_media_photo",
                "image/jpeg",
                Some(format!("paid-media-{index}.jpg")),
            ),
            Some("video") => push(
                &mut files,
                &item["video"],
                "paid_media_video",
                "video/mp4",
                Some(format!("paid-media-{index}.mp4")),
            ),
            Some("live_photo") => live_photo(&mut files, &item["live_photo"], "paid_media_"),
            _ => {}
        }
    }
    files
}

fn live_photo(files: &mut Vec<FileRef>, data: &Value, prefix: &str) {
    if data.is_object() {
        push(
            files,
            largest(&data["photo"]),
            &format!("{prefix}live_photo"),
            "image/jpeg",
            None,
        );
        push(
            files,
            &data["video"],
            &format!("{prefix}live_photo_video"),
            "video/mp4",
            None,
        );
    }
}

fn largest(photos: &Value) -> &Value {
    items(photos)
        .iter()
        .max_by_key(|photo| photo["file_size"].as_u64())
        .unwrap_or(&Value::Null)
}

fn push(
    files: &mut Vec<FileRef>,
    media: &Value,
    kind: &str,
    mime: &str,
    default_name: Option<String>,
) {
    if let Some(file_id) = string(&media["file_id"]).filter(|id| !id.is_empty()) {
        files.push(FileRef {
            kind: kind.into(),
            file_id,
            file_unique_id: string(&media["file_unique_id"]),
            file_name: string(&media["file_name"]).or(default_name),
            mime_type: string(&media["mime_type"]).or_else(|| Some(mime.into())),
            size: media["file_size"].as_u64(),
        });
    }
}
