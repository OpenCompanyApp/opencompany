//! Preserve the PHP lexer's quote masks, source spans, and diagnosed failures.

use serde_json::Value;
use vfs_shell::{classify_effect, parse};

#[test]
fn parses_php_shell_vectors() {
    let source = include_str!("../../../../tests/conformance/vfs-shell/shell.json");
    let vectors: Value = serde_json::from_str(source).expect("valid shell vectors");
    let cases = vectors["cases"].as_array().expect("shell cases");
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let command = case["command"].as_str().expect("command line");
        assert_eq!(
            serde_json::to_value(classify_effect(command)).expect("effect JSON"),
            case["effect"],
            "{name}, effect"
        );
        let (actual, expected) = match parse(command) {
            Ok(groups) => (serde_json::to_value(groups), &case["syntax"]),
            Err(error) => (serde_json::to_value(error), &case["syntax_error"]),
        };
        assert_eq!(
            &actual.expect("syntax result is serializable"),
            expected,
            "{name}"
        );
    }
}
