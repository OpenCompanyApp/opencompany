//! Check cumulative stdout limits using output-cap cases from PHP.

use serde_json::Value;
use vfs_shell::{DisplayBudget, parse, shell_printf};

#[test]
fn matches_php_output_capping_and_utf8_boundaries() {
    let source = include_str!("../../../../tests/conformance/vfs-shell/limits-paging.json");
    let vectors: Value = serde_json::from_str(source).expect("limit vectors");
    let mut matched = 0;
    for case in vectors["cases"].as_array().expect("limit cases") {
        let Some(cap) = case["budget"]["maxOutputBytes"].as_i64() else {
            continue;
        };
        let mut output = DisplayBudget::new(Some(cap), 100_000, 100_000);
        for group in parse(case["command"].as_str().expect("command")).expect("valid shell syntax")
        {
            let [command] = group.pipeline.as_slice() else {
                panic!("expected direct display");
            };
            assert_eq!(command.words[0], "printf");
            output.append(&shell_printf(&command.words[1..]).expect("formatted output"));
        }
        let (stdout, truncated) = output.finish();
        assert_eq!(
            truncated,
            case["output_truncated"].as_bool().expect("truncation flag")
        );
        assert_eq!(stdout, case["stdout"].as_str().expect("stdout").as_bytes());
        matched += 1;
    }
    assert_eq!(matched, 2);
}
