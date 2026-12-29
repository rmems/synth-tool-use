//! Replay proposed tool calls against the fixed inventory task.

use crate::Simulator;
use serde::{Deserialize, Serialize};
use serde_json::{json, value::RawValue, Value};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::BTreeMap, fmt::Write};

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

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    pub args: Value,
    #[serde(
        default,
        deserialize_with = "present_claim",
        skip_serializing_if = "Option::is_none"
    )]
    pub claimed_observation: Option<Value>,
}

fn present_claim<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    cursor: Option<u64>,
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

pub(crate) fn tool(name: &str, properties: Value, required: &[&str]) -> Value {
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

    fn apply(
        &mut self,
        action: &Action,
        raw_args: Option<&RawValue>,
    ) -> Result<Value, &'static str> {
        match action.name.as_str() {
            "list_inventory" => self.list_inventory(action, raw_args),
            "set_category" if self.simulator.revision == CATEGORY_REVISION => {
                self.set_category(action, raw_args)
            }
            "finish" => {
                let args: FinishArgs = parse_args(action.args.clone())?;
                self.finished = true;
                Ok(json!({"reported_success":args.success}))
            }
            _ => Err("tool_unavailable"),
        }
    }

    fn list_inventory(
        &mut self,
        action: &Action,
        raw_args: Option<&RawValue>,
    ) -> Result<Value, &'static str> {
        check_numeric_token(raw_args, "cursor")?;
        let args: ListArgs = parse_args(integer_argument(action, "cursor"))?;
        let offset = usize::try_from(args.cursor.unwrap_or(0)).map_err(|_| "invalid_cursor")?;
        // A fresh listing can always start at page one.
        if offset != 0 && self.expected_cursor != Some(offset) {
            return Err("invalid_cursor");
        }
        let (items, next_cursor) = self.simulator.page(offset, PAGE_SIZE);
        let rows = page_rows(items, self.simulator.revision);
        self.expected_cursor = next_cursor;
        let upgraded = offset == PAGE_SIZE && self.simulator.revision == 1;
        if upgraded {
            self.discovered_second_page = true;
            self.simulator.revision = CATEGORY_REVISION;
        }
        Ok(json!({"items":rows, "next_cursor":next_cursor, "schema_changed":upgraded}))
    }

    fn set_category(
        &mut self,
        action: &Action,
        raw_args: Option<&RawValue>,
    ) -> Result<Value, &'static str> {
        check_numeric_token(raw_args, "item_id")?;
        let args: CategoryArgs = parse_args(integer_argument(action, "item_id"))?;
        if args.category != STATIONERY {
            return Err("invalid_arguments");
        }
        if !self.simulator.revise(args.item_id) {
            return Err("unknown_item");
        }
        let restarted = self.restart_after_first_write();
        let item = self
            .simulator
            .items
            .iter()
            .find(|item| item.id == args.item_id);
        Ok(json!({"item":item, "restarted_from_snapshot":restarted}))
    }

    fn restart_after_first_write(&mut self) -> bool {
        if self.restarted {
            return false;
        }
        self.simulator = Simulator::restart(self.simulator.clone());
        self.expected_cursor = Some(0);
        self.restarted = true;
        true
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

fn page_rows(items: &[crate::Item], revision: u8) -> Value {
    if revision == 1 {
        return json!(items
            .iter()
            .map(|item| json!({"id":item.id, "name":item.name, "quantity":item.quantity}))
            .collect::<Vec<_>>());
    }
    json!(items)
}

fn check_numeric_token(raw_args: Option<&RawValue>, field: &str) -> Result<(), &'static str> {
    let Some(raw) = raw_args.filter(|raw| raw.get().starts_with('{')) else {
        return Ok(());
    };
    let args: BTreeMap<String, &RawValue> =
        serde_json::from_str(raw.get()).map_err(|_| "invalid_arguments")?;
    let Some(token) = args.get(field).map(|raw| raw.get()) else {
        return Ok(());
    };
    if field == "cursor" && token == "null" {
        return Ok(());
    }
    if token.starts_with(['-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']) {
        return Ok(());
    }
    Err("invalid_arguments")
}

/// JSON Schema treats numbers with a zero fractional part as integers.
fn integer_argument(action: &Action, field: &str) -> Value {
    let mut args = action.args.clone();
    let Some(Value::Number(number)) = args.get_mut(field) else {
        return args;
    };
    if let Some(integer) = decimal_u64(number.as_str()) {
        *number = integer.into();
    }
    args
}

fn decimal_u64(token: &str) -> Option<u64> {
    let (mantissa, exponent) = token.split_once(['e', 'E']).unwrap_or((token, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{}{}", whole.trim_start_matches('-'), fraction);
    let significant = digits.trim_matches('0');
    if significant.is_empty() {
        return Some(0);
    }
    if mantissa.starts_with('-') {
        return None;
    }
    let trailing = digits.len() - digits.trim_end_matches('0').len();
    let zeros = decimal_zeros(exponent, fraction.len(), trailing)?;
    significant
        .parse::<u64>()
        .ok()?
        .checked_mul(10_u64.checked_pow(zeros)?)
}

fn decimal_zeros(exponent: &str, fractional: usize, trailing: usize) -> Option<u32> {
    let scale = exponent
        .parse::<i64>()
        .ok()?
        .checked_sub(i64::try_from(fractional).ok()?)?
        .checked_add(i64::try_from(trailing).ok()?)?;
    u32::try_from(scale).ok()
}

fn parse_args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, &'static str> {
    if !args.is_object() {
        return Err("invalid_arguments");
    }
    serde_json::from_value(args).map_err(|_| "invalid_arguments")
}

/// SHA-256 of compact UTF-8 JSON with sorted object keys.
pub fn digest(value: &impl Serialize) -> String {
    let mut normalized = serde_json::to_value(value).expect("serializable replay record");
    normalized.sort_all_objects();
    let bytes = serde_json::to_vec(&normalized).expect("serializable JSON value");
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("writing to String cannot fail");
    }
    hex
}

enum ProposedAction<'a> {
    Typed(&'a Action),
    Value(&'a Value),
    Json(&'a RawValue),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawAction<'a> {
    pub(crate) name: String,
    #[serde(borrow)]
    pub(crate) args: &'a RawValue,
    #[serde(default, rename = "claimed_observation")]
    _claimed_observation: Option<&'a RawValue>,
}

type DecodedAction<'a> = (Cow<'a, Action>, Option<&'a RawValue>);

struct DecodeFailure {
    reason: &'static str,
    tool_call: Value,
}

impl From<&'static str> for DecodeFailure {
    fn from(reason: &'static str) -> Self {
        Self {
            reason,
            tool_call: Value::Null,
        }
    }
}

impl<'a> ProposedAction<'a> {
    fn decode(self) -> Result<DecodedAction<'a>, DecodeFailure> {
        match self {
            Self::Typed(action) => Ok((Cow::Borrowed(action), None)),
            Self::Value(value) if value.is_object() => {
                let action = Action::deserialize(value).map_err(|_| "invalid_action")?;
                Ok((Cow::Owned(action), None))
            }
            Self::Json(raw) if raw.get().starts_with('{') => decode_raw_action(raw),
            _ => Err("invalid_action".into()),
        }
    }
}

fn decode_raw_action(raw: &RawValue) -> Result<DecodedAction<'_>, DecodeFailure> {
    let envelope: RawAction<'_> = serde_json::from_str(raw.get()).map_err(|_| "invalid_action")?;
    let args = serde_json::from_str(envelope.args.get()).map_err(|_| DecodeFailure {
        reason: "invalid_arguments",
        tool_call: raw_call(&envelope.name, envelope.args),
    })?;
    let action = Action {
        name: envelope.name,
        args,
        claimed_observation: None,
    };
    Ok((Cow::Owned(action), Some(envelope.args)))
}

fn recorded_call((action, raw_args): DecodedAction<'_>, error: Option<&'static str>) -> Value {
    match (error, raw_args) {
        (Some("invalid_arguments"), Some(raw)) => raw_call(&action.name, raw),
        _ => json!({"name": action.name, "args": action.args}),
    }
}

fn raw_call(name: &str, args: &RawValue) -> Value {
    json!({"name": name, "args_raw": args.get()})
}

fn goal_error(world: &World, initial: &Simulator, observation: &Value) -> Option<&'static str> {
    let goal = world.goal(initial);
    if !goal.neighbors_preserved {
        return Some("neighbor_changed");
    }
    if !world.finished {
        return None;
    }
    if observation["reported_success"] == false {
        return Some("reported_incomplete");
    }
    (!goal.satisfied()).then_some("success_without_verified_update")
}

struct Replay {
    initial: Simulator,
    world: World,
    action_budget: usize,
}

impl Replay {
    fn check_step(&self, n: usize) -> Result<(), &'static str> {
        if n > self.action_budget {
            return Err("action_budget_exceeded");
        }
        if self.world.finished {
            return Err("action_after_finish");
        }
        Ok(())
    }

    fn execute_step(&mut self, decoded: &DecodedAction<'_>) -> (Value, Option<&'static str>) {
        let (action, raw_args) = decoded;
        match self.world.apply(action, *raw_args) {
            Ok(observation) => {
                let error = goal_error(&self.world, &self.initial, &observation);
                (observation, error)
            }
            Err(reason) => (Value::Null, Some(reason)),
        }
    }

    fn record_step(
        &mut self,
        action: ProposedAction<'_>,
        n: usize,
    ) -> (Step, Option<&'static str>) {
        let before_sha256 = digest(&self.world);
        let decoded = self
            .check_step(n)
            .map_err(DecodeFailure::from)
            .and_then(|()| action.decode());
        let (observation, error) = match &decoded {
            Ok(action) => self.execute_step(action),
            Err(failure) => (Value::Null, Some(failure.reason)),
        };
        let step = Step {
            n,
            tool_call: decoded.map_or_else(
                |failure| failure.tool_call,
                |action| recorded_call(action, error),
            ),
            observation: json!({
                "result":observation,
                "error":error,
                "next_schema":(!self.world.finished && error.is_none()).then(|| schema(self.world.simulator.revision))
            }),
            before_sha256,
            after_sha256: digest(&self.world),
        };
        (step, error)
    }
}

pub fn replay(task: &Task, actions: &[Action]) -> Evidence {
    replay_actions(task, actions.iter().map(ProposedAction::Typed))
}

/// Score a readable proposal array, validating action envelopes as they are reached.
pub fn replay_proposal(task: &Task, actions: &[Value]) -> Evidence {
    replay_actions(task, actions.iter().map(ProposedAction::Value))
}

/// Score raw JSON entries without discarding duplicate action-envelope fields.
pub fn replay_json(task: &Task, actions: &[Box<RawValue>]) -> Evidence {
    replay_actions(
        task,
        actions.iter().map(|action| ProposedAction::Json(action)),
    )
}

fn replay_actions<'a>(task: &Task, actions: impl Iterator<Item = ProposedAction<'a>>) -> Evidence {
    let initial = Simulator::seeded(task.seed);
    let mut replay = Replay {
        world: World::new(initial.clone()),
        initial,
        action_budget: task.action_budget,
    };
    let before_sha256 = digest(&replay.world);
    let mut steps = Vec::new();
    let mut failure = None;

    for (index, action) in actions.enumerate() {
        let n = index + 1;
        let (step, error) = replay.record_step(action, n);
        steps.push(step);
        if let Some(reason) = error {
            failure = Some((n, reason));
            break;
        }
    }

    let (verdict, reason) = match failure {
        Some((_, reason)) => ("rejected", reason),
        None if replay.world.finished => ("passing", "verified_goal"),
        None => ("unverified", "missing_finish"),
    };
    Evidence {
        verdict,
        reason,
        first_failed_step: failure.map(|(step, _)| step),
        action_budget: task.action_budget,
        before_sha256,
        after_sha256: digest(&replay.world),
        terminal_predicate: replay.world.goal(&replay.initial),
        steps,
    }
}
