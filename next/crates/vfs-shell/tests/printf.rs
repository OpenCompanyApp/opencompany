//! Compare command-local printf output and limits against the PHP executor.

use serde_json::Value;
use vfs_shell::{parse, shell_printf};

#[test]
fn formats_php_vectors() {
    let source = include_str!("../../../../tests/conformance/vfs-shell/printf.json");
    let vectors: Value = serde_json::from_str(source).expect("printf vectors");
    for case in vectors["cases"].as_array().expect("printf cases") {
        let name = case["name"].as_str().expect("case name");
        let command = case["command"].as_str().expect("command line");
        let groups = parse(command).expect("valid printf command syntax");
        let argv = &groups[0].pipeline[0].words[1..];
        let result = shell_printf(argv);
        // Pipelines test the formatter's raw output separately from execution.
        if groups[0].pipeline.len() > 1 {
            let raw = result.expect("piped printf bytes");
            match name {
                "escape bytes piped" => assert_eq!(raw, [0, 255], "{name}"),
                "quote literal tabs" => assert_eq!(raw, b"a\tb\n", "{name}"),
                _ => panic!("missing piped printf assertion for {name}"),
            }
            continue;
        }
        match result {
            Ok(raw) => assert_eq!(
                raw,
                case["stdout"].as_str().expect("stdout").as_bytes(),
                "{name}"
            ),
            Err(error) => assert_eq!(
                serde_json::to_value(error).expect("serializable error"),
                case["error"],
                "{name}"
            ),
        }
    }
}
