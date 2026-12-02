//! Check the exact edit scripts against recorded PHP file comparisons.

use serde_json::Value;
use vfs_shell::{DiffOptions, LineDiff, parse, parse_options, reference};

#[test]
fn renders_php_line_diff_vectors() {
    let source = include_str!("../../../../tests/conformance/vfs-shell/diff.json");
    let vectors: Value = serde_json::from_str(source).expect("diff vectors");
    let (_, spec) = reference()
        .expect("reference")
        .resolve("diff")
        .expect("diff spec");
    let mut matched = 0;
    for case in vectors["cases"].as_array().expect("diff cases") {
        let name = case["name"].as_str().expect("case name");
        let command = case["command"].as_str().expect("command line");
        let groups = parse(command).expect("valid diff syntax");
        if groups.len() != 1 || groups[0].pipeline.len() != 1 {
            continue;
        }
        let segment = &groups[0].pipeline[0];
        let args = parse_options(
            "diff",
            spec,
            &segment.words[1..],
            &segment.literal[1..],
            &segment.glob[1..],
        )
        .expect("valid diff flags");
        let [left, right] = args.operands.as_slice() else {
            continue;
        };
        let left = format!("/files/{left}");
        let right = format!("/files/{right}");
        let read = |path: &str| {
            case["fixture_fs"][path]
                .as_str()
                .or_else(|| vectors["fixture_fs"][path].as_str())
        };
        let (Some(a), Some(b)) = (read(&left), read(&right)) else {
            continue;
        };
        let diff = LineDiff::new(
            a.as_bytes(),
            b.as_bytes(),
            DiffOptions {
                ignore_case: args.has("-i"),
                ignore_all_space: args.has("-w"),
                ignore_space_change: args.has("-b"),
                ignore_blank_lines: args.has("-B"),
            },
        )
        .expect("within trace budget");
        assert_eq!(
            u8::from(!diff.identical()),
            case["exit_code"].as_u64().expect("status") as u8,
            "{name}"
        );
        if args.has("-q") || args.has("-s") {
            continue;
        }
        let context = args
            .value("-U")
            .map(|value| value.parse::<usize>().expect("context count"));
        let output = if args.has("-u") || context.is_some() {
            diff.unified(
                &format!("a{left}"),
                &format!("b{right}"),
                context.unwrap_or(3),
            )
        } else {
            diff.normal()
        };
        assert_eq!(
            output,
            case["stdout"].as_str().expect("stdout").as_bytes(),
            "{name}"
        );
        matched += 1;
    }
    assert!(
        matched >= 15,
        "expected ordinary comparisons, covered {matched}"
    );
}

#[test]
fn handles_disjoint_large_inputs_in_linear_space() {
    // When no line can match, Myers must not allocate a quadratic trace.
    let old = "a\n".repeat(2_000);
    let new = "b\n".repeat(2_000);
    let diff = LineDiff::new(old.as_bytes(), new.as_bytes(), DiffOptions::default())
        .expect("disjoint inputs are cheap");
    assert!(diff.normal().starts_with(b"1,2000c1,2000\n"));
}
