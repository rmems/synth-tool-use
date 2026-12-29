//! Replay proposed tool calls against the fixed inventory task.

use crate::Simulator;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fmt::Write;

const PAGE_SIZE: usize = 2;
const CATEGORY_REVISION: u8 = 2;
const STATIONERY: &str = "stationery";

#[derive(Serialize, Deserialize)]
pub struct Task {
    pub fixture_id: String,
    pub family: String,
    pub split: String,
    pub seed: u32,
    pub action_budget: usize,
    pub prompt: String,
    pub rights_reference: String,
}

impl Default for Task {
    fn default() -> Self {
        serde_json::from_str(include_str!("../fixtures/inventory-task.json"))
            .expect("valid inventory fixture")
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    pub args: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_observation: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    cursor: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryArgs {
    item_id: u32,
    category: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishArgs {
    success: bool,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Goal {
    pub target_matches: bool,
    pub neighbors_preserved: bool,
    pub discovered_second_page: bool,
    pub restarted: bool,
}

impl Goal {
    pub fn satisfied(&self) -> bool {
        self.target_matches
            && self.neighbors_preserved
            && self.discovered_second_page
            && self.restarted
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Step {
    pub n: usize,
    pub tool_call: Value,
    pub observation: Value,
    pub before_sha256: String,
    pub after_sha256: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Evidence {
    pub verdict: &'static str,
    pub reason: &'static str,
    pub first_failed_step: Option<usize>,
    pub action_budget: usize,
    pub before_sha256: String,
    pub after_sha256: String,
    pub terminal_predicate: Goal,
    pub steps: Vec<Step>,
}

#[derive(Serialize)]
struct World {
    simulator: Simulator,
    expected_cursor: Option<usize>,
    discovered_second_page: bool,
    restarted: bool,
    finished: bool,
}

fn tool(name: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "input_schema": {
            "type": "object", "properties": properties, "required": required,
            "additionalProperties": false
        }
    })
}

fn schema(revision: u8) -> Value {
    let mut tools = vec![
        tool("list_inventory", json!({"cursor":{"enum":[0,2,null]}}), &[]),
        tool(
            "finish",
            json!({"success":{"type":"boolean"}}),
            &["success"],
        ),
    ];
    if revision == CATEGORY_REVISION {
        tools.push(tool(
            "set_category",
            json!({"item_id":{"type":"integer","minimum":1,"maximum":3},
                   "category":{"type":"string","const":STATIONERY}}),
            &["item_id", "category"],
        ));
    }
    json!({"revision": revision, "tools": tools})
}

pub fn model_input(task: &Task) -> Value {
    json!({"prompt":task.prompt, "action_budget":task.action_budget, "schema":schema(1)})
}

impl World {
    fn new(initial: Simulator) -> Self {
        Self {
            simulator: initial,
            expected_cursor: Some(0),
            discovered_second_page: false,
            restarted: false,
            finished: false,
        }
    }

    fn apply(&mut self, action: &Action) -> Result<Value, &'static str> {
        match action.name.as_str() {
            "list_inventory" => {
                let args: ListArgs = parse_args(action)?;
                let offset = args.cursor.unwrap_or(0);
                // A fresh listing can always start at page one.
                if offset != 0 && self.expected_cursor != Some(offset) {
                    return Err("invalid_cursor");
                }
                let (items, next_cursor) = self.simulator.page(offset, PAGE_SIZE);
                let mut rows = json!(items);
                if self.simulator.revision == 1 {
                    for item in rows.as_array_mut().expect("page array") {
                        item.as_object_mut()
                            .expect("item object")
                            .remove("category");
                    }
                }
                self.expected_cursor = next_cursor;
                let upgraded = offset == PAGE_SIZE && self.simulator.revision == 1;
                if upgraded {
                    self.discovered_second_page = true;
                    self.simulator.revision = CATEGORY_REVISION;
                }
                Ok(json!({"items":rows, "next_cursor":next_cursor, "schema_changed":upgraded}))
            }
            "set_category" if self.simulator.revision == CATEGORY_REVISION => {
                let args: CategoryArgs = parse_args(action)?;
                if args.category != STATIONERY {
                    return Err("invalid_arguments");
                }
                if !self.simulator.revise(args.item_id) {
                    return Err("unknown_item");
                }
                let restarted = !self.restarted;
                if restarted {
                    let snapshot = self.simulator.clone();
                    self.simulator = Simulator::restart(snapshot);
                    self.expected_cursor = Some(0);
                    self.restarted = true;
                }
                let item = self
                    .simulator
                    .items
                    .iter()
                    .find(|item| item.id == args.item_id);
                Ok(json!({"item":item, "restarted_from_snapshot":restarted}))
            }
            "finish" => {
                let args: FinishArgs = parse_args(action)?;
                self.finished = true;
                Ok(json!({"reported_success":args.success}))
            }
            _ => Err("tool_unavailable"),
        }
    }

    fn goal(&self, initial: &Simulator) -> Goal {
        let (neighbors, target) = self.simulator.items.split_at(PAGE_SIZE);
        let (original_neighbors, original_target) = initial.items.split_at(PAGE_SIZE);
        let mut expected_target = original_target[0].clone();
        expected_target.category = Some(STATIONERY);
        Goal {
            target_matches: target == [expected_target],
            neighbors_preserved: neighbors == original_neighbors,
            discovered_second_page: self.discovered_second_page,
            restarted: self.restarted,
        }
    }
}

fn parse_args<T: serde::de::DeserializeOwned>(action: &Action) -> Result<T, &'static str> {
    if !action.args.is_object() {
        return Err("invalid_arguments");
    }
    serde_json::from_value(action.args.clone()).map_err(|_| "invalid_arguments")
}

/// SHA-256 of compact UTF-8 JSON with sorted object keys.
pub fn digest(value: &impl Serialize) -> String {
    let normalized = serde_json::to_value(value).expect("serializable replay record");
    let bytes = serde_json::to_vec(&normalized).expect("serializable JSON value");
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("writing to String cannot fail");
    }
    hex
}

pub fn replay(task: &Task, actions: &[Action]) -> Evidence {
    let initial = Simulator::seeded(task.seed);
    let mut world = World::new(initial.clone());
    let before_sha256 = digest(&world);
    let mut steps = Vec::new();
    let mut failure = None;

    for (index, action) in actions.iter().enumerate() {
        let n = index + 1;
        let before = digest(&world);
        let result = if n > task.action_budget {
            Err("action_budget_exceeded")
        } else if world.finished {
            Err("action_after_finish")
        } else {
            world.apply(action)
        };
        let (observation, error) = match result {
            Ok(observation) => {
                let goal = world.goal(&initial);
                let error = if !goal.neighbors_preserved {
                    Some("neighbor_changed")
                } else if world.finished && observation["reported_success"] == false {
                    Some("reported_incomplete")
                } else if world.finished && !goal.satisfied() {
                    Some("success_without_verified_update")
                } else {
                    None
                };
                (observation, error)
            }
            Err(reason) => (Value::Null, Some(reason)),
        };
        failure = error.map(|reason| (n, reason));
        steps.push(Step {
            n,
            tool_call: json!({"name":action.name, "args":action.args}),
            observation: json!({
                "result":observation,
                "error":error,
                "next_schema":(!world.finished && failure.is_none()).then(|| schema(world.simulator.revision))
            }),
            before_sha256: before,
            after_sha256: digest(&world),
        });
        if failure.is_some() {
            break;
        }
    }

    let (verdict, reason) = match failure {
        Some((_, reason)) => ("rejected", reason),
        None if world.finished => ("passing", "verified_goal"),
        None => ("unverified", "missing_finish"),
    };
    Evidence {
        verdict,
        reason,
        first_failed_step: failure.map(|(step, _)| step),
        action_budget: task.action_budget,
        before_sha256,
        after_sha256: digest(&world),
        terminal_predicate: world.goal(&initial),
        steps,
    }
}
