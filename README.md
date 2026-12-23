# synth-tool-use

A small offline Rust library simulates inventory discovery in pages, a schema revision adding a category, and restart from an in-memory snapshot. The fixture is project-authored synthetic data. Seed 42 produces three stationery items; the test independently specifies their expected identifiers, names, quantities, and revised categories and repeats the scenario to check deterministic equality. The neighboring items retain their identifiers, names, and quantities through revision and restart.

Run `cargo test`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings`.

This pilot has no server, network access, persistent storage, external service, real recovery, dataset generation, or training eligibility. Restart models ownership transfer of an in-memory snapshot, not process persistence. The fixture is illustrative and does not establish production tool behavior.
