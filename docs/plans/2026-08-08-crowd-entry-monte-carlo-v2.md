# Crowd Entry Monte Carlo v2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Produce time-consistent, direction-aware Crowd Entry Monte Carlo v2 research probabilities without changing lifecycle or settlement policy.

**Architecture:** Keep input construction in `monte_carlo_input.rs` and simulation dynamics in `monte_carlo.rs`. Add only the data needed for five-second residuals and signed response, then version new results as v2 while retaining serde compatibility with v1 persisted estimates.

**Tech Stack:** Rust, serde, deterministic Monte Carlo, existing Cargo unit tests.

---

### Task 1: Five-second return aggregation

**Files:**
- Modify: `src/crowd_entry/monte_carlo_input.rs`

**Step 1: Write the failing test**

Add a test with multiple trades inside each five-second bucket. Assert that the built input contains returns between bucket closes, not one return per aggregate trade.

**Step 2: Run test to verify it fails**

Run: `cargo test --lib crowd_entry::monte_carlo_input::tests::residual_returns_match_five_second_simulation_steps -- --exact`

Expected: failure because residuals are still computed per trade.

**Step 3: Implement the minimal code**

Create a five-second close series from sorted valid trades and calculate log returns between consecutive bucket closes. Keep trade records unchanged for empirical size marks and require at least six five-second returns independently of the twenty-trade minimum.

**Step 4: Run test to verify it passes**

Run the focused test again and expect one passing test.

### Task 2: Signed absorption

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write the failing test**

Add a test comparing dominant buy flow with `+8 bps` and `-8 bps` price response. Assert the opposed case has higher absorption and lower permanent transmission.

**Step 2: Run test to verify it fails**

Run: `cargo test --lib crowd_entry::monte_carlo::tests::opposed_price_response_is_absorbed_not_transmitted -- --exact`

Expected: failure because the current absolute-value calculation treats both responses identically.

**Step 3: Implement the minimal code**

Calculate signed imbalance and signed alignment. Use aligned response magnitude for impact elasticity and classify opposed response as high absorption.

**Step 4: Run the focused test**

Expect the new test and existing absorption test to pass.

### Task 3: Permanent and transient impact

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write failing directional tests**

Assert strong persistent buy flow produces a material `p_up` above neutral, mirrored sell flow produces a material `p_up` below neutral, and balanced inputs remain near neutral.

**Step 2: Run tests to verify failure**

Run the named Monte Carlo tests and confirm the current transient-only equation fails the material-direction assertions.

**Step 3: Implement the minimal dynamics**

Split signed impact into an accumulated permanent component and a decaying transient state. Keep units in bps per five-second step and cap pathological inputs.

**Step 4: Run all Monte Carlo tests**

Run: `cargo test --lib crowd_entry::monte_carlo::tests`

Expected: all Monte Carlo tests pass.

### Task 4: Stable episode seed and v2 compatibility

**Files:**
- Modify: `src/crowd_entry/monte_carlo.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Modify: relevant recorder tests if exact version strings are asserted

**Step 1: Write failing tests**

Assert new results use `crowd_entry_order_flow_mc.v2`; assert a serialized v1 estimate remains readable; assert one lifecycle episode derives one simulation seed across adjacent observations.

**Step 2: Run tests to verify failure**

Run each focused test and confirm failures are due to the v1 version and observation-specific seed.

**Step 3: Implement compatibility and seed plumbing**

Version new estimates as v2 and pass an episode-stable seed into simulation without changing formal contract identity or settlement identity.

**Step 4: Run Crowd Entry tests**

Run: `cargo test --lib crowd_entry::`

Expected: all Crowd Entry tests pass.

### Task 5: Full verification

**Files:**
- Verify only

**Step 1: Check formatting**

Run: `cargo fmt --all -- --check`

**Step 2: Run complete tests**

Run: `cargo test --lib` with local loopback permission.

**Step 3: Build release**

Run: `cargo build --release`

**Step 4: Check repository scope**

Run: `git diff --check` and confirm only intended source/docs files changed. Leave `artifacts/risk_reports/` untouched.

**Step 5: Commit to main**

Commit the verified source changes with a focused message. Do not push unless requested.
