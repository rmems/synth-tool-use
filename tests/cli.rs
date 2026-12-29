use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};
use synth_tool_use::replay::digest;

fn score(proposal: &str) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_synth-tool-use"))
        .args(["score", "cli-test"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(proposal.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn deep_unreached_entry_keeps_the_first_failure_and_raw_text() {
    let first = r#"{"name":"unknown","args":{}}"#;
    let deep = format!("{}0{}", "[".repeat(150), "]".repeat(150));
    let result = score(&format!("[{first},{deep}]"));
    let evidence = &result["evidence"];
    assert_eq!(
        (&evidence["reason"], &evidence["first_failed_step"]),
        (&json!("tool_unavailable"), &json!(1))
    );
    assert_eq!(result["raw_proposal_entries"], json!([first, deep]));
    assert_eq!(result["proposal"][1], json!(deep));
}

#[test]
fn duplicate_envelope_has_distinct_raw_digest_and_no_decoded_call() {
    let duplicate = r#"{"name":"finish","name":"list_inventory","args":{}}"#;
    let unique = r#"{"name":"list_inventory","args":{}}"#;
    let ambiguous = score(&format!("[{duplicate}]"));
    let ordinary = score(&format!("[{unique}]"));
    assert_eq!(ambiguous["raw_proposal_entries"], json!([duplicate]));
    assert_eq!(ambiguous["proposal_sha256"], ordinary["proposal_sha256"]);
    assert_eq!(
        ambiguous["raw_proposal_entries_sha256"],
        digest(&[duplicate])
    );
    assert_ne!(
        ambiguous["raw_proposal_entries_sha256"],
        ordinary["raw_proposal_entries_sha256"]
    );
    let evidence = &ambiguous["evidence"];
    assert_eq!(evidence["reason"], "invalid_action");
    assert!(evidence["steps"][0]["tool_call"].is_null());
}

#[test]
fn numeric_fields_require_numeric_tokens_and_consistent_cursor_bounds() {
    let first = r#"{"name":"list_inventory","args":{}}"#;
    let page_two = r#"{"name":"list_inventory","args":{"cursor":2}}"#;
    let fake_id = r#"{"name":"set_category","args":{"item_id":{"$serde_json::private::Number":"3"},"category":"stationery"}}"#;
    let result = score(&format!("[{first},{page_two},{fake_id}]"));
    assert_eq!(result["evidence"]["reason"], "invalid_arguments");
    for (cursor, reason) in [
        (
            r#"{"$serde_json::private::Number":"2"}"#,
            "invalid_arguments",
        ),
        ("4294967296", "invalid_cursor"),
        ("4294967296.0", "invalid_cursor"),
        ("4294967296e0", "invalid_cursor"),
    ] {
        let result = score(&format!(
            r#"[{first},{{"name":"list_inventory","args":{{"cursor":{cursor}}}}}]"#
        ));
        assert_eq!(result["evidence"]["reason"], reason, "cursor {cursor}");
    }
}
