//! Exercise option parsing independently of filesystem reads and writes.

use serde_json::json;
use vfs_shell::{parse, parse_options, reference};

#[test]
fn uses_reference_to_parse_options_and_literal_masks() {
    // A quoted word and everything after -- must survive as operands.
    let groups = parse(r#"grep --ignore-case -n -m2 --regexp=hello "-v" -- '*.txt' -H"#)
        .expect("valid shell syntax");
    let command = &groups[0].pipeline[0];
    let (canonical, spec) = reference()
        .expect("valid reference")
        .resolve("grep")
        .expect("grep");
    let parsed = parse_options(
        canonical,
        spec,
        &command.words[1..],
        &command.literal[1..],
        &command.glob[1..],
    )
    .expect("supported options");
    assert!(parsed.has("-i") && parsed.has("-n"));
    assert_eq!(parsed.value("-m"), Some("2"));
    assert_eq!(parsed.value("-e"), Some("hello"));
    assert_eq!(parsed.operands, ["-v", "*.txt", "-H"]);
    assert_eq!(parsed.operand_literal, [true, true, false]);
    assert_eq!(parsed.operand_glob, [false, false, false]);
}

#[test]
fn errors_cite_canonical_command_and_supported_options() {
    let (canonical, spec) = reference()
        .expect("valid reference")
        .resolve("ll")
        .expect("ls alias");
    let error =
        parse_options(canonical, spec, &["-lz".to_owned()], &[], &[]).expect_err("unknown flag");
    assert_eq!(error.code, "unsupported");
    assert_eq!(error.context["flag"], "-z");
    assert_eq!(error.context["command"], "ls");
    assert_eq!(
        error.context["supported_flags"],
        json!(spec.supported_flags())
    );
}
