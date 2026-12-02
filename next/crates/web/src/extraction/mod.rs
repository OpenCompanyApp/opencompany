//! Content extraction shared by direct fetch and provider readers.

mod html;
mod markdown;

pub use html::HtmlPageExtractor;
pub use markdown::MarkdownPageExtractor;
pub(crate) use markdown::{fenced_json, split_lines, valid_url, word_count};
