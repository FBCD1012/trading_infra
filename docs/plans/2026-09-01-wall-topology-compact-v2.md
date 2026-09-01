# Wall Topology Compact V2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Persist every one-second Wall V2 topology exactly while reducing compressed daily storage below 600 MiB.

**Architecture:** Add a persistence-only columnar `wall_topology.v2` codec in `trading-infra`, keep runtime/API structures unchanged, and route new topology records through an appendable compressed hourly writer. A compatibility facade reads both historical V1 and new V2 partitions into the same decoded observation.

**Tech Stack:** Rust, serde/serde_json, CSV compatibility, streaming compression, SHA-256 manifests, Cargo tests.

---

### Task 1: Freeze the compact topology contract

**Files:**
- Create: `crates/trading-infra/src/liquidity_wall_topology_v2.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/src/liquidity_wall_topology_v2.rs`

**Steps:**

1. Write failing tests defining the envelope, parallel segment columns, boundary-reason bit masks, exact segment order, and V1-to-V2-to-runtime round trip.
2. Run `cargo test -p trading-infra liquidity_wall_topology_v2 --lib` and confirm missing codec failures.
3. Implement the minimal typed V2 encoder/decoder with equal-length, finite-value, mask, order, and side validation.
4. Add bit-exact floating-point round-trip tests using `to_bits()` comparisons.
5. Run the focused tests and commit as `feat: add compact wall topology codec`.

### Task 2: Add an appendable compressed staging format

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Test: `crates/trading-infra/src/liquidity_wall_storage.rs`

**Steps:**

1. Write failing tests for multiple compressed records, same-hour restart append, truncated-tail recovery, and complete-record iteration.
2. Confirm failures with `cargo test -p trading-infra liquidity_wall_storage --lib`.
3. Implement a framed compressed record stream whose record header contains logical length and checksum, allowing recovery to the last complete frame.
4. Preserve asynchronous `try_send` behavior and existing low-disk pause semantics.
5. Run focused storage tests and commit as `feat: stream compact wall topology partitions`.

### Task 3: Publish immutable V2 hourly partitions

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Test: `crates/trading-infra/src/liquidity_wall_storage.rs`

**Steps:**

1. Write failing tests for atomic publication, row/time audit, logical checksum, compressed checksum, restart after data rename, and immutable conflict rejection.
2. Extend the manifest with explicit storage schema and compression metadata without changing V1 manifest decoding.
3. Implement V2 finalization and recovery, leaving lifecycle V2 and raw tape writers untouched.
4. Verify old V1 fixture recovery still passes.
5. Commit as `feat: publish compact topology manifests`.

### Task 4: Switch new runtime topology writes to V2

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Test: `crates/trading-runtime/tests/liquidity_wall_v2_replay.rs`
- Test: `tests/ten_minute_joint_wall_collection.rs`

**Steps:**

1. Write a failing fixed-replay test proving persisted V2 decode equals the existing API topology and wall/lifecycle outputs.
2. Change only `try_record_topology` to accept the typed compact observation and write `wall_topology.v2`; keep API snapshot construction unchanged.
3. Verify one-second sampling, lifecycle files, joint compact tape, and non-blocking queue behavior remain unchanged.
4. Run replay and joint wall collection tests.
5. Commit as `feat: write compact wall topology v2`.

### Task 5: Provide V1/V2 audit compatibility

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_topology_v2.rs`
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Test: `crates/trading-infra/src/liquidity_wall_topology_v2.rs`

**Steps:**

1. Add failing tests that load historical V1 CSV/GZip and V2 framed partitions through one iterator.
2. Implement manifest/schema detection and normalize both formats to the same decoded topology observation.
3. Verify corrupt, mixed, and unknown protocols fail closed with the artifact path in the error.
4. Commit as `feat: read wall topology v1 and v2`.

### Task 6: Add storage observability and size gate

**Files:**
- Modify: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Modify: `crates/trading-core/src/liquidity_wall_v2.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Test: `crates/trading-infra/src/liquidity_wall_storage.rs`
- Test: `crates/trading-core/tests/liquidity_wall_v2_contract.rs`

**Steps:**

1. Write failing tests for logical bytes, compressed bytes, compression ratio, and stable health serialization defaults.
2. Add diagnostic-only recorder fields; do not feed them to models or wall decisions.
3. Add a representative live-sample projection test requiring no more than 600 MiB/day at one row per second.
4. Commit as `feat: expose compact topology storage health`.

### Task 7: Full verification and runtime acceptance

**Files:**
- Modify only if verification exposes an in-scope defect.

**Steps:**

1. Run `cargo fmt --all -- --check` and `git diff --check`.
2. Run `cargo check --workspace --all-targets`.
3. Run `cargo test --workspace --all-targets` with local loopback permission.
4. Run `cargo run --release -p trading-runtime --example liquidity_wall_v2_benchmark`; require P95 below 10 ms and P99 below 25 ms.
5. Gracefully stop the current research pipeline, build release binaries, and restart `scripts/start_ten_minute_joint_probability_live.sh`.
6. Observe at least five minutes: API topology unchanged, V2 partition growing, lifecycle events valid, no queue drops, no persistence error, and projected compressed storage at most 600 MiB/day.
7. Commit any verification-only fixtures/report and prepare the branch for local main merge.

