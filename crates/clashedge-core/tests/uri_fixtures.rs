//! Contract tests for the shared URI-list parser.
//!
//! These fixtures are the cross-platform source of truth consumed by the
//! Windows golden test and (once migrated) by mobile shells. Keeping a copy of
//! the contract inside `clashedge-core` means the core can be validated on its own,
//! without compiling the Tauri shell.

use std::path::{Path, PathBuf};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("subscription")
}

#[test]
fn uri_list_fixtures_match_expected_output() {
    let dir = fixtures_dir();
    assert!(dir.is_dir(), "fixtures dir not found: {}", dir.display());

    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("txt"))
        .collect();
    entries.sort();

    let mut passed = 0usize;
    let mut failures = Vec::new();

    for input in &entries {
        let stem = input.file_stem().unwrap().to_string_lossy();
        let expected_path = dir.join(format!("{stem}.expected.json"));

        let body = std::fs::read_to_string(input)
            .unwrap_or_else(|e| panic!("read {}: {e}", input.display()))
            .trim_start_matches('\u{feff}')
            .to_string();
        assert!(
            clashedge_core::uri_list::looks_like_uri_list(&body),
            "{}: fixture is not recognized as a URI list",
            input.display()
        );

        let parsed = clashedge_core::uri_list::parse(&body);
        let actual: Vec<serde_json::Value> = parsed
            .proxies
            .iter()
            .map(|p| serde_json::to_value(p).unwrap())
            .collect();
        let expected: Vec<serde_json::Value> = serde_json::from_str(
            &std::fs::read_to_string(&expected_path)
                .unwrap_or_else(|e| panic!("read {}: {e}", expected_path.display())),
        )
        .unwrap_or_else(|e| panic!("parse {}: {e}", expected_path.display()));

        if actual != expected {
            failures.push(format!(
                "{}: mismatch\n  actual:   {}\n  expected: {}",
                input.display(),
                serde_json::to_string_pretty(&actual).unwrap(),
                serde_json::to_string_pretty(&expected).unwrap()
            ));
        } else {
            passed += 1;
        }
    }

    assert!(
        failures.is_empty(),
        "URI-list fixtures FAILED ({passed} passed, {} failed):\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(passed > 0, "no URI-list fixtures were tested");
}
