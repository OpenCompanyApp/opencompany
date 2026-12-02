//! Agent-facing tool input and presentation. Workspace and actor IDs are supplied by the app.

use base64::{
    Engine as _,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};

use crate::{
    JsonMap, WebError, WebFetchRequest, WebFetchResponse, WebSearchRequest, WebSearchResponse,
    extraction::MarkdownPageExtractor,
    managers::WebManagers,
    php_compat::{
        collapse_whitespace,
        json::{PRETTY_PRINT, UNESCAPED_SLASHES, php_json_encode},
        strings::{
            int_cast, non_blank_string, string_cast, string_list, string_or_empty, validate_bool,
        },
        trim,
    },
};

/// Authenticated actor scope, distinct from tool-call JSON.
#[derive(Debug, Default)]
pub struct ToolActor {
    /// Workspace governing execution.
    pub workspace_id: Option<String>,
    /// Agent requesting the tool.
    pub agent_id: Option<String>,
    /// Human the agent acts for.
    pub user_id: Option<String>,
}

impl WebManagers<'_> {
    /// Run web_search from an agent tool call and return the formatter's output.
    pub async fn search_tool(&self, arguments: &JsonMap, actor: &ToolActor) -> String {
        let input = ToolInput(arguments);
        let ws = actor.workspace_id.as_deref();
        let fallback = |key| {
            ws.and_then(|id| self.settings.get(Some(id), key))
                .unwrap_or(Value::Null)
        };
        let domains = |keys: &[&str], setting| {
            input.value(keys).map_or_else(
                || string_list(Some(&fallback(setting))),
                |value| string_list(Some(value)),
            )
        };
        let locale = |key, setting| {
            input
                .value(&[key])
                .map_or_else(|| non_blank_string(&fallback(setting)), non_blank_string)
        };
        let request = WebSearchRequest {
            query: string_or_empty(input.value(&["query"])),
            provider: input.optional(&["provider"]),
            max_results: input
                .integer(&["max_results", "maxResults"])
                .unwrap_or_else(|| {
                    int_cast(&self.setting(
                        ws,
                        "web_search_max_results",
                        "web.search.max_results",
                        json!(8),
                    ))
                }),
            allowed_domains: domains(
                &["allowed_domains", "allowedDomains"],
                "web_allowed_domains",
            ),
            blocked_domains: domains(
                &["blocked_domains", "blockedDomains"],
                "web_blocked_domains",
            ),
            search_depth: input.text(&["search_depth", "searchDepth"], "basic"),
            include_snippets: input.boolean(&["include_snippets", "includeSnippets"], true),
            include_answer: input.boolean(&["include_answer", "includeAnswer"], false),
            mode: input.optional(&["mode"]),
            country: locale("country", "web_country"),
            language: locale("language", "web_language"),
            recency: locale("recency", "web_recency"),
            timeout_seconds: input.integer(&["timeout_seconds", "timeoutSeconds"]),
            output_limit_chars: input
                .integer(&["output_limit_chars", "outputLimitChars"])
                .unwrap_or_else(|| {
                    self.defaults
                        .get("web.search.output_limit_chars")
                        .map_or(60_000, int_cast)
                }),
            no_cache: input.boolean(&["no_cache", "noCache"], false),
            workspace_id: actor.workspace_id.clone(),
            agent_id: actor.agent_id.clone(),
            user_id: actor.user_id.clone(),
        };
        match self.search(&request).await {
            Ok(response) => format_search(&response),
            Err(error) => format!("Error: {error}"),
        }
    }

    /// Run web_fetch and format the selected portion of the page.
    pub async fn fetch_tool(&self, arguments: &JsonMap, actor: &ToolActor) -> String {
        let input = ToolInput(arguments);
        let request = WebFetchRequest {
            url: string_or_empty(input.value(&["url"])),
            provider: input.optional(&["provider"]),
            mode: input.text(&["mode"], "main"),
            format: input.text(&["format"], "markdown"),
            max_chars: input
                .integer(&["max_chars", "maxChars"])
                .unwrap_or_else(|| {
                    int_cast(&self.setting(
                        actor.workspace_id.as_deref(),
                        "web_fetch_max_chars",
                        "web.fetch.max_chars",
                        json!(12000),
                    ))
                }),
            summarize: input.boolean(&["summarize"], false),
            prompt: input.optional(&["prompt"]),
            heading: input.optional(&["heading"]),
            section_id: input.optional(&["section_id", "sectionId"]),
            r#match: input.optional(&["match"]),
            start_after: input.optional(&["start_after", "startAfter"]),
            end_before: input.optional(&["end_before", "endBefore"]),
            chunk_token: input.optional(&["chunk_token", "chunkToken"]),
            timeout_seconds: input.integer(&["timeout_seconds", "timeoutSeconds", "timeout"]),
            strategy: input.text(&["strategy"], "auto"),
            include_metadata: input.boolean(&["include_metadata", "includeMetadata"], true),
            include_outline: input.boolean(&["include_outline", "includeOutline"], true),
            output_limit_chars: input
                .integer(&["output_limit_chars", "outputLimitChars"])
                .unwrap_or_else(|| {
                    self.defaults
                        .get("web.fetch.output_limit_chars")
                        .map_or(100_000, int_cast)
                }),
            no_cache: input.boolean(&["no_cache", "noCache"], false),
            workspace_id: actor.workspace_id.clone(),
            agent_id: actor.agent_id.clone(),
            user_id: actor.user_id.clone(),
        }
        .normalized();
        let output = async {
            let response = self.fetch(&request).await?;
            let response = select_page(&response, &request)?;
            Ok::<_, WebError>(format_fetch(&response, &request))
        }
        .await;
        output.unwrap_or_else(|error| format!("Error: {error}"))
    }
}

/// PHP input aliases are first non-null, including blank values.
struct ToolInput<'a>(&'a JsonMap);

impl ToolInput<'_> {
    /// Find a supplied argument by precedence.
    fn value(&self, keys: &[&str]) -> Option<&Value> {
        keys.iter()
            .filter_map(|key| self.0.get(*key))
            .find(|value| !value.is_null())
    }

    /// Tool fields that accept nonblank strings.
    fn optional(&self, keys: &[&str]) -> Option<String> {
        self.value(keys).and_then(non_blank_string)
    }

    /// Tool fields that are scalar-cast.
    fn text(&self, keys: &[&str], fallback: &str) -> String {
        self.value(keys)
            .and_then(string_cast)
            .unwrap_or_else(|| fallback.to_owned())
    }

    /// PHP integer coercion for argument limits.
    fn integer(&self, keys: &[&str]) -> Option<i64> {
        self.value(keys).map(int_cast)
    }

    /// Boolean input accepts string spellings used by existing tool callers.
    fn boolean(&self, keys: &[&str], fallback: bool) -> bool {
        self.value(keys).and_then(validate_bool).unwrap_or(fallback)
    }
}

/// Select and slice the content before formatting a tool response.
pub fn select_page(
    response: &WebFetchResponse,
    request: &WebFetchRequest,
) -> Result<WebFetchResponse, WebError> {
    let request = request.normalized();
    let r = &request;
    let (source, mut content, offset) = match r.mode.as_str() {
        "metadata" | "outline" => (r.mode.clone(), String::new(), 0),
        "section" => {
            let (source, content) = select_section(response, r)?;
            (source, content, 0)
        }
        "match" => {
            let (source, content) =
                select_matches(response, r.r#match.as_deref().unwrap_or_default())?;
            (source, content, 0)
        }
        "chunk" => {
            let token = r
                .chunk_token
                .as_ref()
                .ok_or_else(|| WebError::permanent("chunk_token is required when mode=chunk."))?;
            let data = decode_token(token)?;
            let source = data["source"].as_str().unwrap_or("content");
            let offset = int_cast(&data["offset"]).max(0) as usize;
            let (source, content) = if source == "content" {
                (source.to_owned(), base_content(response, r))
            } else if let Some(id) = source.strip_prefix("section:") {
                let content = response.sections.get(id).ok_or_else(invalid_source)?;
                (source.to_owned(), content.clone())
            } else if let Some(needle) = source.strip_prefix("match:") {
                select_matches(response, needle)?
            } else {
                return Err(invalid_source());
            };
            (source, content, offset)
        }
        _ => ("content".to_owned(), base_content(response, r), 0),
    };
    if r.format == "text" && !matches!(source.as_str(), "metadata" | "outline") {
        content = MarkdownPageExtractor.markdown_to_plain_text(&content);
    }
    let mut chars = content.chars().skip(offset);
    let slice = chars
        .by_ref()
        .take(r.max_chars as usize)
        .collect::<String>();
    let token = chars.next().map(|_| {
        let payload =
            json!({"source": source, "offset": offset.saturating_add(r.max_chars as usize)});
        URL_SAFE_NO_PAD.encode(php_json_encode(&payload, 0))
    });
    let meta = [("selected_source".to_owned(), source.into())]
        .into_iter()
        .collect();
    Ok(response.with_content(slice, token.is_some(), token, meta))
}

/// Find a requested section by exact id, normalized id, or heading.
fn select_section(
    response: &WebFetchResponse,
    request: &WebFetchRequest,
) -> Result<(String, String), WebError> {
    let selected = request
        .section_id
        .as_deref()
        .and_then(|id| {
            response.sections.get_key_value(id).or_else(|| {
                let requested = slug(id);
                response
                    .sections
                    .iter()
                    .find(|(key, _)| slug(key) == requested)
            })
        })
        .or_else(|| {
            let name = request.heading.as_deref()?;
            response
                .outline
                .iter()
                .find(|entry| entry.title.eq_ignore_ascii_case(name))
                .and_then(|entry| response.sections.get_key_value(&entry.id))
        });
    if let Some((id, content)) = selected {
        return Ok((format!("section:{id}"), content.clone()));
    }
    let mut message = "Requested section was not found. Use outline mode first to inspect available section ids and headings.".to_owned();
    if !response.sections.is_empty() {
        let ids = response
            .sections
            .keys()
            .take(12)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        message.push_str(&format!(" Available section ids: {ids}"));
    }
    Err(WebError::permanent(message))
}

/// Normalize a section selector without inventing a slug for blank text.
fn slug(value: &str) -> String {
    let value = trim(value).to_lowercase();
    value
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Return every section containing a case-insensitive match.
fn select_matches(response: &WebFetchResponse, needle: &str) -> Result<(String, String), WebError> {
    if trim(needle).is_empty() {
        return Err(WebError::permanent("match is required when mode=match."));
    }
    let query = needle.to_ascii_lowercase();
    let blocks = response
        .sections
        .iter()
        .filter_map(|(id, content)| {
            if !content.to_ascii_lowercase().contains(&query) {
                return None;
            }
            let title = response
                .outline
                .iter()
                .find(|entry| entry.id == *id)
                .map_or(id.as_str(), |entry| &entry.title);
            Some(format!("## {title}\n\n{content}"))
        })
        .collect::<Vec<_>>();
    if blocks.is_empty() {
        return Err(WebError::permanent(format!(
            "No matching content found for '{needle}'."
        )));
    }
    Ok((format!("match:{needle}"), blocks.join("\n\n")))
}

/// Use HTML only for an explicitly requested whole-page HTML view.
fn base_content(response: &WebFetchResponse, request: &WebFetchRequest) -> String {
    if request.format == "html"
        && let Some(html) = response.raw_html.as_ref().filter(|html| !html.is_empty())
    {
        return html.clone();
    }
    if request.format == "text" {
        return MarkdownPageExtractor.markdown_to_plain_text(&response.content);
    }
    response.content.clone()
}

/// Parse tokens from the current and PHP implementations, accepting padded or unpadded forms.
fn decode_token(token: &str) -> Result<Value, WebError> {
    URL_SAFE_NO_PAD
        .decode(token)
        .or_else(|_| URL_SAFE.decode(token))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|data| data.is_object() || data.is_array())
        .ok_or_else(|| WebError::provider("Invalid chunk token."))
}

fn invalid_source() -> WebError {
    WebError::permanent("Chunk token could not be resolved against the current page content.")
}

/// Format a search as a concise summary followed by the structured response.
pub fn format_search(response: &WebSearchResponse) -> String {
    let mut lines = vec![
        format!("Provider: {}", response.provider),
        format!("Query: {}", response.query),
        format!("Results: {}", response.results.len()),
    ];
    if let Some(answer) = response
        .answer
        .as_deref()
        .map(trim)
        .filter(|answer| !answer.is_empty())
    {
        lines.extend([String::new(), "Answer:".to_owned(), answer.to_owned()]);
    }
    if !response.results.is_empty() {
        lines.extend([String::new(), "Top results:".to_owned()]);
        for (index, result) in response.results.iter().enumerate() {
            lines.push(format!("{}. {}", index + 1, result.title));
            if !result.url.is_empty() {
                lines.push(format!("   URL: {}", result.url));
            }
            if !result.snippet.is_empty() {
                let mut snippet = collapse_whitespace(trim(&result.snippet));
                if snippet.chars().count() > 280 {
                    snippet = snippet.chars().take(277).collect();
                    snippet.push_str("...");
                }
                lines.push(format!("   Snippet: {snippet}"));
            }
        }
    }
    lines.extend([String::new(), "Use web_fetch in metadata, outline, or section mode to inspect only the relevant parts of a result page.".to_owned()]);
    structured(lines, response.to_json())
}

/// Format a selected page with optional metadata, outline and continuation instructions.
pub fn format_fetch(response: &WebFetchResponse, request: &WebFetchRequest) -> String {
    let mut lines = vec![
        format!("Provider: {}", response.provider),
        format!("Mode: {}", request.mode),
        format!("URL: {}", response.url),
    ];
    if let Some(url) = response
        .final_url
        .as_ref()
        .filter(|url| **url != response.url)
    {
        lines.push(format!("Final URL: {url}"));
    }
    if let Some(title) = response.title.as_ref().filter(|title| !title.is_empty()) {
        lines.push(format!("Title: {title}"));
    }
    if request.include_metadata && !response.metadata.is_empty() {
        lines.extend([String::new(), "Metadata:".to_owned()]);
        lines.extend(response.metadata.iter().filter_map(|(key, value)| {
            string_cast(value).map(|value| format!("- {key}: {value}"))
        }));
    }
    if request.include_outline && !response.outline.is_empty() {
        lines.extend([String::new(), "Outline:".to_owned()]);
        lines.extend(response.outline.iter().map(|entry| {
            format!(
                "{}- {} [id: {}]",
                "  ".repeat(usize::from(entry.level.saturating_sub(1))),
                entry.title,
                entry.id
            )
        }));
    }
    if !matches!(request.mode.as_str(), "metadata" | "outline") {
        let content = if response.content.is_empty() {
            "[No content extracted]"
        } else {
            &response.content
        };
        lines.extend([String::new(), "Content:".to_owned(), content.to_owned()]);
    }
    if response.truncated
        && let Some(token) = &response.next_chunk_token
    {
        lines.extend([String::new(), "More content is available.".to_owned(), format!("Next chunk token: {token}"),
            "Use web_fetch with mode=\"chunk\" and this chunk_token to continue from the current position.".to_owned()]);
    }
    structured(lines, response.to_json())
}

/// Attach the PHP JSON shape used by tool consumers.
fn structured(mut lines: Vec<String>, value: Value) -> String {
    lines.extend([
        String::new(),
        "Structured data:".to_owned(),
        php_json_encode(&value, PRETTY_PRINT | UNESCAPED_SLASHES),
    ]);
    lines.join("\n")
}
