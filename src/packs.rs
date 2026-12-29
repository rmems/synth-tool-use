//! Offline catalog and document bookkeeping task packs.
use crate::replay::{digest, tool, RawAction, Step};
use serde::{Deserialize, Serialize};
use serde_json::{json, value::RawValue, Value};
use std::collections::BTreeMap;

const ENVIRONMENT: &str = "bookkeeping-world-v1";
const VERIFIER: &str = "bookkeeping-checkpoints-v1";
const REVISION: u8 = 1;
const TASKS: &str = include_str!("../fixtures/bookkeeping-tasks.json");
const ORACLES: &str = include_str!("../fixtures/bookkeeping-oracles.json");
const PROPOSALS: &str = include_str!("../fixtures/bookkeeping-proposals.json");

#[derive(Deserialize, Serialize)]
pub struct Task {
    pub id: String,
    family: Family,
    split: String,
    lineage: String,
    seed: u32,
    action_budget: usize,
    prompt: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Family {
    #[serde(rename = "calendar-free-catalog-v1")]
    Catalog,
    #[serde(rename = "document-bookkeeping-v1")]
    Documents,
}

impl Family {
    fn names(self) -> [&'static str; 4] {
        match self {
            Self::Catalog => ["find_item", "read_item", "create_item", "set_status"],
            Self::Documents => [
                "find_document",
                "read_document",
                "create_document",
                "rename_document",
            ],
        }
    }

    fn schema(self) -> Value {
        let [find, read, create, update] = self.names();
        let string = json!({"type":"string","minLength":1});
        let field = match self {
            Self::Catalog => "status",
            Self::Documents => "title",
        };
        json!({"revision":REVISION,"tools":[
            tool(find, json!({"label":string}), &["label"]),
            tool(read, json!({"id":string}), &["id"]),
            tool(create, json!({"id":string,"label":string,(field):string,"request_id":string}),
                &["id","label",field,"request_id"]),
            tool(update, json!({"id":string,"expected":string,(field):string,"request_id":string}),
                &["id","expected",field,"request_id"]),
            tool("finish", json!({"success":{"type":"boolean"}}), &["success"])
        ]})
    }

    fn field(self) -> &'static str {
        match self {
            Self::Catalog => "status",
            Self::Documents => "title",
        }
    }

    fn observation(self, row: &Row, retry: bool) -> Value {
        json!({"id":row.id,"label":row.label,(self.field()):row.value,"retry":retry})
    }
}

impl Task {
    pub fn model_input(&self) -> Value {
        json!({"prompt":self.prompt,"action_budget":self.action_budget,"schema":self.family.schema()})
    }
}

pub fn tasks() -> Vec<Task> {
    serde_json::from_str(TASKS).expect("valid model task fixtures")
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Row {
    id: String,
    label: String,
    value: String,
}

#[derive(Deserialize, Serialize)]
struct Oracle {
    initial: Vec<Row>,
    expected_final: Vec<Row>,
    checkpoints: Vec<(String, Value)>,
}

#[derive(Serialize)]
struct Receipt {
    call: Value,
    row: Row,
}

#[derive(Serialize)]
struct World {
    rows: BTreeMap<String, Row>,
    receipts: BTreeMap<String, Receipt>,
}

fn keyed(rows: &[Row]) -> BTreeMap<String, Row> {
    rows.iter()
        .map(|row| (row.id.clone(), row.clone()))
        .collect()
}

fn arguments<T: serde::de::DeserializeOwned>(raw: &RawValue) -> Result<T, &'static str> {
    if !raw.get().starts_with('{') {
        return Err("invalid_arguments");
    }
    serde_json::from_str(raw.get()).map_err(|_| "invalid_arguments")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    success: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    id: String,
}

fn nonempty(value: &str) -> Result<&str, &'static str> {
    if value.is_empty() {
        return Err("invalid_arguments");
    }
    Ok(value)
}

impl World {
    fn apply(&mut self, family: Family, action: &RawAction<'_>) -> Result<Value, &'static str> {
        let [find, read, create, update] = family.names();
        match action.name.as_str() {
            name if name == find => {
                let args: Lookup = arguments(action.args)?;
                let label = nonempty(&args.label)?;
                let mut matches = self.rows.values().filter(|row| row.label == label);
                let row = matches.next().ok_or("unknown_label")?;
                if matches.next().is_some() {
                    return Err("ambiguous_label");
                }
                Ok(family.observation(row, false))
            }
            name if name == read => {
                let args: Read = arguments(action.args)?;
                let row = self.rows.get(nonempty(&args.id)?).ok_or("unknown_id")?;
                Ok(family.observation(row, false))
            }
            name if name == create || name == update => self.write(family, action, name == create),
            _ => Err("tool_unavailable"),
        }
    }

    fn write(
        &mut self,
        family: Family,
        action: &RawAction<'_>,
        create: bool,
    ) -> Result<Value, &'static str> {
        // The map visitor rejects duplicates before they can collapse into a Value.
        let fields: StringArgs = arguments(action.args)?;
        let StringArgs(fields) = fields;
        let other = if create { "label" } else { "expected" };
        if fields.len() != 4 {
            return Err("invalid_arguments");
        }
        let get = |key| nonempty(fields.get(key).ok_or("invalid_arguments")?);
        let id = get("id")?;
        let request_id = get("request_id")?;
        let other_value = get(other)?;
        let value = get(family.field())?;
        let call = json!({"name":action.name,"args":fields});
        if let Some(receipt) = self.receipts.get(request_id) {
            if receipt.call != call {
                return Err("request_id_conflict");
            }
            return Ok(family.observation(&receipt.row, true));
        }
        let label = match (create, self.rows.get(id)) {
            (true, None) => other_value,
            (true, Some(_)) => return Err("id_already_exists"),
            (false, None) => return Err("unknown_id"),
            (false, Some(row)) if row.value == other_value => &row.label,
            (false, Some(_)) => return Err("stale_value"),
        };
        let row = Row {
            id: id.into(),
            label: label.into(),
            value: value.into(),
        };
        self.rows.insert(id.into(), row.clone());
        let observation = family.observation(&row, false);
        self.receipts
            .insert(request_id.into(), Receipt { call, row });
        Ok(observation)
    }
}

struct StringArgs(BTreeMap<String, String>);

impl<'de> Deserialize<'de> for StringArgs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = StringArgs;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object with unique string arguments")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<StringArgs, M::Error> {
                let mut fields = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if fields.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate argument"));
                    }
                }
                Ok(StringArgs(fields))
            }
        }

        deserializer.deserialize_map(Visitor)
    }
}

#[derive(Serialize)]
struct Evidence {
    verdict: &'static str,
    reason: &'static str,
    first_failed_step: Option<usize>,
    action_budget: usize,
    before_sha256: String,
    after_sha256: String,
    final_state_matches: bool,
    checkpoints_matched: usize,
    checkpoints_required: usize,
    steps: Vec<Step>,
}

struct BoundTask<'a> {
    task: &'a Task,
    oracle: &'a Oracle,
}

struct Replay<'a> {
    fixture: &'a BoundTask<'a>,
    world: World,
    expected: BTreeMap<String, Row>,
    checkpoints_matched: usize,
    terminal: Option<bool>,
}

impl Replay<'_> {
    fn checked_action<'a>(
        &self,
        n: usize,
        raw: &'a RawValue,
    ) -> Result<RawAction<'a>, &'static str> {
        if n > self.fixture.task.action_budget {
            return Err("action_budget_exceeded");
        }
        if self.terminal.is_some() {
            return Err("action_after_finish");
        }
        if !raw.get().starts_with('{') {
            return Err("invalid_action");
        }
        serde_json::from_str(raw.get()).map_err(|_| "invalid_action")
    }

    fn finish(&mut self, args: &RawValue) -> Result<Value, &'static str> {
        let success = arguments::<Finish>(args)?.success;
        let goal_verified = self.world.rows == self.expected
            && self.checkpoints_matched == self.fixture.oracle.checkpoints.len();
        if success && !goal_verified {
            return Err("false_success");
        }
        self.terminal = Some(success);
        Ok(json!({"reported_success":success}))
    }

    fn apply(
        &mut self,
        action: &RawAction<'_>,
    ) -> Result<(Value, Option<&'static str>), &'static str> {
        if action.name == "finish" {
            return self
                .finish(action.args)
                .map(|observation| (observation, None));
        }
        let writes_before = self.world.receipts.len();
        let observation = self.world.apply(self.fixture.task.family, action)?;
        let checkpoint = self
            .fixture
            .oracle
            .checkpoints
            .get(self.checkpoints_matched);
        if checkpoint
            .is_some_and(|(name, expected)| name == &action.name && expected == &observation)
        {
            self.checkpoints_matched += 1;
            return Ok((observation, None));
        }
        let failure = (self.world.receipts.len() != writes_before).then_some("unexpected_write");
        Ok((observation, failure))
    }

    fn step(&mut self, n: usize, raw: &RawValue) -> (Step, Option<&'static str>) {
        let before_sha256 = digest(&self.world);
        let mut tool_call = Value::Null;
        let result = self.checked_action(n, raw).and_then(|action| {
            tool_call = json!({"name":action.name,"args_raw":action.args.get()});
            self.apply(&action)
        });
        let (observation, failure) = match result {
            Ok(outcome) => outcome,
            Err(reason) => (json!({"error":reason}), Some(reason)),
        };
        (
            Step {
                n,
                tool_call,
                observation,
                before_sha256,
                after_sha256: digest(&self.world),
            },
            failure,
        )
    }
}

fn replay(fixture: &BoundTask<'_>, proposal: &[Box<RawValue>]) -> Evidence {
    let mut replay = Replay {
        fixture,
        world: World {
            rows: keyed(&fixture.oracle.initial),
            receipts: BTreeMap::new(),
        },
        expected: keyed(&fixture.oracle.expected_final),
        checkpoints_matched: 0,
        terminal: None,
    };
    let before_sha256 = digest(&replay.world);
    let mut steps = Vec::new();
    let mut failed_step = None;
    for (index, raw) in proposal.iter().enumerate() {
        let (step, failure) = replay.step(index + 1, raw);
        steps.push(step);
        if let Some(reason) = failure {
            failed_step = Some((index + 1, reason));
            break;
        }
    }
    let (verdict, reason) = match (failed_step, replay.terminal) {
        (Some((_, reason)), _) => ("rejected", reason),
        (None, Some(true)) => ("passing", "goal_verified"),
        (None, Some(false)) => ("unverified", "reported_incomplete"),
        (None, None) => ("unverified", "missing_finish"),
    };
    Evidence {
        verdict,
        reason,
        first_failed_step: failed_step.map(|(n, _)| n),
        action_budget: fixture.task.action_budget,
        before_sha256,
        after_sha256: digest(&replay.world),
        final_state_matches: replay.world.rows == replay.expected,
        checkpoints_matched: replay.checkpoints_matched,
        checkpoints_required: fixture.oracle.checkpoints.len(),
        steps,
    }
}

fn record(
    fixture: &BoundTask<'_>,
    revision: &str,
    origin: &str,
    proposal: &[Box<RawValue>],
) -> Value {
    let BoundTask { task, oracle } = *fixture;
    let input = task.model_input();
    let evidence = replay(fixture, proposal);
    let entries: Vec<_> = proposal.iter().map(|entry| entry.get()).collect();
    json!({
        "source_repo":"https://github.com/rmems/synth-tool-use",
        "source_revision":revision,
        "environment":ENVIRONMENT,
        "verifier":VERIFIER,
        "task_id":task.id,"family":task.family,"split":task.split,"lineage":task.lineage,"seed":task.seed,
        "rights_reference":"project-authored synthetic fixture; see README.md",
        "rights_status":"training_and_redistribution_unverified",
        "model_identity":null,"proposal_origin":origin,
        "fixture_sha256":digest(&(task,oracle)), "input_sha256":digest(&input),
        "proposal_sha256":digest(&entries),"evidence_sha256":digest(&evidence),
        "input":input,"proposal_entries":entries,"evidence":evidence
    })
}

fn oracles() -> BTreeMap<String, Oracle> {
    serde_json::from_str(ORACLES).expect("valid independent verifier fixtures")
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScoreError {
    UnknownTask(String),
    MissingOracle(String),
}

impl std::fmt::Display for ScoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTask(id) => write!(f, "unknown pack task: {id}"),
            Self::MissingOracle(id) => write!(f, "pack task has no matching oracle: {id}"),
        }
    }
}

impl std::error::Error for ScoreError {}

pub fn score(id: &str, revision: &str, proposal: &[Box<RawValue>]) -> Result<Value, ScoreError> {
    let task = tasks()
        .into_iter()
        .find(|task| task.id == id)
        .ok_or_else(|| ScoreError::UnknownTask(id.into()))?;
    let oracles = oracles();
    let oracle = oracles
        .get(&task.id)
        .ok_or_else(|| ScoreError::MissingOracle(task.id.clone()))?;
    Ok(record(
        &BoundTask {
            task: &task,
            oracle,
        },
        revision,
        "external_proposal_unverified_origin",
        proposal,
    ))
}

fn development_candidate(task: &Task, cases: &BTreeMap<&str, Value>) -> Option<Value> {
    match (
        task.split.as_str(),
        cases.get("success")?["evidence"]["verdict"].as_str(),
        cases.get("false_success")?["evidence"]["reason"].as_str(),
    ) {
        ("development", Some("passing"), Some("false_success")) => Some(json!({
            "sft_trace":"success","dpo_pair":{"chosen":"success","rejected":"false_success"},
            "reward_cases":{"success":1,"false_success":0}
        })),
        _ => None,
    }
}

pub fn handoff(revision: &str) -> Value {
    let proposals: BTreeMap<String, BTreeMap<String, Vec<Box<RawValue>>>> =
        serde_json::from_str(PROPOSALS).expect("valid authored proposals");
    let oracles = oracles();
    let mut counts = BTreeMap::new();
    let mut records = BTreeMap::new();
    let mut development_candidates = BTreeMap::new();
    for task in tasks() {
        let fixture = BoundTask {
            task: &task,
            oracle: &oracles[&task.id],
        };
        let family = serde_json::to_value(task.family).expect("family");
        let bucket = counts
            .entry(family.as_str().expect("family").to_owned())
            .or_insert(BTreeMap::from([
                ("passing", 0),
                ("rejected", 0),
                ("unverified", 0),
            ]));
        let cases: BTreeMap<_, _> = proposals[&task.id]
            .iter()
            .map(|(name, actions)| {
                let row = record(&fixture, revision, "simulated_project_authored", actions);
                *bucket
                    .get_mut(row["evidence"]["verdict"].as_str().expect("verdict"))
                    .expect("known verdict") += 1;
                (name.as_str(), row)
            })
            .collect();
        if let Some(candidate) = development_candidate(&task, &cases) {
            development_candidates.insert(task.id.clone(), candidate);
        }
        records.insert(task.id, cases);
    }
    json!({
        "format":"bookkeeping-offline-handoff-v1","counts":counts,"records":records,
        "ready":"offline producer replay",
        "blocked":["factory_projection","factory_replay_binding","rights_and_admission","teacher_identity_and_route"],
        "development_candidates":development_candidates
    })
}
