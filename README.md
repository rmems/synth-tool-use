# synth-tool-use

A small offline Rust library simulates inventory discovery in pages, a schema revision introducing an optional category, and restart from an in-memory snapshot. The fixture is project-authored synthetic data. With seed 42, the test finds erasers on the second page and sets their category to stationery. It checks that pencils and notebooks remain identical to their original records after revision and restart. The test runs the full scenario twice and compares the results with each other and with an independently specified final inventory.

Run `cargo test`, `cargo fmt --check`, and `cargo clippy --all-targets -- -D warnings`.

This pilot has no server, network access, persistent storage, external service, real recovery, dataset generation, or training eligibility. Restart models ownership transfer of an in-memory snapshot, not process persistence. The fixture is illustrative and does not establish production tool behavior.
