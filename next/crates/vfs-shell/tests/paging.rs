//! Check bound cursor payloads without using an application encryption key.

use serde_json::Value;
use vfs_shell::{CursorBinding, CursorPayload, normalize_path};

#[test]
fn accepts_the_decoded_php_cursor_shape() {
    // Decryption happens in the application. This layer checks every binding
    // and rejects stale versions or changed paths even for decoded payloads.
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/vfs-shell/limits-paging.json"
    ))
    .expect("paging vectors");
    let mut matched = 0;
    for case in vectors["cases"].as_array().expect("paging cases") {
        let value = &case["next_cursor"];
        if !value.is_object() {
            continue;
        }
        let payload = CursorPayload::decode(value.clone()).expect("valid decoded payload");
        let text = |key| value[key].as_str().expect("cursor key");
        let binding = CursorBinding {
            path: text("path"),
            adapter: text("adapter"),
            scope: text("scope"),
        };
        assert_eq!(
            payload.bind(&binding).expect("same cursor binding").1,
            value["seen"].as_u64().expect("seen")
        );
        let wrong_path = CursorBinding {
            path: "/elsewhere",
            ..binding
        };
        assert_eq!(
            payload.bind(&wrong_path).expect_err("wrong path").context["field"],
            "cursor"
        );
        matched += 1;
    }
    assert!(matched >= 5, "paging payloads covered {matched}");
}

#[test]
fn normalizes_virtual_paths_independently_of_the_host() {
    assert_eq!(normalize_path("../files////sub", "/files"), "/files/sub");
    assert_eq!(normalize_path("/a/../../b", "/elsewhere"), "/b");
    assert_eq!(
        normalize_path(r"C:\an\operand", "/files"),
        r"/files/C:\an\operand"
    );
    assert_eq!(normalize_path("   ", "/files"), "/files");
}
