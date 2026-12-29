use serde_json::{json, Value};
use synth_tool_use::replay::{digest, model_input, replay, Action, Task};

fn fixture(name: &str) -> Vec<Action> {
    let proposals: Value =
        serde_json::from_str(include_str!("../fixtures/inventory-proposals.json")).unwrap();
    serde_json::from_value(proposals[name].clone()).unwrap()
}

fn tool_names(schema: &Value) -> Vec<&str> {
    schema["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

#[test]
fn success_replays_with_live_schema_and_snapshot_evidence() {
    let task = Task::default();
    let actions = fixture("success");
    let input = model_input(&task);
    assert_eq!(tool_names(&input["schema"]), ["list_inventory", "finish"]);

    let evidence = replay(&task, &actions);
    assert_eq!(evidence, replay(&task, &actions));
    assert_eq!(evidence.verdict, "passing");
    assert_eq!(evidence.action_budget, 5);
    assert_eq!(evidence.first_failed_step, None);
    assert!(evidence.terminal_predicate.satisfied());
    let [first, second, update, finish] = evidence.steps.as_slice() else {
        panic!("expected four steps");
    };
    assert_eq!(
        first.observation["result"],
        json!({"items":[{"id":1,"name":"pencils","quantity":10},
                        {"id":2,"name":"notebooks","quantity":5}],
               "next_cursor":2,"schema_changed":false})
    );
    assert_eq!(first.observation["next_schema"], input["schema"]);
    assert_eq!(
        second.observation["result"]["items"],
        json!([{"id":3,"name":"erasers","quantity":7}])
    );
    assert_eq!(
        tool_names(&second.observation["next_schema"]),
        ["list_inventory", "finish", "set_category"]
    );
    assert_eq!(
        update.observation["result"],
        json!({"item":{"id":3,"name":"erasers","quantity":7,"category":"stationery"},
               "restarted_from_snapshot":true})
    );
    assert!(finish.observation["next_schema"].is_null());
    assert_eq!(first.before_sha256, evidence.before_sha256);
    assert_eq!(finish.after_sha256, evidence.after_sha256);
    assert_eq!(first.after_sha256, second.before_sha256);
    assert_ne!(update.before_sha256, update.after_sha256);
}

#[test]
fn first_failure_reports_schema_neighbor_and_unverified_success() {
    let task = Task::default();
    for (name, reason, step) in [
        ("premature_update", "tool_unavailable", 1),
        ("changed_neighbor", "neighbor_changed", 4),
        ("unsupported_success", "success_without_verified_update", 3),
    ] {
        let result = replay(&task, &fixture(name));
        assert_eq!(result.verdict, "rejected", "{name}");
        assert_eq!(result.reason, reason);
        assert_eq!(result.first_failed_step, Some(step));
        assert_eq!(result.steps.len(), step);
        assert!(!result.terminal_predicate.satisfied());
    }
}

#[test]
fn claimed_observations_change_proposal_hash_only() {
    let task = Task::default();
    for name in ["success", "unsupported_success"] {
        let mut actions = fixture(name);
        let original_hash = digest(&actions);
        let original_evidence = replay(&task, &actions);
        for action in &mut actions {
            action.claimed_observation = Some(json!({"fabricated":true, "category":"stationery"}));
        }
        assert_ne!(digest(&actions), original_hash);
        assert_eq!(replay(&task, &actions), original_evidence);
    }
}

#[test]
fn enforces_protocol_budget_and_completion() {
    let task = Task::default();
    let mut actions = fixture("success");
    let incomplete = replay(&task, &actions[..3]);
    assert_eq!(incomplete.verdict, "unverified");
    assert_eq!(incomplete.reason, "missing_finish");
    assert!(incomplete.terminal_predicate.satisfied());

    let budgeted = Task {
        action_budget: 2,
        ..Task::default()
    };
    let result = replay(&budgeted, &actions);
    assert_eq!(result.reason, "action_budget_exceeded");
    assert_eq!(result.first_failed_step, Some(3));
    assert_eq!(result.steps[2].before_sha256, result.steps[2].after_sha256);

    actions.push(fixture("success").remove(0));
    assert_eq!(replay(&task, &actions).reason, "action_after_finish");
    actions[0].args = json!({"cursor":2});
    assert_eq!(replay(&task, &actions).reason, "invalid_cursor");
    actions[0].args = json!({"offset":0});
    assert_eq!(replay(&task, &actions).reason, "invalid_arguments");
}
