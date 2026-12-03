//! Third-party extractors and the reader REST API.

use serde_json::{Value, json};

use super::{Provider, bearer, decode_json, error_body, is_container, map};
use crate::{
    WebError, WebFetchRequest, WebFetchResponse,
    extraction::MarkdownPageExtractor,
    php_compat::{strings::non_blank_string, trim, utf8::utf8_to_utf8},
    value_objects::{first_item, limit, non_empty, string_field},
};

impl Provider<'_> {
    /// Vet the target before exposing it to any third-party reader.
    pub(super) async fn fetch_builtin(
        &self,
        r: &WebFetchRequest,
    ) -> Result<WebFetchResponse, WebError> {
        let id = self.config.id.as_str();
        if id == "direct" {
            return self.direct_fetch(r).await;
        }
        let workspace = r.workspace_id.as_deref();
        let zai_key = if id == "zai" {
            Some(
                self.required_key(workspace)
                    .map_err(|_| WebError::provider("Z.AI web reader is not configured."))?,
            )
        } else {
            None
        };
        let mut url = crate::safety::page_url(&r.url)?;
        self.policy.check(url.as_str())?;
        self.targets.check(&url).await?;
        url.set_fragment(None);
        let target = url.as_str();
        if let Some(key) = zai_key {
            return self.zai_reader(r, target, &key).await;
        }
        if id == "jina" {
            let base = self.endpoint(workspace, "reader_url")?;
            let target = target
                .strip_prefix("https://")
                .map_or_else(|| target.to_owned(), |path| format!("http://{path}"));
            let mut request = self.request(format!("{base}/{target}"), r.timeout_seconds);
            self.jina_auth(&mut request, workspace);
            let response = self.send(request).await?;
            self.check_response(&response)?;
            let content = utf8_to_utf8(&response.body);
            let mut result = base_response(id, r, &content);
            result.content_type = Some("text/markdown".to_owned());
            result.format = "markdown".to_owned();
            result.extraction_method = Some("jina_reader".to_owned());
            return Ok(result);
        }

        let format = if r.format == "html" {
            "html"
        } else {
            "markdown"
        };
        let (path, body) = match id {
            "tavily" => (
                "/extract",
                json!({"urls": [target], "extract_depth": "basic", "format": format}),
            ),
            "exa" => (
                "/contents",
                json!({"urls": [target], "text": {"maxCharacters": r.output_limit_chars}, "livecrawl": "fallback"}),
            ),
            "firecrawl" => ("/v1/scrape", json!({"url": target, "formats": [format]})),
            "parallel" => (
                "/v1beta/extract",
                json!({"urls": [target], "full_content": true}),
            ),
            _ => {
                return Err(WebError::provider(format!(
                    "{} does not support fetch.",
                    self.config.label
                )));
            }
        };
        let key = self.required_key(workspace)?;
        let base = self.endpoint(workspace, "base_url")?;
        let mut http = self
            .request(format!("{base}{path}"), r.timeout_seconds)
            .json(map(&body));
        http.header("Accept", "application/json");
        if matches!(id, "exa" | "parallel") {
            http.header("x-api-key", key);
        } else {
            http.header("Authorization", bearer(&key));
        }
        let data = self.json_response(http).await?;
        let item = match id {
            "firecrawl" if is_container(&data["data"]) => &data["data"],
            "firecrawl" => &data,
            "parallel" => first_item(&data).unwrap_or(&data),
            _ => first_item(&data).unwrap_or(&Value::Null),
        };
        let content = match id {
            "tavily" => string_field(item, "raw_content", &string_field(item, "content", "")),
            "exa" => string_field(item, "text", ""),
            "firecrawl" if format == "html" => string_field(item, "html", ""),
            "firecrawl" => string_field(item, "markdown", &string_field(item, "content", "")),
            _ => string_field(
                item,
                "content",
                &string_field(item, "text", &string_field(item, "markdown", "")),
            ),
        };
        let mut result = base_response(id, r, &content);
        result.title = non_empty(string_field(item, "title", ""));
        result.final_url = Some(string_field(item, "url", &r.url));
        match id {
            "tavily" => {
                result.meta =
                    map(&json!({"failed_results": item_or(&data["failed_results"], json!([]))}))
            }
            "exa" => {
                result.content_type = Some("text/plain".to_owned());
                result.format = "text".to_owned();
                result.extraction_method = Some("exa_contents".to_owned());
            }
            "firecrawl" => {
                result.metadata = map(&item["metadata"]);
                result.title = item["metadata"]["title"].as_str().map(str::to_owned);
                result.final_url = Some(string_field(&item["metadata"], "sourceURL", &r.url));
                result.raw_html = (format == "html").then_some(content);
                result.extraction_method = Some("firecrawl_scrape".to_owned());
                result.meta = map(&json!({"raw": data}));
            }
            "parallel" => {
                result.extraction_method = Some("parallel_extract".to_owned());
                result.meta = map(&json!({"raw": data}));
            }
            _ => {}
        }
        Ok(result)
    }

    /// Send Z.AI's reader request and populate structured page fields.
    async fn zai_reader(
        &self,
        r: &WebFetchRequest,
        target: &str,
        key: &str,
    ) -> Result<WebFetchResponse, WebError> {
        let base = self.endpoint(r.workspace_id.as_deref(), "base_url")?;
        let format = if r.format == "text" {
            "text"
        } else {
            "markdown"
        };
        let mut http = self
            .request(format!("{base}/reader"), r.timeout_seconds)
            .json(map(&json!({
                "url": target, "timeout": r.timeout_seconds.unwrap_or(30), "return_format": format,
                "no_cache": false, "retain_images": true, "with_links_summary": true,
            })));
        http.header("Accept", "application/json");
        http.header("Authorization", bearer(key));
        let response = self.send(http).await?;
        let data = decode_json(&response.body)
            .filter(|_| response.successful())
            .ok_or_else(|| {
                WebError::provider(format!(
                    "Z.AI reader failed ({}): {}",
                    response.status,
                    error_body(&response)
                ))
            })?;
        let item = &data["reader_result"];
        if !is_container(item) {
            return Err(WebError::provider(
                "Z.AI reader returned no reader_result payload.",
            ));
        }
        let title = non_blank_string(&item["title"]);
        let final_url = non_blank_string(&item["url"]).unwrap_or_else(|| r.url.clone());
        let mut metadata = map(&item["metadata"]);
        if let Some(description) = non_blank_string(&item["description"]) {
            insert_if_null(&mut metadata, "description", description.into());
        }
        insert_if_null(&mut metadata, "title", json!(title));
        insert_if_null(&mut metadata, "canonical_url", json!(final_url));
        let content = string_field(item, "content", "");
        let page = MarkdownPageExtractor.extract(trim(&content), title.as_deref(), &metadata);
        Ok(WebFetchResponse {
            provider: self.config.id.clone(),
            url: r.url.clone(),
            final_url: Some(final_url),
            status_code: Some(response.status),
            content_type: Some("text/markdown".to_owned()),
            format: format.to_owned(),
            title: page.title,
            metadata: page.metadata,
            outline: page.outline,
            sections: page.sections,
            content: page.full_content,
            extraction_method: Some("zai_reader".to_owned()),
            meta: map(
                &json!({"transport": "rest", "model": non_blank_string(&data["model"]),
                "request_id": non_blank_string(&data["request_id"])}),
            ),
            ..WebFetchResponse::default()
        })
    }
}

/// Most reader APIs return a single unstructured body and a display limit.
fn base_response(id: &str, r: &WebFetchRequest, content: &str) -> WebFetchResponse {
    let mut result = WebFetchResponse {
        provider: id.to_owned(),
        url: r.url.clone(),
        final_url: Some(r.url.clone()),
        status_code: Some(200),
        format: r.format.clone(),
        content: limit(content, r.output_limit_chars),
        ..WebFetchResponse::default()
    };
    result
        .sections
        .insert("full".to_owned(), content.to_owned());
    result
}

/// PHP's null-coalescing assignment preserves non-null existing metadata.
fn insert_if_null(target: &mut crate::JsonMap, key: &str, value: Value) {
    if target.get(key).is_none_or(Value::is_null) {
        target.insert(key.to_owned(), value);
    }
}

/// Use the supplied default for a missing or null field.
fn item_or(value: &Value, fallback: Value) -> Value {
    if value.is_null() {
        fallback
    } else {
        value.clone()
    }
}
