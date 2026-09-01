# Ten-minute Joint Live Recovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Stop stale upstream files from creating fake joint windows and provide one minimal supervised launcher for a Liquidity-backed pricing source, live M2/M3, raw Path Risk V2, and the joint shadow.

**Architecture:** Keep the existing consumer-only launcher isolated. Add a runtime admission result that distinguishes genuine window lifecycle progress from globally stale upstream state, and add a separate shell coordinator that owns or reuses only the minimum producers. Preserve persisted schemas and historical invalid events; change live/sample presentation rather than rewriting evidence.

**Tech Stack:** Rust, serde JSON state, existing OOS lifecycle and process-lock infrastructure, Bash supervisors, Cargo integration tests.

## Implementation status

- [x] Tasks 1–3: stale upstream admission, freshness rendering, and audit-only stale-window isolation.
- [x] Task 4: Liquidity exposes model-neutral ten-minute facts as an additive optional payload.
- [x] Task 5: independent pricing and microstructure source with the existing V4/V3 ledgers and isolated Settlement Kernel database.
- [x] Task 6: bounded minimal supervisor for Liquidity, pricing source, M2/M3, raw Path Risk V2, and the consumer-only joint shadow.
- [x] Task 7: release-build and bounded causal dry-run verification.

Milestone commit for Tasks 4–6: `1950991` (`feat: supervise minimal joint shadow pipeline`).
Verification: workspace tests passed, release binaries built, and a copied stale-state dry-run
returned `等待上游` without creating output or mutating either upstream state.

---

### Task 1: Reject globally stale upstream state before window admission

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/runtime.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/mod.rs`
- Test: `tests/ten_minute_joint_shadow_runtime.rs`

**Step 1: Write the failing tests**

Add tests that create valid canonical M2 and Path state files whose `updated_at_ms` values exceed `source_state_stale_after_ms`, call `update_joint_shadow_from_dirs`, and assert:

```rust
assert_eq!(update.progress, JointShadowProgressV1::UpstreamStale { /* exact ages */ });
assert!(update.state.events.is_empty());
assert_eq!(update.changed_windows, 0);
assert_eq!(update.added_settlements, 0);
```

Persist a pre-existing state first, capture its bytes, poll twice with stale sources, and assert the bytes and modification time do not change.

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test --test ten_minute_joint_shadow_runtime stale_upstream -- --nocapture
```

Expected: compilation fails because `JointShadowProgressV1` and `progress` do not exist, or the state gains an invalid current-window event.

**Step 3: Implement the minimum admission result**

Add a non-persisted return contract:

```rust
pub enum JointShadowProgressV1 {
    Updated,
    NoChange,
    UpstreamStale {
        m2_age_ms: i64,
        path_age_ms: i64,
        stale_after_ms: i64,
    },
}
```

Load and validate both upstream files, calculate non-negative ages, and return `UpstreamStale` before creating the output directory, acquiring the output lock, initializing state, admitting a current window, or persisting artifacts. If an existing joint state is present, load it read-only for reporting; otherwise create an in-memory empty state bound to the upstream identities without publishing it.

Do not change `join_upstream_states`: it still validates per-window evidence when global sources are fresh.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test --test ten_minute_joint_shadow_runtime
cargo test --test ten_minute_joint_shadow_input
```

Expected: all tests pass and stale polling is byte-idempotent.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_shadow/runtime.rs \
  crates/trading-research/src/ten_minute_joint_shadow/mod.rs \
  tests/ten_minute_joint_shadow_runtime.rs
git commit -m "fix: reject stale joint shadow inputs"
```

### Task 2: Render source freshness without replaying the last invalid event

**Files:**
- Modify: `crates/trading-research/src/bin/ten_minute_joint_shadow.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/runtime.rs`
- Test: `tests/ten_minute_joint_shadow_runtime.rs`

**Step 1: Write the failing renderer test**

Add a pure renderer test for an `UpstreamStale` progress result. Require one stable line containing both source ages and the configured limit, and require that repeated identical results do not imply a new window/sample.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_joint_shadow_runtime renders_stale_source_ages -- --nocapture
```

Expected: FAIL because the stale progress renderer is missing.

**Step 3: Implement minimal output behavior**

Render:

```text
[等待上游] M2/M3 age=... · PathRisk age=... · limit=... · 未新增窗口
```

Only render event lifecycle lines when `progress` is `Updated` or a fresh state actually changes. Replace the ambiguous count label with audit-aware labels:

```text
[累计] 审计窗口=N · 有效完整=C · 已结算=S · 历史陈旧无效=I · 联合概率=未训练
```

Do not claim `联合概率=无` is a failed calculation; state that it is not trained in V1.

**Step 4: Run tests and verify GREEN**

```bash
cargo test --test ten_minute_joint_shadow_runtime
cargo test --bin ten_minute_joint_shadow
```

**Step 5: Commit**

```bash
git add crates/trading-research/src/bin/ten_minute_joint_shadow.rs \
  crates/trading-research/src/ten_minute_joint_shadow/runtime.rs \
  tests/ten_minute_joint_shadow_runtime.rs
git commit -m "fix: report joint upstream freshness"
```

### Task 3: Exclude historical stale-invalid windows from sample presentation

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/report.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/runtime.rs`
- Test: `tests/ten_minute_joint_shadow_report.rs`

**Step 1: Write the failing report test**

Build a state containing one legacy event with `StaleInput`, one fresh awaiting event, and one complete settled event. Assert a new in-memory summary helper returns:

```rust
assert_eq!(summary.audit_windows, 3);
assert_eq!(summary.stale_invalid_windows, 1);
assert_eq!(summary.admitted_windows, 2);
assert_eq!(summary.complete_windows, 1);
```

Also assert the serialized `JointShadowReportV1` schema remains unchanged and old state/report fixtures still load.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_joint_shadow_report stale_invalid -- --nocapture
```

Expected: FAIL because the summary helper does not exist.

**Step 3: Implement summary-only isolation**

Add a non-persisted `JointShadowAuditSummaryV1` used by the CLI. Classify any event containing `InputReasonV1::StaleInput` as historical stale-invalid. Keep `JointShadowReportV1.total_windows` and every persisted field unchanged for compatibility; probability and path metrics already require settled observations and must continue to ignore events without inputs.

**Step 4: Run and verify GREEN**

```bash
cargo test --test ten_minute_joint_shadow_report
cargo test --test ten_minute_joint_shadow_persistence
```

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_shadow/report.rs \
  crates/trading-research/src/ten_minute_joint_shadow/runtime.rs \
  tests/ten_minute_joint_shadow_report.rs
git commit -m "fix: isolate stale joint audit windows"
```

### Task 4: Expose model-neutral ten-minute facts from Liquidity

**Files:**
- Modify: `crates/trading-core/src/liquidity_service.rs`
- Modify: `crates/trading-core/src/liquidity_engine.rs`
- Modify: `crates/trading-runtime/src/liquidity_engine_snapshot.rs`
- Modify: affected Liquidity snapshot fixtures
- Test: `tests/ten_minute_pricing_source.rs`

**Steps:**

1. Add a failing test requiring an additive optional ten-minute fact payload and stable old-snapshot deserialization.
2. Extract/reuse the existing base-feature calculation so Liquidity derives facts from its own futures candle history and live window without model probability.
3. Populate the optional payload only when causal window state is available; preserve explicit blockers when it is not ready.
4. Verify fixed-snapshot parity for strike, distance, returns, remaining volatility, and timestamps.
5. Commit as `feat: expose liquidity ten-minute facts`.

### Task 5: Extract an independent research pricing source

**Files:**
- Refactor: `crates/trading-runtime/src/app/ten_minute_pricing.rs`
- Refactor: `crates/trading-runtime/src/app/microstructure_samples.rs`
- Create: `crates/trading-runtime/src/ten_minute_pricing_source.rs`
- Modify: runtime command routing
- Create: focused integration tests

**Steps:**

1. Add failing tests proving a fixed Liquidity snapshot writes the existing pricing and microstructure headers and registers a markout without App construction.
2. Move the collectors behind reusable runtime APIs while retaining existing App adapters.
3. Implement a research-only polling/event loop that consumes Liquidity snapshots, feeds recent aggregate trades to Settlement Kernel, dispatches due results, and writes the existing V4 files.
4. Add a runtime command that exposes only configuration, endpoint, interval, and output overrides; it must contain no strategy activation path.
5. Verify full-App and independent-source parity for M2-Z/M3-distance inputs and settlement output.
6. Commit as `feat: add independent pricing sample source`.

### Task 6: Add the minimal supervised joint-live launcher

**Files:**
- Create: `scripts/start_ten_minute_joint_live.sh`
- Create: `scripts/tests/test_ten_minute_joint_live_launcher.sh`
- Modify: `scripts/tests/test_ten_minute_joint_shadow_launcher.sh`

**Step 1: Write failing launcher tests**

Create fixture binaries and scripts that record invocations and expose controlled liveness. Verify:

- The existing consumer-only launcher still never starts upstream producers.
- The new launcher validates all paths before spawning.
- It starts or reuses only Liquidity, the independent pricing source, M2/M3 shadow, raw Path Risk V2, and joint shadow.
- Its command text contains no App `run`, Polymarket, Crowd Entry, settlement, or formal-trade entry point.
- It forwards canonical runtime directories exactly once.
- Ctrl-C stops only owned fixture children.
- A reused fixture producer remains alive.
- Dead/stale upstream recovery is bounded and failure stops the joint child.

**Step 2: Run and verify RED**

```bash
bash scripts/tests/test_ten_minute_joint_live_launcher.sh
```

Expected: FAIL because `scripts/start_ten_minute_joint_live.sh` does not exist.

**Step 3: Implement the coordinator**

Use `scripts/lib/process_tree.sh` and the existing ownership conventions. Accept explicit options for configuration, bind address, binaries, sample/tape/model paths, canonical M2 and Path output directories, joint output directory, intervals, freshness limits, startup grace, health-failure limit, and bounded restart count.

The coordinator must:

1. Reuse a healthy Liquidity listener or start `trading_system liquidity-serve` as an owned child.
2. Start the independent pricing source against the same Liquidity listener and canonical V4 research files.
3. Start the existing M2/M3 live-shadow launcher against the canonical M2 output directory.
4. Start the existing raw Path Risk V2 launcher, allowing it to reuse the same Liquidity listener.
5. Wait for both state files to become fresh before starting the consumer-only joint launcher.
6. Monitor child liveness and file freshness; recover within the configured bound or stop clearly.
7. Drain and stop only owned children on signals.

No build commands belong in the long-running launcher.

**Step 4: Run launcher tests and shell validation**

```bash
bash -n scripts/start_ten_minute_joint_live.sh
bash scripts/tests/test_ten_minute_joint_shadow_launcher.sh
bash scripts/tests/test_ten_minute_joint_live_launcher.sh
```

Expected: all pass.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_joint_live.sh \
  scripts/tests/test_ten_minute_joint_live_launcher.sh \
  scripts/tests/test_ten_minute_joint_shadow_launcher.sh
git commit -m "feat: supervise minimal joint shadow pipeline"
```

### Task 7: Full regression, release build, and causal dry-run validation

**Files:**
- Modify only if verification exposes a scoped defect.

**Step 1: Run formatting and focused regressions**

```bash
cargo fmt --check
cargo test --test ten_minute_joint_shadow_contract
cargo test --test ten_minute_joint_shadow_input
cargo test --test ten_minute_joint_shadow_lifecycle
cargo test --test ten_minute_joint_shadow_persistence
cargo test --test ten_minute_joint_shadow_report
cargo test --test ten_minute_joint_shadow_runtime
bash scripts/tests/test_ten_minute_joint_shadow_launcher.sh
bash scripts/tests/test_ten_minute_joint_live_launcher.sh
```

Expected: zero failures.

**Step 2: Run affected workspace checks**

```bash
cargo check --workspace --all-targets
cargo test --test architecture_boundaries
cargo build --release --bin trading_system --bin trading_research --bin ten_minute_joint_shadow
```

Expected: zero failures and all three release binaries present.

**Step 3: Run a bounded research-only dry-run**

Start the coordinator with a dedicated temporary joint output directory while reusing canonical producer data. Verify that stale startup does not create an event, recovery admits only the next causally eligible window, and no formal trading/settlement process appears. Do not delete or rewrite canonical logs.

**Step 4: Audit changes**

```bash
git status --short
git diff --check HEAD~4..HEAD
git log -5 --oneline
```

Confirm only planned code, tests, scripts, and docs changed; research assets remain untracked and untouched.

**Step 5: Commit any verification-only correction separately**

If no correction is required, do not create an empty commit.
