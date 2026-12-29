use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, Write},
};
use synth_tool_use::replay::{digest, model_input, replay_proposal, Task};

fn record(task: &Task, source_revision: &str, actions: &[Value], origin: &str) -> Value {
    let input = model_input(task);
    let evidence = replay_proposal(task, actions);
    json!({
        "format": "inventory-replay-v1",
        "source_repo": "https://github.com/rmems/synth-tool-use",
        "source_revision": source_revision,
        "task": task,
        "proposal_origin": origin,
        "input_sha256": digest(&input),
        "proposal_sha256": digest(&actions),
        "evidence_sha256": digest(&evidence),
        "fixture_sha256": digest(task),
        "input": input,
        "proposal": actions,
        "evidence": evidence
    })
}

fn score(task: &Task, revision: &str) -> Result<Value, serde_json::Error> {
    let actions: Vec<Value> = serde_json::from_reader(io::stdin().lock())?;
    Ok(record(
        task,
        revision,
        &actions,
        "external_proposal_unverified_origin",
    ))
}

fn handoff(task: &Task, revision: &str) -> Result<Value, serde_json::Error> {
    let proposals: BTreeMap<String, Vec<Value>> =
        serde_json::from_str(include_str!("../fixtures/inventory-proposals.json"))?;
    let mut counts = BTreeMap::from([("passing", 0), ("rejected", 0), ("unverified", 0)]);
    let mut cases = BTreeMap::new();
    for (name, proposal) in proposals {
        let record = record(task, revision, &proposal, "simulated_project_authored");
        let verdict = record["evidence"]["verdict"].as_str().expect("verdict");
        *counts.get_mut(verdict).expect("known verdict") += 1;
        cases.insert(name, record);
    }
    Ok(json!({
        "counts": counts,
        "sft_candidate": "success",
        "paired_failure": "unsupported_success",
        "cases": cases
    }))
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let task = Task::default();
    let output = match args.as_slice() {
        [command] if command == "task" => model_input(&task),
        [command, revision] if command == "score" => score(&task, revision)?,
        [command, revision] if command == "handoff" => handoff(&task, revision)?,
        _ => return Err("usage: synth-tool-use task | score REVISION | handoff REVISION".into()),
    };
    writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string_pretty(&output)?
    )?;
    Ok(())
}
