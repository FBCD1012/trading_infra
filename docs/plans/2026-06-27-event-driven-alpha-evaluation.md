# Event-Driven Alpha Evaluation Implementation Plan

> **For Codex:** Implement with test-driven development and verify the full Rust suite.

**Goal:** Reduce worst-case Alpha discovery delay from 5 seconds to roughly 500 milliseconds without increasing terminal noise.

**Architecture:** Liquidity `SnapshotUpdated` events trigger Alpha evaluation through a configurable 500ms debounce bucket. A 1-second timer remains as a fallback when the event stream is quiet. The event snapshot is reused for liquidity confirmation so the runtime does not block waiting for another HTTP snapshot.

**Tech Stack:** Rust, Tokio, existing liquidity NDJSON event stream, serde config.

---

### Task 1: Configurable evaluation cadence

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Test: `src/config.rs`

Add `alpha.evaluation_interval_ms` with a 500ms default and verify both default and sample config.

### Task 2: Event-driven scheduling

**Files:**
- Modify: `src/app/market_data.rs`
- Modify: `src/app/runtime.rs`
- Test: `src/app/tests.rs`

Use the configured interval for debounce keys. Trigger evaluation after applying each liquidity snapshot event. Change the periodic scan timer to a 1-second fallback.

### Task 3: Reuse the triggering snapshot

**Files:**
- Modify: `src/app/scan.rs`
- Test: `src/app/tests.rs`

Allow the scan path to accept the triggering liquidity snapshot. When an Alpha candidate matches, confirm it with that snapshot immediately instead of entering the five-second polling wait. Preserve the existing snapshot-link path for fallback scans.

### Task 4: Verification

Run focused runtime/config tests, `cargo fmt --check`, and `cargo test`. Restart the paper process and verify healthy sub-second liquidity with 500ms Alpha buckets.
