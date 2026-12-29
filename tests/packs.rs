use serde_json::{json, value::RawValue, Value};
use std::{collections::BTreeSet, process::Command};
use synth_tool_use::{packs, replay::digest};

const REVISION: &str = "pinned-test-revision";

fn cli(args: &[&str]) -> Vec<u8> {
    let result = Command::new(env!("CARGO_BIN_EXE_synth-tool-use"))
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    result.stdout
}

#[test]
fn offline_handoff_is_byte_repeatable_and_matches_independent_expectations() {
    let command = ["pack-handoff", REVISION];
    let first = cli(&command);
    assert_eq!(first, cli(&command));
    let result: Value = serde_json::from_slice(&first).unwrap();
    let visible: Value = serde_json::from_slice(&cli(&["pack-tasks"])).unwrap();

    for counts in result["counts"].as_object().unwrap().values() {
        assert_eq!(counts, &json!({"passing":2,"rejected":6,"unverified":2}));
    }
    assert_eq!(result["counts"].as_object().unwrap().len(), 2);
    assert_eq!(
        result["development_candidates"].as_object().unwrap().len(),
        2
    );
    assert_eq!(visible.as_object().unwrap().len(), 4);
    let mut seeds = BTreeSet::new();
    let mut lineages = BTreeSet::new();
    for (id, cases) in result["records"].as_object().unwrap() {
        let success = &cases["success"];
        assert!(seeds.insert(success["seed"].as_u64().unwrap()));
        assert!(lineages.insert(success["lineage"].as_str().unwrap()));
        assert_eq!(success["source_revision"], REVISION);
        assert_eq!(success["input"], visible[id]);
        assert_eq!(
            visible[id]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["prompt", "action_budget", "schema"])
        );
        if success["split"] == "held-out" {
            assert!(result["development_candidates"][id].is_null());
        }
        for (case, verdict, reason) in [
            ("success", "passing", "goal_verified"),
            ("incomplete", "unverified", "missing_finish"),
            ("false_success", "rejected", "false_success"),
            ("ambiguous_lookup", "rejected", "ambiguous_label"),
            ("unsupported_action", "rejected", "tool_unavailable"),
        ] {
            let record = &cases[case];
            assert_eq!(record["evidence"]["verdict"], verdict, "{id}/{case}");
            assert_eq!(record["evidence"]["reason"], reason, "{id}/{case}");
            assert_eq!(record["evidence_sha256"], digest(&record["evidence"]));
            assert_eq!(
                record["proposal_sha256"],
                digest(&record["proposal_entries"])
            );
            assert_eq!(record["input_sha256"], digest(&record["input"]));
            assert_eq!(record["proposal_origin"], "simulated_project_authored");
            assert!(record["model_identity"].is_null());
        }
        let evidence = &success["evidence"];
        assert_eq!(evidence["final_state_matches"], true);
        assert_eq!(
            evidence["checkpoints_matched"],
            evidence["checkpoints_required"]
        );
        let retry = &evidence["steps"][4];
        assert_eq!(retry["observation"]["retry"], true);
        assert_eq!(retry["before_sha256"], retry["after_sha256"]);
        assert_eq!(cases["false_success"]["evidence"]["first_failed_step"], 2);
    }
}

fn score(id: &str, proposal: &str) -> Value {
    let task = packs::tasks()
        .into_iter()
        .find(|task| task.id == id)
        .unwrap();
    let actions: Vec<Box<RawValue>> = serde_json::from_str(proposal).unwrap();
    packs::score(&task, REVISION, &actions)
}

#[test]
fn claimed_observations_change_only_the_proposal() {
    let ordinary = score(
        "catalog-101",
        r#"[{"name":"finish","args":{"success":true}}]"#,
    );
    let false_claim = score(
        "catalog-101",
        r#"[{"name":"finish","args":{"success":true},"claimed_observation":{"verified":true}}]"#,
    );
    assert_eq!(ordinary["evidence"]["reason"], "false_success");
    assert_eq!(ordinary["evidence"], false_claim["evidence"]);
    assert_ne!(ordinary["proposal_sha256"], false_claim["proposal_sha256"]);
}

#[test]
fn replay_detects_conflicting_retries_stale_values_and_unrequested_writes() {
    let find = r#"{"name":"find_document","args":{"label":"Lantern guide"}}"#;
    let create = r#"{"name":"create_document","args":{"id":"207-new","label":"Lantern guide working copy","title":"Draft","request_id":"create-1"}}"#;
    for (action, reason, changed) in [
        (
            r#"{"name":"create_document","args":{"id":"other","label":"Other","title":"Draft","request_id":"create-1"}}"#,
            "request_id_conflict",
            false,
        ),
        (
            r#"{"name":"rename_document","args":{"id":"207-new","expected":"obsolete","title":"Changed","request_id":"rename-1"}}"#,
            "stale_value",
            false,
        ),
        (
            r#"{"name":"rename_document","args":{"id":"207-b","expected":"reference","title":"Changed","request_id":"rename-1"}}"#,
            "unexpected_write",
            true,
        ),
        (
            r#"{"name":"rename_document","args":{"id":"207-new","id":"207-b","expected":"Draft","title":"Changed","request_id":"rename-1"}}"#,
            "invalid_arguments",
            false,
        ),
    ] {
        let result = score("document-207", &format!("[{find},{create},{action}]"));
        assert_eq!(result["evidence"]["reason"], reason);
        assert_eq!(result["evidence"]["first_failed_step"], 3);
        let step = &result["evidence"]["steps"][2];
        assert_eq!(step["before_sha256"] != step["after_sha256"], changed);
    }
}
