//! Direct page navigation with policy checks on every redirect and bounded decoding.

use std::{
    io::{self, Read},
    time::Duration,
};

use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use serde_json::{Value, json};

use super::{Provider, map};
use crate::{
    WebError, WebFetchRequest, WebFetchResponse,
    error::is_permanent_status,
    extraction::HtmlPageExtractor,
    php_compat::{trim, utf8::utf8_to_utf8},
    transport::HttpRequest,
};

impl Provider<'_> {
    /// Follow up to five redirects, checking the workspace policy before
    /// each hop. SafeClient enforces network policy at the actual connection.
    pub(super) async fn direct_fetch(
        &self,
        request: &WebFetchRequest,
    ) -> Result<WebFetchResponse, WebError> {
        let options = &self.direct_options;
        let timeout = request
            .timeout_seconds
            .unwrap_or(options.timeout_seconds)
            .clamp(1, 120);
        tokio::time::timeout(
            Duration::from_secs(timeout as u64),
            self.navigate(request, timeout),
        )
        .await
        .map_err(|_| WebError::provider("Direct fetch timed out."))?
    }

    /// Keep target checking and redirect dispatch together so intermediate hosts cannot bypass policy.
    async fn navigate(
        &self,
        request: &WebFetchRequest,
        timeout: i64,
    ) -> Result<WebFetchResponse, WebError> {
        let options = &self.direct_options;
        let headers = [
            ("User-Agent", options.user_agent.as_str()),
            (
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.7",
            ),
            ("Accept-Language", "en-US,en;q=0.9"),
            ("Accept-Encoding", "gzip, deflate"),
            ("Cache-Control", "no-cache"),
            ("Pragma", "no-cache"),
            ("Upgrade-Insecure-Requests", "1"),
        ];
        let mut final_url = request.url.clone();
        let limit = options.max_bytes.max(1);
        for hop in 0..=5 {
            let url = crate::safety::page_url(&final_url)?;
            self.policy.check(url.as_str())?;
            let mut http = HttpRequest::get(final_url.clone(), timeout, limit);
            for (name, value) in headers {
                http.header(name, value);
            }
            let response = self.direct_egress.send(http).await?;
            let location = response.header("location");
            if matches!(response.status, 301 | 302 | 303 | 307 | 308) && !location.is_empty() {
                if hop == 5 {
                    return Err(WebError::provider(
                        "Direct fetch exceeded the redirect limit.",
                    ));
                }
                final_url = url
                    .join(location)
                    .map_err(|_| WebError::permanent("Invalid redirect URL."))?
                    .into();
                continue;
            }

            let bytes = decode_body(&response.body, response.header("content-encoding"), limit)?;
            if !response.successful() {
                // A URL may contain a signed query. Keep it out of errors and usage records.
                let mut target = url;
                target.set_query(None);
                target.set_fragment(None);
                let message = format!("Direct fetch failed ({}) for {target}.", response.status);
                return Err(if is_permanent_status(response.status) {
                    WebError::permanent(message)
                } else {
                    WebError::provider(message)
                });
            }
            let media = response
                .header("content-type")
                .split(';')
                .next()
                .map(trim)
                .unwrap_or_default();
            let media = if media.is_empty() {
                "text/plain".to_owned()
            } else {
                media.to_ascii_lowercase()
            };
            let text = utf8_to_utf8(&bytes);
            let mut result = WebFetchResponse {
                provider: self.config.id.clone(),
                url: request.url.clone(),
                final_url: Some(final_url),
                status_code: Some(response.status),
                content_type: Some(media.clone()),
                format: request.format.clone(),
                meta: map(&json!({"bytes": bytes.len(), "headers": headers.into_iter()
                    .map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())))
                    .collect::<crate::JsonMap>()})),
                ..WebFetchResponse::default()
            };
            if media.contains("html") {
                let page = HtmlPageExtractor::default()
                    .extract(&text, result.final_url.as_deref().unwrap_or_default());
                result.content = page.full_content;
                result.title = page.title;
                result.metadata = page.metadata;
                result.sections = page.sections;
                result.outline = page.outline;
                result.raw_html = Some(text.into_owned());
                result.extraction_method = Some("html_dom".to_owned());
            } else if media.starts_with("text/") {
                result.format = "text".to_owned();
                result.content = trim(&text).to_owned();
                result
                    .sections
                    .insert("full".to_owned(), result.content.clone());
                result.extraction_method = Some("plain_text".to_owned());
            } else {
                return Err(WebError::provider(format!(
                    "Unsupported content type for direct fetch: {media}"
                )));
            }
            return Ok(result);
        }
        Err(WebError::provider(
            "Direct fetch exceeded the redirect limit.",
        ))
    }
}

/// Decode supported encodings with an independent expansion limit.
fn decode_body(body: &[u8], encoding: &str, limit: u64) -> Result<Vec<u8>, WebError> {
    let too_large = || WebError::provider("Fetched page exceeds the maximum allowed size.");
    if body.len() as u64 > limit {
        return Err(too_large());
    }
    let decoded = match trim(encoding).to_ascii_lowercase().as_str() {
        "gzip" | "x-gzip" => read_bounded(GzDecoder::new(body), limit),
        "deflate" => read_bounded(DeflateDecoder::new(body), limit)
            .or_else(|_| read_bounded(ZlibDecoder::new(body), limit)),
        _ => return Ok(body.to_vec()),
    }
    .map_err(|_| WebError::provider("Invalid compressed page body."))?;
    if decoded.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(decoded)
}

/// Read one byte beyond the limit to distinguish exact-size payloads.
fn read_bounded(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut buffer = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut buffer)?;
    Ok(buffer)
}
