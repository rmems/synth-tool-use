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
    assert_eq!(
        (
            evidence.verdict,
            evidence.action_budget,
            evidence.first_failed_step
        ),
        ("passing", 5, None)
    );
    assert!(evidence.terminal_predicate.satisfied());
    let [first, second, update, finish] = evidence.steps.as_slice() else {
        panic!("expected four steps");
    };
    assert_discovery(first, second, &input["schema"]);
    assert_eq!(
        update.observation["result"],
        json!({"item":{"id":3,"name":"erasers","quantity":7,"category":"stationery"},
               "restarted_from_snapshot":true})
    );
    assert!(finish.observation["next_schema"].is_null());
    assert_eq!(
        [
            &first.before_sha256,
            &finish.after_sha256,
            &first.after_sha256
        ],
        [
            &evidence.before_sha256,
            &evidence.after_sha256,
            &second.before_sha256
        ]
    );
    assert_ne!(update.before_sha256, update.after_sha256);
}

fn assert_discovery(
    first: &synth_tool_use::replay::Step,
    second: &synth_tool_use::replay::Step,
    initial_schema: &Value,
) {
    assert_eq!(
        first.observation["result"],
        json!({"items":[{"id":1,"name":"pencils","quantity":10},
                        {"id":2,"name":"notebooks","quantity":5}],
               "next_cursor":2,"schema_changed":false})
    );
    assert_eq!(first.observation["next_schema"], *initial_schema);
    assert_eq!(
        second.observation["result"]["items"],
        json!([{"id":3,"name":"erasers","quantity":7}])
    );
    assert_eq!(
        tool_names(&second.observation["next_schema"]),
        ["list_inventory", "finish", "set_category"]
    );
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
        assert_eq!(
            (
                result.verdict,
                result.reason,
                result.first_failed_step,
                result.steps.len()
            ),
            ("rejected", reason, Some(step), step),
            "{name}"
        );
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

#[test]
fn scores_malformed_actions_only_when_reached() {
    use synth_tool_use::replay::replay_proposal;

    let task = Task::default();
    let malformed = json!({"name":"list_inventory"});
    let premature = json!({"name":"set_category","args":{"item_id":3,"category":"stationery"}});
    let result = replay_proposal(&task, &[premature, malformed.clone()]);
    assert_eq!(result.reason, "tool_unavailable");
    assert_eq!(result.first_failed_step, Some(1));
    assert_eq!(result.steps.len(), 1);

    let list = json!({"name":"list_inventory","args":{}});
    let result = replay_proposal(&task, &[list.clone(), malformed.clone()]);
    assert_eq!(
        (result.verdict, result.reason, result.first_failed_step),
        ("rejected", "invalid_action", Some(2))
    );
    assert_eq!(result.steps[1].before_sha256, result.steps[1].after_sha256);

    let budgeted = Task {
        action_budget: 1,
        ..Task::default()
    };
    let result = replay_proposal(&budgeted, &[list, malformed.clone()]);
    assert_eq!(result.reason, "action_budget_exceeded");
    assert_eq!(result.first_failed_step, Some(2));

    let mut complete = serde_json::to_value(fixture("success"))
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    complete.push(malformed);
    let result = replay_proposal(&task, &complete);
    assert_eq!(result.reason, "action_after_finish");
    assert_eq!(result.first_failed_step, Some(5));
}

#[test]
fn explicit_null_claim_is_preserved_but_has_no_effect() {
    let task = Task::default();
    let mut actions = fixture("success");
    let original = digest(&actions);
    let evidence = replay(&task, &actions);
    actions[0] = serde_json::from_value(json!({
        "name":"list_inventory","args":{}, "claimed_observation":null
    }))
    .unwrap();
    let round_trip = serde_json::to_value(&actions[0]).unwrap();
    assert_eq!(
        (
            actions[0].claimed_observation.as_ref(),
            round_trip.get("claimed_observation")
        ),
        (Some(&Value::Null), Some(&Value::Null))
    );
    assert_ne!(digest(&actions), original);
    assert_eq!(replay(&task, &actions), evidence);
}

#[test]
fn integer_arguments_accept_integral_decimals() {
    let task = Task::default();
    let mut actions = fixture("success");
    let expected = replay(&task, &actions);
    actions[1].args["cursor"] = json!(2.0);
    actions[2].args["item_id"] = json!(3.0);
    let actual = replay(&task, &actions);
    assert_eq!(actual.verdict, "passing");
    assert_eq!(actual.after_sha256, expected.after_sha256);
    assert_eq!(actual.steps[1].tool_call["args"]["cursor"], json!(2.0));

    actions[2].args["item_id"] = json!(3.5);
    assert_eq!(replay(&task, &actions).reason, "invalid_arguments");
    actions[2].args["item_id"] = json!(4294967296.0);
    assert_eq!(replay(&task, &actions).reason, "invalid_arguments");
    actions[1].args["cursor"] = json!(2.5);
    assert_eq!(replay(&task, &actions).first_failed_step, Some(2));
}

#[test]
fn digest_sorts_nested_keys_and_preserves_array_order() {
    let unsorted: Value = serde_json::from_str(r#"{"z":[{"b":2,"a":1},0],"a":null}"#).unwrap();
    let sorted: Value = serde_json::from_str(r#"{"a":null,"z":[{"a":1,"b":2},0]}"#).unwrap();
    let reordered = json!({"a":null,"z":[0,{"a":1,"b":2}]});
    assert_eq!(digest(&unsorted), digest(&sorted));
    assert_ne!(digest(&unsorted), digest(&reordered));
}

#[test]
fn explicit_incomplete_finish_rejects_even_after_goal_is_satisfied() {
    let mut actions = fixture("success");
    actions[3].args["success"] = json!(false);
    let result = replay(&Task::default(), &actions);
    assert!(result.terminal_predicate.satisfied());
    assert_eq!(
        (result.verdict, result.reason, result.first_failed_step),
        ("rejected", "reported_incomplete", Some(4))
    );
}

#[test]
fn raw_json_rejects_ambiguous_and_positional_actions() {
    use serde_json::value::RawValue;
    use synth_tool_use::replay::{replay_json, replay_proposal};

    let task = Task::default();
    for proposal in [
        r#"[{"name":"finish","name":"list_inventory","args":{}}]"#,
        r#"[["list_inventory",{}]]"#,
    ] {
        let raw: Vec<Box<RawValue>> = serde_json::from_str(proposal).unwrap();
        let result = replay_json(&task, &raw);
        assert_eq!(
            (result.reason, result.first_failed_step),
            ("invalid_action", Some(1))
        );
        assert_eq!(result.before_sha256, result.after_sha256);
    }
    let positional = replay_proposal(&task, &[json!(["list_inventory", {}])]);
    assert_eq!(positional.reason, "invalid_action");
}

#[test]
fn raw_json_integer_arguments_are_checked_before_rounding() {
    use serde_json::value::RawValue;
    use synth_tool_use::replay::replay_json;

    let task = Task::default();
    for (literal, expected_reason) in [
        ("3.0", "verified_goal"),
        ("30e-1", "verified_goal"),
        ("3.00000000000000001", "invalid_arguments"),
        ("2.99999999999999999", "invalid_arguments"),
    ] {
        let proposal = format!(
            r#"[
                {{"name":"list_inventory","args":{{}}}},
                {{"name":"list_inventory","args":{{"cursor":2e0}}}},
                {{"name":"set_category","args":{{"item_id":{literal},"category":"stationery"}}}},
                {{"name":"finish","args":{{"success":true}}}}
            ]"#
        );
        let actions: Vec<Box<RawValue>> = serde_json::from_str(&proposal).unwrap();
        assert_eq!(
            replay_json(&task, &actions).reason,
            expected_reason,
            "{literal}"
        );
    }
}

#[test]
fn raw_argument_rejections_retain_original_token_types() {
    use serde_json::value::RawValue;
    use synth_tool_use::replay::replay_json;

    let first = r#"{"name":"list_inventory","args":{}}"#;
    let second = r#"{"name":"list_inventory","args":{"cursor":2}}"#;
    let prefix = [first, second];
    for (pages, name, args) in [
        (
            1,
            "list_inventory",
            r#"{"cursor":{"$serde_json::private::Number":"2"}}"#,
        ),
        (
            2,
            "set_category",
            r#"{"item_id":{"$serde_json::private::Number":"3"},"category":"stationery"}"#,
        ),
    ] {
        let entry = format!(r#"{{"name":"{name}","args":{args}}}"#);
        let mut proposal = prefix[..pages].to_vec();
        proposal.push(&entry);
        let raw: Vec<Box<RawValue>> =
            serde_json::from_str(&format!("[{}]", proposal.join(","))).unwrap();
        let result = replay_json(&Task::default(), &raw);
        assert_eq!(
            (result.reason, result.first_failed_step),
            ("invalid_arguments", Some(pages + 1))
        );
        let step = &result.steps[pages];
        assert_eq!(step.tool_call, json!({"name":name,"args_raw":args}));
        assert_eq!(step.before_sha256, step.after_sha256);
    }
}

#[test]
fn guarded_steps_skip_call_decoding_and_keep_rejection_precedence() {
    use synth_tool_use::replay::replay_proposal;

    let mut proposal = serde_json::to_value(fixture("success"))
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let skipped =
        json!({"name":"list_inventory","args":{},"claimed_observation":vec!["irrelevant"; 1024]});
    proposal.push(skipped);
    for (budget, reason) in [(4, "action_budget_exceeded"), (5, "action_after_finish")] {
        let task = Task {
            action_budget: budget,
            ..Task::default()
        };
        let result = replay_proposal(&task, &proposal);
        assert_eq!((result.reason, result.first_failed_step), (reason, Some(5)));
        assert_eq!(result.steps[4].tool_call, Value::Null);
        assert_eq!(result.steps[4].before_sha256, result.steps[4].after_sha256);
    }
}

#[test]
fn reached_raw_arguments_beyond_projection_limit_keep_the_receipt() {
    use serde_json::value::RawValue;
    use synth_tool_use::replay::replay_json;

    let args = format!("{}null{}", "[".repeat(150), "]".repeat(150));
    assert!(serde_json::from_str::<Value>(&args).is_err());
    let proposal = format!(r#"[{{"name":"fictional","args":{args}}}]"#);
    let raw: Vec<Box<RawValue>> = serde_json::from_str(&proposal).unwrap();

    let result = replay_json(&Task::default(), &raw);
    assert_eq!(
        (result.verdict, result.reason, result.first_failed_step),
        ("rejected", "invalid_arguments", Some(1))
    );
    assert_eq!(
        result.steps[0].tool_call,
        json!({"name":"fictional","args_raw":args})
    );
    assert_eq!(result.before_sha256, result.after_sha256);
}
