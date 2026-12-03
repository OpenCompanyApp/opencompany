//! Compare the stream editor across PHP address and substitution cases.

use serde_json::Value;
use vfs_shell::{SedProgram, parse, parse_options, reference, shell_printf};

#[test]
fn edits_php_stream_vectors() {
    let source = include_str!("../../../../tests/conformance/vfs-shell/sed.json");
    let vectors: Value = serde_json::from_str(source).expect("sed vectors");
    let (_, spec) = reference()
        .expect("reference")
        .resolve("sed")
        .expect("sed spec");
    let mut matched = 0;
    for case in vectors["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().expect("name");
        let command = case["command"].as_str().expect("command");
        let groups = parse(command).expect("test shell syntax");
        if groups.len() != 1 {
            continue;
        }
        let pipeline = &groups[0].pipeline;
        let segment = pipeline.last().expect("sed segment");
        let Ok(args) = parse_options(
            "sed",
            spec,
            &segment.words[1..],
            &segment.literal[1..],
            &segment.glob[1..],
        ) else {
            continue;
        };
        if args.has("-i") {
            continue;
        }
        let (scripts, operands) = if let Some(scripts) = args.values.get("-e") {
            (scripts.clone(), args.operands.as_slice())
        } else {
            let (&script, files) = args.operands.split_first().expect("script");
            (vec![script], files)
        };
        let input: Vec<_> = if pipeline.len() > 1 {
            vec![shell_printf(&pipeline[0].words[1..]).expect("piped printf")]
        } else {
            operands
                .iter()
                .map(|operand| {
                    vectors["fixture_fs"][format!("/files/{operand}")]
                        .as_str()
                        .expect("fixture file")
                        .as_bytes()
                        .to_vec()
                })
                .collect()
        };
        let result =
            SedProgram::parse(&scripts, args.has("-E") || args.has("-r")).and_then(|program| {
                let limit = 20 * 1024 * 1024;
                if args.has("-s") {
                    let mut out = Vec::new();
                    for bytes in &input {
                        out.extend(program.run(
                            bytes,
                            args.has("-n"),
                            usize::saturating_sub(limit, out.len()).max(1),
                        )?);
                    }
                    Ok(out)
                } else {
                    program.run(&input.concat(), args.has("-n"), limit)
                }
            });
        match result {
            Ok(bytes) => assert_eq!(
                bytes,
                case["stdout"].as_str().expect("stdout").as_bytes(),
                "{name}"
            ),
            Err(error) => assert_eq!(
                serde_json::to_value(error).expect("error"),
                case["error"],
                "{name}"
            ),
        }
        matched += 1;
    }
    assert!(matched >= 46, "covered {matched} sed cases");
}
