# synth-tool-use

A small offline Rust library simulates inventory discovery in pages, a schema revision introducing an optional category, and restart from an in-memory snapshot. The fixture is project-authored synthetic data. With seed 42, the test finds erasers on the second page and sets their category to stationery. It checks that pencils and notebooks remain identical to their original records after revision and restart. The test runs the full scenario twice and compares the results with each other and with an independently specified final inventory.

Run `cargo test`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings`. Also run
`cargo test --features serde_json/preserve_order` to exercise digest sorting
with insertion-ordered JSON objects.

This pilot has no server, network access, persistent storage, external service, real recovery, dataset generation, or training eligibility. Restart models ownership transfer of an in-memory snapshot, not process persistence. The fixture is illustrative and does not establish production tool behavior.

## Recorded inventory replay

Inspect the model-visible prompt and initial tool schemas with
`cargo run --offline --locked --quiet -- task`. The environment returns the
next schema with each successful nonterminal observation. Follow the returned
cursor from page one to page two. Fetching page two upgrades the environment
to revision 2 and reveals `set_category(item_id, category)` for the next call.
The first successful category write restarts inventory from its in-memory
snapshot. Its observation reports the item read from that restarted inventory.

Score an action array using
`cargo run --offline --locked --quiet -- score "$(git rev-parse HEAD)" < proposal.json`.
Each action is a JSON object with `name`, `args`, and an optional
`claimed_observation`. The verifier hashes the proposal including claims.
Replay uses only the tool name and arguments. Invalid calls, writes to
neighbors, false success claims, and budget overflow stop replay at the first
failure. A malformed entry in a readable action array is rejected when replay
reaches it. CLI scores include the original JSON entries alongside the parsed
proposal so duplicate fields remain visible in the record. If an entry cannot
be projected into a JSON value, the projection contains its original text.
`proposal_sha256` hashes the parsed projection, and
`raw_proposal_entries_sha256` hashes the array of original entry strings.
An entry with an invalid envelope or skipped because of budget or completion
has a null evidence `tool_call`. A raw call rejected for invalid arguments
records `tool_call.args_raw` as the original argument text.
A trace that ends without `finish` is unverified if every attempted
action was valid. Every proposed call, including `finish`, costs one action.

The goal predicate checks discovery of page two, restart, exact equality of
the eraser record with the expected category set, and exact equality of both
neighbor records with the seeded originals. A verified success also requires
a valid terminal success call and compliance with the action budget. Evidence
includes the predicate checks, numbered tool calls, computed observations,
and state digests before and after each attempted action. State includes
inventory, revision, cursor, and execution flags. Digests are SHA-256 over
compact UTF-8 JSON with sorted object keys as emitted by serde_json.

## Offline handoff

From a clean checkout with the locked Cargo dependencies cached, run:

```sh
cargo run --offline --locked --quiet -- handoff "$(git rev-parse HEAD)"
```

The output includes source revision, fixture digest, family and split, and
separate SHA-256 hashes for model input, proposal, and verifier evidence.
The seed is 42 and the fixture is `inventory-schema-restart-v1`. All four
bundled proposals share the same model input. The passing case is a simulated
SFT trace candidate. `unsupported_success` is its paired failure. The
terminal predicate is available for a potential GRPO task.

| Case | Verdict | Reason |
| --- | --- | --- |
| `success` | Passing | Erasers updated, restart verified, neighbors preserved |
| `premature_update` | Rejected at step 1 | Update tool unavailable at revision 1 |
| `changed_neighbor` | Rejected at step 4 | Pencils changed after the eraser update |
| `unsupported_success` | Rejected at step 3 | Proposed success with no verified category write |

The handoff totals are 1 passing, 3 rejected, and 0 unverified.
The tests also cover a valid action prefix with no terminal call and
check that replacing claimed observations changes proposal hashes while
leaving replay evidence and verdicts identical.

### Fixture provenance

The prompt, inventory and bundled proposals are project-authored synthetic
fixtures in this repository. All authored proposals are labeled
`simulated_project_authored`. The rights reference records fixture provenance.
Training and redistribution permissions have not been independently verified.
The fixture carries a proposed train split and no admission decision.

### Factory compatibility

The numbered steps and `tool_call.name` / `tool_call.args` fields follow
Factory's tool-world evidence shape at revision
`7b75744086a48ee58750b82a988bf091b34e81c6`. The local replay format carries structured
observations with revision-specific next schemas, while the Factory episode
view expects plaintext observations, `decision_basis`, `outcome`, `reward`,
and episode metadata. The Factory validator also requires catalog pack and task
bindings and Factory execution and solver fields. This Rust simulator has
its own fixture and verifier identities. An adapter and independent replay
binding are needed for Factory import. The handoff has no teacher route or
checkpoint because the bundled proposals are authored offline.

See [Factory export](https://github.com/rmems/synthetic-factory/issues/559),
[validation](https://github.com/rmems/synthetic-factory/issues/565), and
[teacher transport](https://github.com/rmems/synthetic-factory/issues/566).

## Catalog and document bookkeeping packs

Inspect model inputs with `cargo run --offline --locked --quiet -- pack-tasks`.
Each input contains a prompt, an action budget and the tools available in that
world's current schema. For a single task, score a proposal action array with
`cargo run --offline --locked --quiet -- pack-score catalog-101 "$(git rev-parse HEAD)" < proposal.json`.
These commands use the same offline replay as the handoff.

| Family | Development seed | Held-out seed | Verified workflow |
| --- | --- | --- | --- |
| `calendar-free-catalog-v1` | 101 | 903 | Find an item, temporarily change its status, restore that status, create a companion item, retry the create, and read it back |
| `document-bookkeeping-v1` | 207 | 809 | Find a source document, create and read a working copy, rename it using its observed title, retry the rename, and read it back |

The pinned seeds select separately authored task fixtures with distinct task
lineage, prompts and initial records. Seeds do not represent additional
workflow diversity. Held-out fixtures are for evaluation. Their public
repository contents make them unsuitable as blind evaluation.

Replay uses local state and ignores any `claimed_observation`. Mutations use
request IDs. An exact retry returns the original write receipt without changing
state. Reusing a request ID for different arguments fails. Updates compare
the expected current value before changing it, so a reverse update can
restore a prior value. Ambiguous label lookup fails with
`ambiguous_label` before any write. The verifier compares the entire final
state against a separately authored oracle and checks ordered observations,
including the retry receipt. An unexpected write fails even if a later write
could have restored the final state.

The three fixture files separately store model tasks, seeded state and oracle
expectations, and simulated proposals. Only the model tasks and current schema
are exposed by `pack-tasks`. Score and handoff records are coordinator-side.
They include the supplied source revision, versioned environment and verifier,
task lineage, rights reference, and canonical SHA-256 digests for the fixture
(task and oracle), model input, exact proposal entry strings, and computed
evidence. Each attempted step includes before and after state digests.

### Reproduce the offline handoff

With Rust and the locked Cargo dependencies cached, run:

```sh
revision=$(git rev-parse HEAD)
run_pack() { cargo run --offline --locked --quiet -- pack-handoff "$revision"; }
first=$(run_pack) && second=$(run_pack) && test "$first" = "$second"
```

The CLI emits deterministically ordered JSON. The integration test also
compares two complete runs byte-for-byte and checks the expected verdicts,
hash bindings, split isolation, retry digests, false claims and invalid writes.

| Family | Passing | Rejected | Unverified |
| --- | ---: | ---: | ---: |
| Calendar-free catalog | 2 | 6 | 2 |
| Document bookkeeping | 2 | 6 | 2 |

Per seed, the complete proposal passes. The three rejected proposals
attempt an ambiguous lookup, use an unavailable tool, or claim success
before the recorded goal is verified. The valid prefix without a terminal
call is unverified. All authored proposals are labeled
`simulated_project_authored` and have null model identity. The fixtures are
fresh project-authored material. Training and redistribution rights
require separate evidence.

### Coordinator handoff

**Ready for offline replay.** The development seeds each provide one verified
SFT trace candidate, a same-input DPO pair against the false-success proposal,
and binary reward examples for verified success and the rejected false
completion. Unverified proposals are excluded from the reward labels.
The held-out seeds are excluded from development candidates.

| Shared Factory stage | Producer fields | Integration still needed |
| --- | --- | --- |
| Export [#559](https://github.com/rmems/synthetic-factory/issues/559) | `input` supplies prompt and tool schemas. `evidence.steps` supplies ordered tool calls and independently replayed observations. `family`, `lineage` and `seed` identify the fixture. | Bind catalog pack and task IDs and produce the shared `training_view` with role messages, plaintext observations, decision basis, outcome and reward. Claims and verifier-only fields stay outside model inputs. Project-authored provenance still needs a license binding. |
| Admission [#565](https://github.com/rmems/synthetic-factory/issues/565) | Source repo and revision, fixture/input/proposal/evidence digests, before/after state digests, terminal checks, verdict and rejection reason. | Establish a canonical Factory environment and independent replay binding. Verify rights and cross-repository lineage. Families span local splits with disjoint task lineage. Factory must review whether its split policy accepts that granularity. |
| Teacher handoff [#566](https://github.com/rmems/synthetic-factory/issues/566) | `input` is the solver-facing payload. `proposal_entries` retains the exact action entries for scoring. | Bind teacher route, checkpoint, provider evidence and terms for a future owner-operated run. The simulated traces have no teacher identity. |

Factory compatibility and admission remain blocked on the shared stages.
This replay supports the producer contribution tracked in
[Factory #562](https://github.com/rmems/synthetic-factory/issues/562) and
coordinated in [Factory #564](https://github.com/rmems/synthetic-factory/issues/564).
