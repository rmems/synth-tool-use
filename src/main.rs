use serde_json::{json, value::RawValue, Value};
use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, Write},
};
use synth_tool_use::packs;
use synth_tool_use::replay::{digest, model_input, replay_json, replay_proposal, Evidence, Task};

struct Proposal<'a> {
    actions: &'a [Value],
    origin: &'static str,
    evidence: Evidence,
}

fn record(task: &Task, source_revision: &str, proposal: Proposal<'_>) -> Value {
    let input = model_input(task);
    let Proposal {
        actions,
        origin,
        evidence,
    } = proposal;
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
    let actions: Vec<Box<RawValue>> = serde_json::from_reader(io::stdin().lock())?;
    let parsed: Vec<_> = actions
        .iter()
        .map(|entry| serde_json::from_str(entry.get()).unwrap_or_else(|_| json!(entry.get())))
        .collect();
    let proposal = Proposal {
        actions: &parsed,
        origin: "external_proposal_unverified_origin",
        evidence: replay_json(task, &actions),
    };
    let mut result = record(task, revision, proposal);
    let raw_entries: Vec<_> = actions.iter().map(|action| action.get()).collect();
    result["raw_proposal_entries_sha256"] = json!(digest(&raw_entries));
    result["raw_proposal_entries"] = json!(raw_entries);
    Ok(result)
}

fn handoff(task: &Task, revision: &str) -> Result<Value, serde_json::Error> {
    let proposals: BTreeMap<String, Vec<Value>> =
        serde_json::from_str(include_str!("../fixtures/inventory-proposals.json"))?;
    let mut counts = BTreeMap::from([("passing", 0), ("rejected", 0), ("unverified", 0)]);
    let mut cases = BTreeMap::new();
    for (name, proposal) in proposals {
        let record = record(
            task,
            revision,
            Proposal {
                actions: &proposal,
                origin: "simulated_project_authored",
                evidence: replay_proposal(task, &proposal),
            },
        );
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

fn command_output(task: &Task, args: &[&str]) -> Result<Value, Box<dyn Error>> {
    match args {
        ["task"] => Ok(model_input(task)),
        ["score", revision] => Ok(score(task, revision)?),
        ["handoff", revision] => Ok(handoff(task, revision)?),
        ["pack-tasks"] => Ok(json!(packs::tasks().into_iter()
            .map(|task| (task.id.clone(), task.model_input()))
            .collect::<BTreeMap<_, _>>())),
        ["pack-score", id, revision] => {
            let task = packs::tasks().into_iter().find(|task| task.id == *id)
                .ok_or("unknown pack task")?;
            let actions: Vec<Box<RawValue>> = serde_json::from_reader(io::stdin().lock())?;
            Ok(packs::score(&task, revision, &actions))
        }
        ["pack-handoff", revision] => Ok(packs::handoff(revision)),
        _ => Err("usage: synth-tool-use task | score REVISION | handoff REVISION | pack-tasks | pack-score TASK REVISION | pack-handoff REVISION".into()),
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let command: Vec<_> = args.iter().map(String::as_str).collect();
    let output = command_output(&Task::default(), &command)?;
    writeln!(
        io::stdout().lock(),
        "{}",
        serde_json::to_string_pretty(&output)?
    )?;
    Ok(())
}
