use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

const FIXTURE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/unreal-project/Content/Fixture/Authoring/DT_Scalars.uasset"
);
const COMMAND_FORMATS: [(&str, &str); 3] = [
    ("inspect", "json"),
    ("inspect", "text"),
    ("authoring", "json"),
];

fn run_uasset(command: &str, format: &str, input: &Path, limit: usize) -> Output {
    let mut process = Command::new(env!("CARGO_BIN_EXE_uasset"));
    process.arg(command).arg(input).args([
        "--format",
        format,
        "--max-input-bytes",
        &limit.to_string(),
    ]);
    if input == Path::new("-") {
        let mut child = process
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&fs::read(FIXTURE_PATH).unwrap())
            .unwrap();
        child.wait_with_output().unwrap()
    } else {
        process.output().unwrap()
    }
}

#[test]
fn accepts_file_and_stdin_at_the_exact_limit() {
    let limit = fs::read(FIXTURE_PATH).unwrap().len();
    for (command, format) in COMMAND_FORMATS {
        for input in [Path::new(FIXTURE_PATH), Path::new("-")] {
            let output = run_uasset(command, format, input, limit);
            assert!(
                output.status.success(),
                "{command} {format} {input:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!output.stdout.is_empty());
            assert!(output.stderr.is_empty());
        }
    }
}

#[test]
fn reports_resource_limit_for_oversized_files_and_stdin() {
    let limit = fs::read(FIXTURE_PATH).unwrap().len() - 1;
    let message = format!("input exceeds the {limit}-byte limit");
    for (command, format) in COMMAND_FORMATS {
        for input in [Path::new(FIXTURE_PATH), Path::new("-")] {
            let output = run_uasset(command, format, input, limit);
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(
                output.status.code(),
                Some(7),
                "{command} {input:?}: {stderr}"
            );
            assert!(output.stdout.is_empty());
            if format == "json" {
                let error: Value = serde_json::from_str(&stderr).unwrap();
                let schema_version = if command == "inspect" { 8 } else { 7 };
                assert_eq!(
                    error,
                    json!({
                        "schema_version": schema_version,
                        "status": "error",
                        "path": input.to_str().unwrap(),
                        "kind": "resource_limit",
                        "message": message,
                        "field": null,
                        "offset": null
                    })
                );
            } else {
                assert_eq!(
                    stderr,
                    format!(
                        "uasset: resource_limit error for {}: {message}\n",
                        input.display()
                    )
                );
            }
        }
    }
}

#[test]
fn help_documents_the_limit_and_invalid_overrides_report_usage() {
    let help = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .arg("help")
        .output()
        .unwrap();
    assert!(help.status.success());
    let stdout = String::from_utf8(help.stdout).unwrap();
    assert!(stdout.contains("--max-input-bytes <bytes>"));
    assert!(stdout.contains("268435456 bytes (256 MiB) by default"));

    let invalid = Command::new(env!("CARGO_BIN_EXE_uasset"))
        .args(["inspect", "-", "--max-input-bytes", "0"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(64));
    assert!(invalid.stdout.is_empty());
    let stderr = String::from_utf8(invalid.stderr).unwrap();
    assert!(stderr.contains("--max-input-bytes requires an integer"));
    assert!(stderr.contains("Run 'uasset help' for command options."));
}
