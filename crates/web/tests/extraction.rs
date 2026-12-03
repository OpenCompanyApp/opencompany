//! Shared extraction vectors from the PHP application.

use serde_json::{Value, json};
use web::extraction::{HtmlPageExtractor, MarkdownPageExtractor};

#[test]
fn recorded_pages() {
    let suite: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/web/extraction.json"
    ))
    .unwrap();
    let mut failures = Vec::new();
    for case in suite["cases"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let actual = match case["kind"].as_str().unwrap() {
            "html" => {
                json!(HtmlPageExtractor::default().extract(input, case["url"].as_str().unwrap()))
            }
            "markdown" => json!(MarkdownPageExtractor.extract(
                input,
                case["title"].as_str(),
                &case["metadata"].as_object().cloned().unwrap_or_default()
            )),
            "plain_text" => json!({"text": MarkdownPageExtractor.markdown_to_plain_text(input)}),
            other => panic!("unknown extraction kind {other}"),
        };
        let normalize_empty = |mut value: Value| {
            if let Some(metadata) = value.get_mut("metadata")
                && *metadata == json!([])
            {
                *metadata = json!({});
            }
            value
        };
        let mut expected = normalize_empty(case["output"].clone());
        if case["name"] == "tables" {
            // The HTML5 parser reparents a table inside a paragraph, following browser behavior.
            let rendered =
                "Comparisons  NameValue Alpha1 Beta2 Total3\nInline table in p\n\nDiv table";
            expected["sections"]["full"] = json!(rendered);
            expected["full_content"] = json!(rendered);
        }
        if actual != expected {
            failures.push(format!("{}: {actual}", case["name"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
