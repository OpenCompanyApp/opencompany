//! Z.AI search transports. MCP sessions are scoped to one call and use bounded HTTP.

use serde_json::{Value, json};

use super::{Provider, bearer, decode_json, is_container, items, map};
use crate::{
    WebError, WebSearchRequest, WebSearchResponse, WebSearchResult,
    extraction::{fenced_json, split_lines, valid_url, word_count},
    php_compat::{ltrim, trim, url::parse_url_host},
    safety::matches_any,
    value_objects::{non_empty, string_field},
};

impl Provider<'_> {
    /// Prefer remote MCP results, with chat fallback for short queries and summaries.
    pub(super) async fn zai_search(
        &self,
        r: &WebSearchRequest,
    ) -> Result<WebSearchResponse, WebError> {
        let workspace = r.workspace_id.as_deref();
        let key = self
            .required_key(workspace)
            .map_err(|_| WebError::provider("Z.AI web search is not configured."))?;
        let remote = self.endpoint(workspace, "remote_url")?;
        let mut args = json!({"search_query": r.query,
            "content_size": if r.search_depth == "advanced" { "high" } else { "medium" }});
        if !r.allowed_domains.is_empty() {
            args["search_domain_filter"] = json!(r.allowed_domains.join(","));
        }
        let mut results = match self.mcp_call(&remote, &key, args).await {
            Ok(data) => items(&data)
                .filter_map(|item| {
                    let url = string_field(item, "link", "");
                    if url.is_empty() || blocked(&url, r) {
                        return None;
                    }
                    Some(WebSearchResult {
                        title: string_field(item, "title", &url),
                        url,
                        snippet: if r.include_snippets {
                            trim(&string_field(item, "content", "")).to_owned()
                        } else {
                            String::new()
                        },
                        source: Some(string_field(item, "media", "zai")),
                        published_at: item
                            .get("publish_date")
                            .filter(|value| !value.is_null())
                            .map(|_| string_field(item, "publish_date", "")),
                        ..WebSearchResult::default()
                    })
                })
                .collect::<Vec<_>>(),
            Err(error)
                if ["rate limit", "1302", "429"]
                    .iter()
                    .any(|needle| error.message().to_ascii_lowercase().contains(needle)) =>
            {
                return Err(WebError::provider(
                    "Z.AI web search is rate limited. Please retry shortly.",
                ));
            }
            Err(_) => Vec::new(),
        };

        let mut answer = None;
        let mut transport = "remote_mcp";
        if results.is_empty()
            || r.include_answer
            || word_count(&r.query) <= 1
            || r.query.chars().count() < 16
        {
            let (chat, chat_answer) = self.chat_search(r, &key).await?;
            if !chat.is_empty() {
                results = chat;
                transport = "chat_search";
            }
            answer = chat_answer;
        }
        results.truncate(r.max_results.max(0) as usize);
        let mut response = WebSearchResponse::new(&self.config.id, &r.query, results);
        response.answer = answer;
        response.metadata = map(&json!({"transport": transport, "remote_url": remote}));
        Ok(response)
    }

    /// Initialize a streamable HTTP session and unwrap the first text tool payload.
    async fn mcp_call(&self, remote: &str, key: &str, arguments: Value) -> Result<Value, WebError> {
        let (session, _) = self.mcp_send(remote, key, "", json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "opencompany", "version": "0.1"}}
        }), true).await?;
        self.mcp_send(
            remote,
            key,
            &session,
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            false,
        )
        .await?;
        let (_, payload) = self
            .mcp_send(
                remote,
                key,
                &session,
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": {"name": "web_search_prime", "arguments": arguments}
                }),
                true,
            )
            .await?;
        let mut text = items(&payload["content"])
            .filter(|item| item["type"] == "text")
            .find_map(|item| item["text"].as_str())
            .unwrap_or_default()
            .to_owned();
        if payload["isError"] == true {
            return Err(WebError::provider(
                non_empty(text).unwrap_or_else(|| "Remote MCP tool call failed.".to_owned()),
            ));
        }
        for _ in 0..3 {
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::String(embedded)) => text = embedded,
                Ok(value) if is_container(&value) => return Ok(value),
                _ => break,
            }
        }
        Ok(Value::Null)
    }

    /// Send one MCP request. Accept a JSON envelope or the first SSE event with a JSON payload.
    async fn mcp_send(
        &self,
        remote: &str,
        key: &str,
        session: &str,
        payload: Value,
        expect_payload: bool,
    ) -> Result<(String, Value), WebError> {
        let mut http = self.request(remote.to_owned(), None).json(map(&payload));
        http.header("Accept", "application/json, text/event-stream");
        http.header("Authorization", bearer(key));
        if !session.is_empty() {
            http.header("mcp-session-id", session);
        }
        let response = self.send(http).await?;
        if !response.successful() {
            return Err(WebError::provider(format!(
                "Remote MCP request failed ({}).",
                response.status
            )));
        }
        let session = non_empty(response.header("mcp-session-id").to_owned())
            .unwrap_or_else(|| session.to_owned());
        if !expect_payload {
            return Ok((session, Value::Null));
        }
        let decoded = if response
            .header("content-type")
            .to_ascii_lowercase()
            .contains("text/event-stream")
        {
            let text = String::from_utf8_lossy(&response.body)
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            text.split("\n\n").find_map(|event| {
                let data = event
                    .lines()
                    .filter_map(|line| line.strip_prefix("data:"))
                    .map(ltrim)
                    .collect::<Vec<_>>()
                    .join("\n");
                decode_json(data.as_bytes())
            })
        } else {
            decode_json(&response.body)
        };
        let decoded =
            decoded.ok_or_else(|| WebError::provider("Remote MCP response was not valid JSON."))?;
        if decoded.get("error").is_some_and(|value| !value.is_null()) {
            return Err(WebError::provider("Remote MCP returned a JSON-RPC error."));
        }
        let result = decoded
            .get("result")
            .filter(|value| !value.is_null())
            .unwrap_or(&decoded);
        if !is_container(result) {
            return Err(WebError::provider("Remote MCP result payload was invalid."));
        }
        Ok((session, result.clone()))
    }

    /// Request the chat search tool, then parse its JSON or documented line fallback.
    async fn chat_search(
        &self,
        r: &WebSearchRequest,
        key: &str,
    ) -> Result<(Vec<WebSearchResult>, Option<String>), WebError> {
        let base = self.endpoint(r.workspace_id.as_deref(), "base_url")?;
        let count = r.max_results.clamp(1, 10);
        let mut tool = json!({"enable": true, "search_engine": "search-prime", "search_result": true,
            "count": count, "content_size": if r.search_depth == "advanced" { "high" } else { "medium" }});
        if !r.allowed_domains.is_empty() {
            tool["search_domain_filter"] = json!(r.allowed_domains.join(","));
        }
        let mut instruction = format!(
            "Search the web for: {}. Return only valid JSON with keys \"answer\" and \"results\". \"answer\" should be a concise summary when requested, otherwise null. \"results\" should be an array of up to {count} objects with keys: title, url, source, published_at, snippet. Do not wrap the JSON in markdown fences.",
            r.query
        );
        if !r.include_answer {
            instruction.push_str(" Set \"answer\" to null.");
        }
        let mut http = self
            .request(format!("{base}/chat/completions"), Some(60))
            .json(map(&json!({
                "model": self.config.options.get("chat_model"),
                "messages": [{"role": "user", "content": instruction}],
                "tools": [{"type": "web_search", "web_search": tool}],
                "temperature": 0,
            })));
        http.header("Accept", "application/json");
        http.header("Authorization", bearer(key));
        let response = self.send(http).await?;
        let Some(data) = decode_json(&response.body).filter(|_| response.successful()) else {
            return Ok((Vec::new(), None));
        };
        let content = string_field(&data["choices"][0]["message"], "content", "");
        let content = trim(&content);
        if let Some(data) = decode_json(fenced_json(content).unwrap_or(content).as_bytes()) {
            let results = items(&data["results"])
                .filter_map(|item| {
                    let url = string_field(item, "url", "");
                    let url = trim(&url);
                    valid_url(url).then(|| {
                        chat_result(
                            url,
                            trim(&string_field(item, "title", url)),
                            trim(&string_field(item, "source", "")),
                            trim(&string_field(item, "published_at", "")),
                            trim(&string_field(item, "snippet", "")),
                        )
                    })
                })
                .collect();
            let answer = data["answer"]
                .as_str()
                .map(trim)
                .filter(|answer| !answer.is_empty())
                .map(str::to_owned);
            return Ok((results, answer));
        }
        let results = split_lines(content)
            .filter_map(|line| {
                let mut parts = trim(line).split(" | ").map(trim);
                let (title, url, source, date) =
                    (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
                (valid_url(url) && !blocked(url, r))
                    .then(|| chat_result(url, title, source, date, ""))
            })
            .collect();
        Ok((results, None))
    }
}

/// Match configured blocked domains when parsing provider-side fallbacks.
fn blocked(url: &str, r: &WebSearchRequest) -> bool {
    parse_url_host(url)
        .is_some_and(|host| matches_any(&host.to_ascii_lowercase(), &r.blocked_domains))
}

/// Fill the shared shape from the chat tool's text fields.
fn chat_result(url: &str, title: &str, source: &str, date: &str, snippet: &str) -> WebSearchResult {
    WebSearchResult {
        title: if title.is_empty() { url } else { title }.to_owned(),
        url: url.to_owned(),
        source: Some(if source.is_empty() { "zai" } else { source }.to_owned()),
        published_at: non_empty(date.to_owned()),
        snippet: snippet.to_owned(),
        ..WebSearchResult::default()
    }
}
