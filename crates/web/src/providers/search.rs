//! JSON search APIs, text search, and native citations.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};

use super::{Provider, bearer, is_container, items, map};
use crate::{
    WebError, WebSearchRequest, WebSearchResponse, WebSearchResult,
    php_compat::{
        strings::finite_number,
        strip_tags::strip_tags,
        trim,
        url::{http_build_query, rawurlencode},
        utf8::utf8_to_utf8,
    },
    value_objects::{limit, non_empty, source_url, string_field},
};

impl Provider<'_> {
    /// Build and send a search request in the selected provider's wire format.
    pub(super) async fn search_builtin(
        &self,
        request: &WebSearchRequest,
    ) -> Result<WebSearchResponse, WebError> {
        let id = self.config.id.as_str();
        let workspace = request.workspace_id.as_deref();
        match id {
            "zai" => return self.zai_search(request).await,
            "jina" => return self.jina_search(request).await,
            _ => {}
        }
        let base = self.endpoint(workspace, "base_url")?;
        let n = request.max_results.clamp(1, 20);
        let mode = request.mode.as_deref();
        let mut http = match id {
            "brave" | "searxng" => {
                let (path, query) = if id == "brave" {
                    (
                        "/res/v1/web/search",
                        json!({
                            "q": request.query, "count": n, "country": request.country,
                            "search_lang": request.language, "freshness": request.recency
                        }),
                    )
                } else {
                    (
                        "/search",
                        json!({"q": request.query, "format": "json",
                        "language": request.language.as_deref().filter(|v| *v != "0").unwrap_or("auto")}),
                    )
                };
                let params = map(&query)
                    .into_iter()
                    .filter(|(_, value)| value.as_str() != Some(""))
                    .collect::<Vec<_>>();
                self.request(
                    format!("{base}{path}?{}", http_build_query(&params)),
                    request.timeout_seconds,
                )
            }
            _ => {
                let (path, mut body) = match id {
                    "tavily" => (
                        "/search",
                        json!({
                            "query": request.query, "max_results": n,
                            "search_depth": if matches!(mode, Some("deep" | "advanced")) || request.search_depth == "advanced" { "advanced" } else { "basic" },
                            "include_answer": request.include_answer, "include_raw_content": false,
                            "include_domains": request.allowed_domains, "exclude_domains": request.blocked_domains,
                            "topic": if request.recency.as_deref() == Some("news") { "news" } else { "general" },
                            "country": request.country,
                        }),
                    ),
                    "exa" => (
                        "/search",
                        json!({"query": request.query, "numResults": n,
                        "type": mode.filter(|mode| matches!(*mode, "auto" | "fast" | "deep")).unwrap_or("auto"),
                        "contents": {"text": {"maxCharacters": 1000}}}),
                    ),
                    "firecrawl" => ("/v1/search", json!({"query": request.query, "limit": n})),
                    "parallel" => (
                        "/v1beta/search",
                        json!({"search_queries": [request.query], "objective": request.query,
                        "processor": if mode == Some("deep") { "pro" } else { "base" }, "max_results": n}),
                    ),
                    "perplexity" => ("/search", perplexity_body(request, n)),
                    "openai_native" => (
                        "/responses",
                        openai_body(
                            request,
                            self.config.options.get("model").unwrap_or(&Value::Null),
                        ),
                    ),
                    "anthropic_native" => (
                        "/v1/messages",
                        anthropic_body(
                            request,
                            self.config.options.get("model").unwrap_or(&Value::Null),
                            self.config.options.get("max_uses").unwrap_or(&Value::Null),
                        ),
                    ),
                    _ => {
                        return Err(WebError::provider(format!(
                            "{} does not support search.",
                            self.config.label
                        )));
                    }
                };
                if let Some(fields) = body.as_object_mut() {
                    fields.retain(|_, value| {
                        !value.is_null()
                            && (id != "tavily" || value.as_array().is_none_or(|v| !v.is_empty()))
                    });
                }
                self.request(format!("{base}{path}"), request.timeout_seconds)
                    .json(map(&body))
            }
        };
        http.header("Accept", "application/json");
        if id != "searxng" {
            let key = self.required_key(workspace)?;
            match id {
                "brave" => http.header("X-Subscription-Token", key),
                "anthropic_native" => {
                    http.header("x-api-key", key);
                    http.header("anthropic-version", "2023-06-01");
                }
                "exa" | "parallel" => http.header("x-api-key", key),
                _ => http.header("Authorization", bearer(&key)),
            }
        }
        let data = self.json_response(http).await?;
        Ok(match id {
            "anthropic_native" | "openai_native" => native_results(id, request, &data),
            _ => json_results(id, request, &data),
        })
    }

    /// Jina returns a reader-friendly plain text listing.
    async fn jina_search(&self, request: &WebSearchRequest) -> Result<WebSearchResponse, WebError> {
        let workspace = request.workspace_id.as_deref();
        let base = self.endpoint(workspace, "search_url")?;
        let mut http = self.request(
            format!("{base}/{}", rawurlencode(&request.query)),
            request.timeout_seconds,
        );
        self.jina_auth(&mut http, workspace);
        let response = self.send(http).await?;
        self.check_response(&response)?;
        let text = utf8_to_utf8(&response.body);
        static LINKS: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\((https?://[^)]+)\)([^\n]*)").ok());
        let mut results: Vec<_> = LINKS
            .iter()
            .flat_map(|regex| regex.captures_iter(&text))
            .take(request.max_results.max(1) as usize)
            .map(|capture| {
                let url = trim(&capture[2]);
                WebSearchResult {
                    title: trim(&capture[1]).to_owned(),
                    url: url.to_owned(),
                    source: source_url(url),
                    snippet: if request.include_snippets {
                        trim(&capture[3]).to_owned()
                    } else {
                        String::new()
                    },
                    ..WebSearchResult::default()
                }
            })
            .collect();
        let text = limit(&text, request.output_limit_chars);
        if results.is_empty() {
            results.push(WebSearchResult {
                title: "Jina search response".to_owned(),
                snippet: text.clone(),
                ..WebSearchResult::default()
            });
        }
        let mut result = WebSearchResponse::new(&self.config.id, &request.query, results);
        result.metadata = map(&json!({"raw_response": text}));
        Ok(result)
    }

    /// Jina also supports anonymous reader requests.
    pub(super) fn jina_auth(
        &self,
        http: &mut crate::transport::HttpRequest,
        workspace: Option<&str>,
    ) {
        let key = self.config.api_key(self.credentials, workspace);
        if !key.is_empty() {
            http.header("Authorization", bearer(&key));
        }
    }
}

/// Search shaping for Perplexity's search endpoint.
fn perplexity_body(r: &WebSearchRequest, n: i64) -> Value {
    let domains = if !r.allowed_domains.is_empty() {
        Some(r.allowed_domains.clone())
    } else if !r.blocked_domains.is_empty() {
        Some(
            r.blocked_domains
                .iter()
                .map(|domain| format!("-{domain}"))
                .collect(),
        )
    } else {
        None
    };
    json!({"query": r.query, "max_results": n, "country": r.country,
        "search_language_filter": r.language.as_ref().map(|v| [v]), "search_recency_filter": r.recency,
        "max_tokens": 10_000, "search_domain_filter": domains})
}

/// OpenAI Responses API request with the native search tool.
fn openai_body(r: &WebSearchRequest, model: &Value) -> Value {
    let mut tool = json!({"type": "web_search", "external_web_access": r.mode.as_deref().is_some_and(|mode| mode != "cached")});
    if !r.allowed_domains.is_empty() {
        tool["filters"] = json!({"allowed_domains": r.allowed_domains});
    }
    json!({"model": model, "tools": [tool], "tool_choice": "auto",
        "include": ["web_search_call.action.sources"],
        "input": format!("Search the web for this query and return the most relevant cited findings: {}", r.query)})
}

/// Anthropic Messages API request with native search constraints.
fn anthropic_body(r: &WebSearchRequest, model: &Value, max_uses: &Value) -> Value {
    let mut tool = json!({"type": "web_search_20250305", "name": "web_search",
        "max_uses": max_uses.as_i64().unwrap_or(5)});
    if !r.allowed_domains.is_empty() {
        tool["allowed_domains"] = json!(r.allowed_domains);
    } else if !r.blocked_domains.is_empty() {
        tool["blocked_domains"] = json!(r.blocked_domains);
    }
    json!({"model": model, "max_tokens": 2048,
        "messages": [{"role": "user", "content": format!("Search the web and cite sources for: {}", r.query)}],
        "tools": [tool]})
}

/// Normalize results from search APIs with a conventional list of links.
fn json_results(id: &str, r: &WebSearchRequest, data: &Value) -> WebSearchResponse {
    let list = match id {
        "brave" => &data["web"]["results"],
        "firecrawl" if is_container(&data["data"]) => &data["data"],
        "parallel" if !is_container(&data["results"]) => &data["web"],
        _ => &data["results"],
    };
    let max_results = if id == "searxng" {
        r.max_results.max(0) as usize
    } else {
        usize::MAX
    };
    let results = items(list)
        .take(max_results)
        .filter(|item| is_container(item))
        .map(|item| {
            let url = string_field(item, "url", "");
            let snippet = if r.include_snippets {
                match id {
                    "brave" => strip_tags(&string_field(item, "description", "")),
                    "exa" => string_field(item, "text", ""),
                    "firecrawl" => {
                        string_field(item, "description", &string_field(item, "markdown", ""))
                    }
                    "parallel" => {
                        string_field(item, "description", &string_field(item, "snippet", ""))
                    }
                    "perplexity" => string_field(item, "snippet", ""),
                    _ => string_field(item, "content", ""),
                }
            } else {
                String::new()
            };
            let date_key = match id {
                "brave" => "age",
                "exa" => "publishedDate",
                "tavily" => "published_date",
                "perplexity" => "date",
                _ => "",
            };
            WebSearchResult {
                title: string_field(item, "title", &url),
                source: source_url(&url),
                url,
                snippet,
                score: if matches!(id, "exa" | "searxng" | "tavily") {
                    finite_number(&item["score"])
                } else {
                    None
                },
                published_at: non_empty(string_field(item, date_key, "")),
                metadata: map(&match id {
                    "tavily" => json!({"raw_content_available": !item["raw_content"].is_null()}),
                    "searxng" => json!({"engine": item["engine"]}),
                    "perplexity" => json!({"last_updated": item["last_updated"]}),
                    _ => Value::Null,
                }),
                ..WebSearchResult::default()
            }
        })
        .collect();
    let mut response = WebSearchResponse::new(id, &r.query, results);
    if id == "tavily" {
        response.answer = data["answer"]
            .as_str()
            .map(|answer| limit(answer, r.output_limit_chars));
    }
    response.metadata = map(&match id {
        "brave" => {
            json!({"query": data.get("query").filter(|v| !v.is_null()).cloned().unwrap_or(json!([]))})
        }
        "searxng" => {
            json!({"answers": data.get("answers").filter(|v| !v.is_null()).cloned().unwrap_or(json!([]))})
        }
        "exa" => json!({"requestId": data["requestId"]}),
        "perplexity" => json!({"id": data["id"]}),
        _ => json!({"raw": data}),
    });
    response
}

/// Assemble native answer text and deduplicate citations by their full URL.
fn native_results(id: &str, r: &WebSearchRequest, data: &Value) -> WebSearchResponse {
    let anthropic = id == "anthropic_native";
    let parts: Vec<_> = if anthropic {
        items(&data["content"]).collect()
    } else {
        items(&data["output"])
            .flat_map(|item| items(&item["content"]))
            .collect()
    };
    let joined = parts
        .iter()
        .filter(|item| !anthropic || item["type"] == "text")
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let answer = if anthropic {
        trim(&joined)
    } else {
        data["output_text"]
            .as_str()
            .unwrap_or_else(|| trim(&joined))
    };
    let mut citations = IndexMap::new();
    for citation in parts.iter().flat_map(|part| {
        items(
            &part[if anthropic {
                "citations"
            } else {
                "annotations"
            }],
        )
    }) {
        if !anthropic && citation["type"] != "url_citation" {
            continue;
        }
        let url = string_field(citation, "url", "");
        if !url.is_empty() {
            citations.insert(
                url.clone(),
                WebSearchResult {
                    title: string_field(citation, "title", &url),
                    source: source_url(&url),
                    url,
                    snippet: if r.include_snippets {
                        limit(answer, 700)
                    } else {
                        String::new()
                    },
                    ..WebSearchResult::default()
                },
            );
        }
    }
    let answer = limit(answer, r.output_limit_chars);
    let mut results: Vec<_> = citations.into_values().collect();
    if results.is_empty() {
        let provider = if anthropic { "Anthropic" } else { "OpenAI" };
        results.push(WebSearchResult {
            title: format!("{provider} native web search response"),
            snippet: answer.clone(),
            ..WebSearchResult::default()
        });
    }
    let mut response = WebSearchResponse::new(id, &r.query, results);
    response.answer = Some(answer);
    response.metadata = map(&if anthropic {
        json!({"id": data["id"], "usage": data["usage"]})
    } else {
        json!({"id": data["id"]})
    });
    response
}
