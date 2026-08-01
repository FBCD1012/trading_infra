# Unified Settlement Infrastructure Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace duplicated Paper, Research, and Markout settlement loops with one durable, traceable, idempotent settlement kernel while preserving every existing business output and strategy behavior.

**Architecture:** Add a generic `src/settlement/` infrastructure package backed by SQLite WAL. Business modules register opaque versioned tasks and adapters; the kernel consumes ordered AggTrades once, stores immutable evidence/results, and redelivers unacknowledged results until an idempotent business sink ACKs them. Migrate each lane through `legacy -> shadow -> kernel` ownership with row-level comparison before removing its old pending queue.

**Tech Stack:** Rust 2024, Tokio, Serde/JSON, rusqlite with bundled SQLite, Clap, existing CSV/storage helpers, cargo test.

---

## Implementation Rules

- Use `@superpowers:test-driven-development` for every task below.
- Use `@trading-system-engineering` throughout.
- Before claiming completion, use `@superpowers:verification-before-completion`.
- Keep every settlement lane in `legacy` mode by default until its shadow tests pass.
- Do not change Alpha selection, thresholds, payoff, price protocol, CSV schema, CSV
  path, terminal text, or research eligibility.
- Do not remove or overwrite existing pending JSON files. Archive them only after a
  lane has been switched to kernel ownership and recovery has been verified.
- The worktree is already dirty with unrelated user changes. Stage only the paths
  listed in the current task.

### Task 1: Add Settlement Configuration And Core Types

**Files:**
- Modify: `Cargo.toml`
- Modify: `Cargo.lock`
- Create: `src/config/settlement.rs`
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Create: `src/settlement/mod.rs`
- Create: `src/settlement/model.rs`
- Modify: `src/lib.rs`
- Modify: `src/config/tests.rs`
- Create: `tests/settlement_model.rs`

**Step 1: Write failing configuration tests**

Add tests that assert old configuration files default all lanes to legacy mode:

```rust
#[test]
fn settlement_defaults_are_compatibility_safe() {
    let config = Config::default();
    assert_eq!(config.settlement.database_path, "logs/settlement_control_v1.sqlite3");
    for lane in SettlementLane::ALL {
        assert_eq!(config.settlement.mode(lane), SettlementLaneMode::Legacy);
    }
}

#[test]
fn settlement_lane_modes_round_trip_yaml() {
    let yaml = r#"
database_path: logs/test.sqlite3
busy_timeout_ms: 5000
delivery_retry_base_ms: 100
delivery_retry_max_ms: 30000
lanes:
  ten_minute_pricing: shadow
"#;
    let parsed: SettlementConfig = serde_yaml::from_str(yaml).unwrap();
    assert_eq!(
        parsed.mode(SettlementLane::TenMinutePricing),
        SettlementLaneMode::Shadow
    );
}
```

Add model tests for stable namespaced IDs, valid state transitions, and rejection
of invalid prices/timestamps:

```rust
#[test]
fn task_ids_are_namespaced_and_stable() {
    assert_eq!(
        SettlementId::new(SettlementLane::AlphaPaper, "signal-7").unwrap().as_str(),
        "alpha_paper:signal-7"
    );
}

#[test]
fn acknowledged_cannot_transition_back_to_due() {
    assert!(!SettlementState::Acknowledged.can_transition_to(SettlementState::Due));
}
```

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test settlement_model
cargo test config::tests::settlement
```

Expected: FAIL because the settlement config and model do not exist.

**Step 3: Add SQLite and define configuration**

Run:

```bash
cargo add rusqlite --features bundled
```

Define:

```rust
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettlementLaneMode {
    Legacy,
    Shadow,
    Kernel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettlementLane {
    TenMinutePricing,
    PolyTwoLeg,
    CrossMarketProbability,
    AlphaContext,
    AlphaPaper,
    Microstructure,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettlementConfig {
    pub database_path: String,
    pub busy_timeout_ms: u64,
    pub delivery_retry_base_ms: u64,
    pub delivery_retry_max_ms: u64,
    pub lanes: SettlementLaneModes,
}
```

Use `#[serde(default)]` on `Config::settlement`. Default every lane to `Legacy`.
Add the same defaults to `config.yaml`.

**Step 4: Define the core model**

Create strongly typed values:

```rust
pub enum SettlementState {
    Registered,
    Armed,
    Due,
    Resolved,
    InvalidLate,
    Delivered,
    Acknowledged,
    RetryableError,
    Quarantined,
}

pub struct SettlementTaskDraft {
    pub settlement_id: SettlementId,
    pub trace_id: String,
    pub lane: SettlementLane,
    pub adapter_version: String,
    pub payload_version: String,
    pub payload_json: serde_json::Value,
    pub target_ts_ms: i64,
    pub max_lag_ms: i64,
    pub price_protocol: String,
    pub track_extrema: bool,
}

pub struct SettlementTrade {
    pub aggregate_trade_id: i64,
    pub event_ts_ms: i64,
    pub price: f64,
    pub source: String,
}

pub struct SettlementEvidence {
    pub settlement_id: SettlementId,
    pub aggregate_trade_id: i64,
    pub target_ts_ms: i64,
    pub actual_ts_ms: i64,
    pub price: f64,
    pub lag_ms: i64,
    pub timely: bool,
    pub high_price: Option<f64>,
    pub high_ts_ms: Option<i64>,
    pub low_price: Option<f64>,
    pub low_ts_ms: Option<i64>,
}
```

Implement explicit transition validation. Do not expose setters that can bypass
the transition table.

**Step 5: Run focused tests**

Run:

```bash
cargo test --test settlement_model
cargo test config::tests
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock config.yaml src/config.rs src/config/settlement.rs \
  src/config/tests.rs src/settlement/mod.rs src/settlement/model.rs src/lib.rs \
  tests/settlement_model.rs
git commit -m "feat: add settlement infrastructure model"
```

### Task 2: Implement The SQLite WAL Store

**Files:**
- Create: `src/settlement/store.rs`
- Create: `src/settlement/schema.rs`
- Modify: `src/settlement/mod.rs`
- Create: `tests/settlement_store.rs`

**Step 1: Write failing store tests**

Cover:

```rust
#[test]
fn duplicate_registration_returns_the_original_task() { /* same id, one row */ }

#[test]
fn conflicting_duplicate_registration_is_rejected() {
    /* same settlement_id but different target/payload must fail closed */
}

#[test]
fn task_result_and_trace_transition_commit_atomically() {
    /* inject a failure before commit and assert no partial result/trace exists */
}

#[test]
fn reopening_store_restores_nonterminal_and_unacked_work() { /* close/reopen */ }

#[test]
fn unsupported_schema_version_fails_startup() { /* no silent migration guess */ }
```

Use a unique temporary directory for every database test. Never share an
in-memory database between connections because restart behavior must be tested.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test settlement_store
```

Expected: FAIL because `SqliteSettlementStore` does not exist.

**Step 3: Create schema migration v1**

Create these tables with foreign keys and unique constraints:

```sql
CREATE TABLE settlement_tasks (
    settlement_id TEXT PRIMARY KEY,
    trace_id TEXT NOT NULL UNIQUE,
    lane TEXT NOT NULL,
    adapter_version TEXT NOT NULL,
    payload_version TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    target_ts_ms INTEGER NOT NULL,
    max_lag_ms INTEGER NOT NULL,
    price_protocol TEXT NOT NULL,
    track_extrema INTEGER NOT NULL,
    state TEXT NOT NULL,
    retry_count INTEGER NOT NULL DEFAULT 0,
    next_retry_ts_ms INTEGER,
    last_error TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX settlement_tasks_due
ON settlement_tasks(state, target_ts_ms);

CREATE TABLE settlement_price_paths (
    settlement_id TEXT PRIMARY KEY REFERENCES settlement_tasks(settlement_id),
    high_price REAL,
    high_ts_ms INTEGER,
    low_price REAL,
    low_ts_ms INTEGER
);

CREATE TABLE settlement_evidence (
    settlement_id TEXT PRIMARY KEY REFERENCES settlement_tasks(settlement_id),
    aggregate_trade_id INTEGER NOT NULL,
    source TEXT NOT NULL,
    target_ts_ms INTEGER NOT NULL,
    actual_ts_ms INTEGER NOT NULL,
    price REAL NOT NULL,
    lag_ms INTEGER NOT NULL,
    timely INTEGER NOT NULL,
    evidence_json TEXT NOT NULL
);

CREATE TABLE settlement_results (
    settlement_id TEXT PRIMARY KEY REFERENCES settlement_tasks(settlement_id),
    result_version TEXT NOT NULL,
    result_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    acknowledged_at_ms INTEGER
);

CREATE TABLE settlement_delivery_attempts (
    attempt_id INTEGER PRIMARY KEY AUTOINCREMENT,
    settlement_id TEXT NOT NULL REFERENCES settlement_tasks(settlement_id),
    attempted_at_ms INTEGER NOT NULL,
    succeeded INTEGER NOT NULL,
    error TEXT
);

CREATE TABLE settlement_trace_events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    settlement_id TEXT NOT NULL REFERENCES settlement_tasks(settlement_id),
    trace_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    from_state TEXT,
    to_state TEXT,
    event_ts_ms INTEGER NOT NULL,
    detail_json TEXT NOT NULL
);
```

Add `schema_migrations` and reserve a migration function for later versions.

**Step 4: Open the database defensively**

On open:

```rust
connection.pragma_update(None, "journal_mode", "WAL")?;
connection.pragma_update(None, "foreign_keys", "ON")?;
connection.busy_timeout(Duration::from_millis(config.busy_timeout_ms))?;
```

Run `PRAGMA quick_check` at startup and fail if it does not return `ok`.
Implement transaction-scoped methods for registration, price-path updates,
resolution, delivery attempts, ACK, retry, quarantine, trace lookup, health
counts, and recovery.

**Step 5: Run focused tests**

Run:

```bash
cargo test --test settlement_store
cargo fmt --check
```

Expected: PASS, including reopen/recovery tests.

**Step 6: Commit**

```bash
git add src/settlement/mod.rs src/settlement/store.rs \
  src/settlement/schema.rs tests/settlement_store.rs
git commit -m "feat: add durable settlement store"
```

### Task 3: Implement Registration, Price Paths, And Resolution

**Files:**
- Create: `src/settlement/engine.rs`
- Modify: `src/settlement/mod.rs`
- Create: `tests/settlement_engine.rs`

**Step 1: Write failing engine tests**

Add deterministic tests for:

```rust
#[test]
fn batch_is_sorted_by_event_time_then_trade_id() { /* shuffled input */ }

#[test]
fn first_post_boundary_trade_is_locked_once() {
    /* 599999 ignored; 600001 selected; 600002 cannot overwrite */
}

#[test]
fn equal_timestamp_uses_lowest_aggregate_trade_id_first() { /* stable evidence */ }

#[test]
fn late_trade_creates_invalid_late_evidence() { /* result excluded from metrics */ }

#[test]
fn duplicate_trade_batch_does_not_resolve_twice() { /* one evidence/result */ }

#[test]
fn tracked_extrema_include_only_prices_after_registration() { /* high/low/time */ }

#[test]
fn storage_failure_degrades_engine_and_rejects_new_registration() { /* no RAM fallback */ }
```

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test settlement_engine
```

Expected: FAIL because the engine does not exist.

**Step 3: Implement the minimal engine**

Expose:

```rust
pub struct SettlementKernel {
    store: SqliteSettlementStore,
    health: SettlementHealth,
}

impl SettlementKernel {
    pub fn register(&mut self, task: SettlementTaskDraft) -> Result<Registration>;

    pub fn observe_trades(
        &mut self,
        trades: impl IntoIterator<Item = SettlementTrade>,
    ) -> Result<Vec<ResolvedEvidence>>;
}
```

For each ordered trade:

1. reject nonfinite/nonpositive prices and invalid timestamps;
2. update extrema for tasks armed before the trade;
3. query tasks with `target_ts_ms <= trade.event_ts_ms`;
4. create immutable evidence from the first eligible trade;
5. atomically advance each task to `Resolved` or `InvalidLate`;
6. append trace events in the same transaction.

Do not calculate business outcomes in the engine.

**Step 4: Run focused tests**

Run:

```bash
cargo test --test settlement_engine
cargo test --test settlement_store
cargo fmt --check
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/settlement/mod.rs src/settlement/engine.rs \
  tests/settlement_engine.rs
git commit -m "feat: resolve settlement tasks from ordered trades"
```

### Task 4: Add Adapter Registry And Reliable Dispatcher

**Files:**
- Create: `src/settlement/adapter.rs`
- Create: `src/settlement/dispatcher.rs`
- Modify: `src/settlement/mod.rs`
- Create: `tests/settlement_dispatcher.rs`

**Step 1: Write failing dispatcher tests**

Create fake adapters and verify:

```rust
#[test]
fn resolver_output_is_persisted_before_delivery() { /* inspect DB in fake sink */ }

#[test]
fn failed_delivery_remains_unacknowledged_and_is_retried() { /* backoff */ }

#[test]
fn crash_after_sink_write_redelivers_without_duplicate_output() {
    /* sink records settlement_id, first ACK is interrupted, second call dedupes */
}

#[test]
fn missing_adapter_version_quarantines_task() { /* visible reason and trace */ }

#[test]
fn restart_redelivers_stored_result_without_re_resolving_payload() { /* immutable JSON */ }
```

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test settlement_dispatcher
```

Expected: FAIL because adapter/dispatcher APIs do not exist.

**Step 3: Define adapter contracts**

```rust
pub trait SettlementAdapter: Send {
    fn lane(&self) -> SettlementLane;
    fn adapter_version(&self) -> &'static str;
    fn result_version(&self) -> &'static str;

    fn resolve(
        &self,
        task: &StoredSettlementTask,
        evidence: &SettlementEvidence,
    ) -> anyhow::Result<serde_json::Value>;

    fn deliver(
        &mut self,
        result: &StoredSettlementResult,
    ) -> anyhow::Result<DeliveryReceipt>;
}

pub struct DeliveryReceipt {
    pub already_present: bool,
    pub notification: Option<String>,
}
```

`AdapterRegistry` is keyed by `(lane, adapter_version)`. Registration rejects
duplicate keys.

**Step 4: Implement dispatch semantics**

The dispatcher:

1. loads resolved evidence without a stored result;
2. calls the matching resolver;
3. persists immutable versioned `result_json`;
4. loads results without ACK whose retry time is due;
5. records a delivery attempt;
6. calls the adapter sink;
7. records ACK or schedules bounded exponential backoff;
8. returns successful notifications to the application.

Do not hold a SQLite transaction open while performing a CSV write.

**Step 5: Run focused tests**

Run:

```bash
cargo test --test settlement_dispatcher
cargo test --test settlement_engine
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/settlement/mod.rs src/settlement/adapter.rs \
  src/settlement/dispatcher.rs tests/settlement_dispatcher.rs
git commit -m "feat: dispatch settlement results reliably"
```

### Task 5: Add Durable Trace, Health, And CLI Query

**Files:**
- Create: `src/settlement/trace.rs`
- Create: `src/settlement/health.rs`
- Modify: `src/settlement/mod.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `tests/settlement_trace.rs`

**Step 1: Write failing query tests**

Test both ID forms:

```rust
#[test]
fn trace_query_accepts_settlement_or_trace_id() { /* same ordered timeline */ }

#[test]
fn trace_format_includes_price_lag_retry_and_ack() {
    let text = format_trace(&fixture());
    assert!(text.contains("first-post-boundary-agg-trade.v1"));
    assert!(text.contains("lag_ms=1"));
    assert!(text.contains("acknowledged"));
}
```

Add a Clap test:

```rust
#[test]
fn settlement_trace_cli_accepts_id_and_database_override() {
    let cli = Cli::try_parse_from([
        "trading_system",
        "settlement-trace",
        "--id",
        "alpha_paper:s1",
        "--database",
        "logs/test.sqlite3",
    ]).unwrap();
    assert!(matches!(cli.command, Command::SettlementTrace { .. }));
}
```

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test settlement_trace
cargo test main::tests::settlement_trace
```

Expected: FAIL because the trace query and command do not exist.

**Step 3: Implement query and formatting**

Add:

```text
trading_system settlement-trace \
  --id <settlement-id-or-trace-id> \
  [--config config.yaml] \
  [--database logs/settlement_control_v1.sqlite3] \
  [--json]
```

Text output must contain the task summary followed by trace events ordered by
database sequence. JSON output must serialize the same data without terminal
styling.

**Step 4: Implement health snapshot**

Return counts for:

```rust
pub struct SettlementHealth {
    pub pending: u64,
    pub overdue: u64,
    pub retryable_error: u64,
    pub quarantined: u64,
    pub unacknowledged: u64,
    pub degraded: bool,
}
```

Make the query read-only and safe while the runtime holds the WAL database open.

**Step 5: Run focused tests**

Run:

```bash
cargo test --test settlement_trace
cargo test main::tests
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/settlement/mod.rs src/settlement/trace.rs \
  src/settlement/health.rs src/main/cli.rs src/main/dispatch.rs \
  src/main/tests.rs tests/settlement_trace.rs
git commit -m "feat: query settlement lifecycle traces"
```

### Task 6: Centralize Trade Ingestion And Add Shadow Reconciliation

**Files:**
- Create: `src/settlement/shadow.rs`
- Modify: `src/settlement/schema.rs`
- Modify: `src/settlement/store.rs`
- Modify: `src/settlement/mod.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`
- Create: `src/app/tests/settlement_kernel.rs`
- Modify: `src/app/tests.rs`

**Step 1: Write failing application tests**

Verify:

```rust
#[test]
fn one_liquidity_snapshot_is_submitted_to_kernel_once() { /* no per-lane sorting */ }

#[test]
fn legacy_mode_never_allows_kernel_to_write_official_csv() { /* compatibility */ }

#[test]
fn shadow_mode_records_match_without_writing_official_csv() { /* shadow table */ }

#[test]
fn shadow_mismatch_records_field_level_diff() { /* price/outcome/lag/mfe/mae */ }
```

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test app::tests::settlement_kernel
```

Expected: FAIL because `App` has no settlement kernel.

**Step 3: Add the kernel to App bootstrap**

`App` owns one `SettlementKernel` and one `SettlementDispatcher`. Convert
`AggTradeSnapshot` to `SettlementTrade` at the `observe_liquidity_snapshot`
boundary, preserving event timestamp and aggregate trade id.

Feed the converted batch to the kernel exactly once before invoking compatibility
collectors. In `Legacy`, do not register kernel tasks. In `Shadow`, register and
resolve tasks but direct adapter results only to the shadow comparator. In
`Kernel`, disable that lane's legacy settlement loop and permit official
delivery.

**Step 4: Persist shadow comparisons**

Add:

```sql
CREATE TABLE settlement_shadow_comparisons (
    comparison_id INTEGER PRIMARY KEY AUTOINCREMENT,
    settlement_id TEXT NOT NULL,
    lane TEXT NOT NULL,
    compared_at_ms INTEGER NOT NULL,
    matched INTEGER NOT NULL,
    legacy_json TEXT NOT NULL,
    kernel_json TEXT NOT NULL,
    diff_json TEXT NOT NULL
);
```

Compare only the compatibility contract:
`settlement_id`, price, outcome, lag, MFE, and MAE.

**Step 5: Run focused tests**

Run:

```bash
cargo test app::tests::settlement_kernel
cargo test --test settlement_engine --test settlement_dispatcher
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/settlement src/app.rs src/app/bootstrap.rs \
  src/app/tests.rs src/app/tests/helpers.rs src/app/tests/settlement_kernel.rs
git commit -m "feat: route trades through settlement kernel"
```

### Task 7: Migrate Ten-Minute Pricing Through Shadow To Kernel

**Files:**
- Modify: `src/app/ten_minute_pricing.rs`
- Create: `src/app/ten_minute_pricing_settlement.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`
- Modify: `config.yaml`

**Step 1: Add failing compatibility tests**

Extend the existing module tests to run the same pending payload through the
legacy resolver and the new adapter:

```rust
#[test]
fn ten_minute_adapter_matches_legacy_win_loss_flat_and_late_rows() { /* exact fields */ }

#[test]
fn ten_minute_adapter_matches_legacy_mfe_and_mae() { /* exact formatting */ }

#[test]
fn ten_minute_kernel_restart_does_not_duplicate_csv_row() { /* append then no ACK */ }
```

Also keep the existing test proving `599_999` is ignored and `600_001` is
selected over `600_002`.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test app::ten_minute_pricing::tests
```

Expected: FAIL because the adapter does not exist.

**Step 3: Extract task payload and adapter**

Move only settlement-owned fields from `PendingTenMinutePricing` into a
serializable versioned payload. Keep sample capture and sample CSV writing in the
collector.

Register:

```rust
SettlementTaskDraft {
    settlement_id: SettlementId::new(
        SettlementLane::TenMinutePricing,
        settlement_id(&pending),
    )?,
    target_ts_ms: pending.target_settlement_ms,
    max_lag_ms: settings.max_markout_lag_ms,
    price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
    track_extrema: true,
    payload_version: "ten_minute_pricing_payload.v1".into(),
    adapter_version: "ten_minute_pricing_adapter.v1".into(),
    payload_json: serde_json::to_value(payload)?,
    ..
}
```

The adapter must reuse the existing markout field builder and header constant
rather than maintain a second CSV definition.

**Step 4: Wire lane ownership**

- `Legacy`: current pending JSON and `observe_agg_trades`.
- `Shadow`: current path writes official row; kernel adapter emits comparison
  value only.
- `Kernel`: task registration goes to the kernel; legacy pending insertion and
  settlement scan are disabled; adapter writes the unchanged CSV.

Do not delete pending JSON support yet.

**Step 5: Run focused tests**

Run:

```bash
cargo test app::ten_minute_pricing
cargo test --test settlement_dispatcher
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/app/ten_minute_pricing.rs \
  src/app/ten_minute_pricing_settlement.rs src/app.rs src/app/bootstrap.rs \
  src/app/tests/helpers.rs config.yaml
git commit -m "refactor: migrate ten minute settlements to kernel"
```

### Task 8: Migrate Polymarket Two-Leg Settlement

**Files:**
- Modify: `src/app/poly_two_leg_samples.rs`
- Create: `src/app/poly_two_leg_settlement.rs`
- Modify: `src/app/tests/poly_two_leg_samples.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`

**Step 1: Write failing compatibility tests**

Add tests for:

- exact existing markout row width and header;
- WIN, LOSS, FLAT, and `INVALID_LATE`;
- first post-boundary AggTrade;
- MFE/MAE;
- recorder failure followed by successful retry;
- duplicate result after ACK-window crash;
- shadow result match.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test app::tests::poly_two_leg_samples
```

Expected: FAIL because the two-leg adapter does not exist.

**Step 3: Extract and register the adapter**

Keep pair capture and probability channel construction in
`PolyTwoLegSampleCollector`. Move due-time scanning, extrema, pending persistence,
and settlement output to the kernel adapter.

Reuse `markout_fields`, `MARKOUT_HEADER`, `fixed_payoff_outcome`, and
`RuntimeRecorder::record_csv_row_confirmed` so the compatibility output remains
byte-equivalent.

**Step 4: Implement legacy/shadow/kernel ownership**

Use the same rules as Task 7. Kernel mode must not keep a parallel
`PendingPolyTwoLegSample` settlement queue.

**Step 5: Run focused tests**

Run:

```bash
cargo test app::tests::poly_two_leg_samples
cargo test --test poly_two_leg_replay --test poly_two_leg_report
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/app/poly_two_leg_samples.rs \
  src/app/poly_two_leg_settlement.rs src/app/tests/poly_two_leg_samples.rs \
  src/app.rs src/app/bootstrap.rs src/app/tests/helpers.rs
git commit -m "refactor: migrate two leg settlements to kernel"
```

### Task 9: Migrate Cross-Market Probability Settlement

**Files:**
- Modify: `src/app/cross_market_probability.rs`
- Create: `src/app/cross_market_probability_settlement.rs`
- Modify: `tests/cross_market_probability.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`

**Step 1: Write failing compatibility tests**

Compare legacy and adapter results for:

- UP and DOWN guidance;
- FLAT;
- timely and late;
- calibration/fair-history eligibility;
- exact CSV fields;
- exact terminal settlement message;
- restart and duplicate delivery.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test --test cross_market_probability
```

Expected: FAIL because the XPA adapter path is missing.

**Step 3: Separate registration from settlement**

Keep guidance construction, seen-cluster logic, and task payload creation in the
collector. Move price selection, pending recovery, and result delivery to the
kernel.

The adapter result must contain the immutable CSV row plus the small
post-acknowledgement domain event required to update consensus/fair histories.
Apply that event only once after ACK. On restart, reload histories from the
official CSV as today.

**Step 4: Add lane ownership and shadow comparison**

Preserve the existing `signals_csv_path` and pending path while in legacy/shadow
mode. Disable the old pending queue in kernel mode.

**Step 5: Run focused tests**

Run:

```bash
cargo test --test cross_market_probability
cargo test research::cross_market_probability
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/app/cross_market_probability.rs \
  src/app/cross_market_probability_settlement.rs \
  tests/cross_market_probability.rs src/app.rs src/app/bootstrap.rs \
  src/app/tests/helpers.rs
git commit -m "refactor: migrate cross market settlements to kernel"
```

### Task 10: Migrate Alpha Context Markouts

**Files:**
- Modify: `src/app/alpha_context_samples.rs`
- Create: `src/app/alpha_context_settlement.rs`
- Modify: `src/app/tests/microstructure_samples.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`

**Step 1: Write failing compatibility tests**

Cover:

- Long and Short directional markouts;
- unselected and shadow Alpha context;
- timely and late rows;
- MFE/MAE;
- storage retry and idempotent delivery;
- existing `ALPHA_CONTEXT_HEADER` and every field;
- shadow match.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test app::alpha_context_samples
cargo test app::tests::microstructure_samples
```

Expected: FAIL because no Alpha Context adapter exists.

**Step 3: Extract adapter without changing decision capture**

Keep `observe_decision`, stage metadata, feature snapshots, and signal dedup in
the business collector. Register one kernel task for each accepted context.
Reuse the current `append_settlement` row builder and storage retention behavior.

Kernel evidence replaces `update_excursion`, due scanning, late classification,
pending JSON persistence, and startup reconciliation in kernel mode.

**Step 4: Run focused tests**

Run:

```bash
cargo test app::alpha_context_samples app::tests::microstructure_samples
cargo test --test microstructure_research
cargo fmt --check
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/alpha_context_samples.rs \
  src/app/alpha_context_settlement.rs src/app/tests/microstructure_samples.rs \
  src/app.rs src/app/bootstrap.rs src/app/tests/helpers.rs
git commit -m "refactor: migrate alpha context settlements to kernel"
```

### Task 11: Migrate Alpha Paper Settlements

**Files:**
- Modify: `src/app/paper.rs`
- Modify: `src/app/paper_csv.rs`
- Create: `src/app/paper_settlement.rs`
- Modify: `src/app/tests/paper.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`

**Step 1: Write failing compatibility tests**

Extend Paper tests to compare:

- Long/Short WIN and LOSS;
- FLAT payoff;
- `INVALID_LATE`;
- loss category;
- MFE/MAE and their timestamps;
- cumulative sample/win/win-rate fields;
- exact terminal message;
- CSV append failure and retry;
- crash after CSV write but before ACK;
- shadow comparison.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test app::tests::paper
```

Expected: FAIL because the Paper adapter is not registered.

**Step 3: Split Paper registration from infrastructure**

`register_alpha_paper_sample` constructs the existing rich payload and registers
it with the kernel. Keep Alpha selection and Paper registration blockers
unchanged.

Move settlement price selection, extrema, lag, pending persistence, retry, and
reconciliation into the kernel path. The adapter reuses
`alpha_paper_outcome`, `classify_alpha_paper_loss`,
`AlphaPaperSettlementCsvRow`, and the existing terminal formatter.

Store cumulative counters in a deterministic post-ACK domain state or derive
them from the existing CSV before delivery. Add a test proving restart does not
reset the next cumulative values.

**Step 4: Preserve rollback**

Legacy/shadow modes keep `PendingAlphaPaperSettlement` and its JSON file.
Kernel mode stops writing that file. Do not archive it until Task 13.

**Step 5: Run focused tests**

Run:

```bash
cargo test app::tests::paper
cargo test risk_report daily_report
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/app/paper.rs src/app/paper_csv.rs \
  src/app/paper_settlement.rs src/app/tests/paper.rs src/app.rs \
  src/app/bootstrap.rs src/app/tests/helpers.rs
git commit -m "refactor: migrate paper settlements to kernel"
```

### Task 12: Migrate Multi-Horizon Microstructure Markouts

**Files:**
- Modify: `src/app/microstructure_samples.rs`
- Modify: `src/app/microstructure_samples/pending.rs`
- Modify: `src/app/microstructure_samples/rows.rs`
- Modify: `src/app/microstructure_samples/csv.rs`
- Create: `src/app/microstructure_settlement.rs`
- Modify: `src/app/tests/microstructure_samples.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/tests/helpers.rs`

**Step 1: Write failing multi-horizon tests**

Cover:

```rust
#[test]
fn each_sample_registers_one_task_per_configured_horizon() { /* 30/60/180/600 */ }

#[test]
fn one_horizon_can_ack_while_later_horizons_remain_pending() { /* independence */ }

#[test]
fn legacy_and_kernel_rows_are_identical_for_all_horizons() { /* full CSV */ }

#[test]
fn late_horizon_is_invalid_without_turning_into_a_loss() { /* SLO remains */ }

#[test]
fn restart_restores_each_horizon_once() { /* no next_horizon_index ambiguity */ }
```

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test app::tests::microstructure_samples
```

Expected: FAIL because horizons are still stored in one pending queue record.

**Step 3: Register independent tasks**

Use `microstructure:<observation_id>:<horizon_sec>` as the stable key. The
payload contains the original sample facts; the target is
`sample_ts_ms + horizon_sec * 1000`.

Reuse `MicrostructureMarkoutRow` and `append_microstructure_markout_csv`.
Preserve current role fields, directional/reversal bps, CSV schema, retention,
and SLO observations.

**Step 4: Wire ownership and remove checkpoint work in kernel mode**

Legacy/shadow keep the existing checkpoint queue. Kernel mode no longer mutates
`next_horizon_index` or writes the pending markout JSON. Recovery comes only from
SQLite.

**Step 5: Run focused tests**

Run:

```bash
cargo test app::tests::microstructure_samples
cargo test --test microstructure_research --test microstructure_freeze
cargo fmt --check
```

Expected: PASS.

**Step 6: Commit**

```bash
git add src/app/microstructure_samples.rs \
  src/app/microstructure_samples/pending.rs \
  src/app/microstructure_samples/rows.rs src/app/microstructure_samples/csv.rs \
  src/app/microstructure_settlement.rs src/app/tests/microstructure_samples.rs \
  src/app.rs src/app/bootstrap.rs src/app/tests/helpers.rs
git commit -m "refactor: migrate microstructure markouts to kernel"
```

### Task 13: Add Operational Reporting And Controlled Legacy Archival

**Files:**
- Modify: `src/daily_report.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/governance_risk_slo_replay.rs`
- Create: `src/settlement/archive.rs`
- Create: `tests/settlement_archive.rs`
- Modify: `README.md`
- Modify: `docs/trading-system-architecture.mmd`

**Step 1: Write failing report and archive tests**

Require daily output to include:

```text
pending=<n> overdue=<n> retry=<n> quarantined=<n> unacked=<n> degraded=<bool>
```

Archive tests must prove:

- only known legacy pending files are selected;
- files are copied into `artifacts/runtime_resets/<run_id>/`;
- the `.tar.gz` is readable before originals are removed;
- a failed archive leaves originals untouched;
- no broad directory or glob is accepted.

**Step 2: Run tests to verify they fail**

Run:

```bash
cargo test settlement_archive daily_report
cargo test --test governance_risk_slo_replay
```

Expected: FAIL because reporting still reads only the Alpha Paper pending JSON.

**Step 3: Switch daily reporting to the kernel store**

Read health counts from the configured settlement database. During migration,
include a clearly labeled legacy pending count when any lane remains in legacy
or shadow mode.

Add degraded, quarantine, and unacknowledged warnings.

**Step 4: Archive migrated pending files safely**

Archive only the explicit pending paths for lanes in kernel mode. Create and
verify the compressed artifact before deleting or renaming originals. Print the
artifact path and record a trace/ops event.

Do not archive a lane in legacy or shadow mode.

**Step 5: Update operator documentation**

Document:

- the database path and WAL files;
- lane modes;
- trace query examples;
- shadow mismatch inspection;
- rollback procedure;
- backup requirements;
- safe legacy pending archival.

**Step 6: Run focused tests**

Run:

```bash
cargo test settlement_archive daily_report
cargo test --test governance_risk_slo_replay
cargo fmt --check
```

Expected: PASS.

**Step 7: Commit**

```bash
git add src/daily_report.rs src/main/dispatch.rs src/main/tests.rs \
  tests/governance_risk_slo_replay.rs src/settlement/archive.rs \
  tests/settlement_archive.rs README.md docs/trading-system-architecture.mmd
git commit -m "feat: operate and report settlement infrastructure"
```

### Task 14: Prove Compatibility And Complete Kernel Cutover

**Files:**
- Modify: `config.yaml`
- Modify: `src/app.rs`
- Modify: settlement-related files under `src/app/`
- Modify: `tests/governance_risk_slo_replay.rs`
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/start_services.sh`
- Create: `tests/settlement_end_to_end.rs`
- Create: `docs/operations/settlement-kernel.md`

**Step 1: Write the end-to-end acceptance test**

Build one deterministic AggTrade fixture that exercises all six lanes. Run:

1. legacy ownership and capture official compatibility rows;
2. shadow ownership and assert every comparison matches;
3. kernel ownership and capture official compatibility rows;
4. restart before due;
5. restart after resolution but before ACK;
6. replay duplicate and out-of-order trades.

Assert:

- rows are equivalent by parsed field values;
- no `settlement_id` is duplicated;
- first post-boundary evidence is identical;
- all traces end in `Acknowledged` or expected `InvalidLate`;
- health counts return to zero except intentional quarantine fixtures;
- no Alpha decision field changes.

**Step 2: Run the test to verify incomplete cutover fails**

Run:

```bash
cargo test --test settlement_end_to_end -- --nocapture
```

Expected: FAIL until every lane uses the shared kernel path in kernel mode.

**Step 3: Remove duplicate runtime fan-out**

In kernel mode, `App::observe_liquidity_snapshot` must convert and submit
AggTrades once. Remove per-lane `observe_agg_trades` settlement calls from the
kernel path. Retain them only behind explicit legacy/shadow ownership until the
operator changes a lane.

Do not remove task registration, sample capture, business result formatting, or
rollback switches.

**Step 4: Make service scripts expose the control plane**

Startup output must print:

- settlement database path;
- each lane ownership mode;
- WAL/open health;
- pending, retry, quarantine, and unacked counts;
- trace CLI example.

Do not change process topology or add an external service.

**Step 5: Run focused acceptance**

Run:

```bash
cargo test --test settlement_end_to_end -- --nocapture
cargo test app::tests::paper app::tests::microstructure_samples
cargo test --test cross_market_probability --test poly_two_leg_replay \
  --test poly_two_leg_report --test microstructure_research
```

Expected: PASS.

**Step 6: Run full verification**

Run:

```bash
cargo fmt --check
cargo test
```

Expected: both commands exit successfully with zero failing tests.

Confirm the final diff contains no strategy threshold, Alpha registry, payoff,
or unrelated display changes.

**Step 7: Commit**

```bash
git add config.yaml src/app.rs src/app src/settlement \
  tests/settlement_end_to_end.rs tests/governance_risk_slo_replay.rs \
  tests/start_services_script.rs scripts/start_services.sh \
  docs/operations/settlement-kernel.md
git commit -m "refactor: complete unified settlement kernel cutover"
```

## Completion Checklist

- [ ] Every lane defaults to `legacy`; operator cutover is explicit.
- [ ] SQLite runs in WAL mode and passes startup integrity checks.
- [ ] A duplicate `settlement_id` cannot create a second task or result.
- [ ] First-post-boundary AggTrade selection is deterministic.
- [ ] Late observations produce `INVALID_LATE`, never a synthetic loss.
- [ ] Stored results are immutable and redelivered without re-resolution.
- [ ] Every business CSV sink deduplicates by `settlement_id` before ACK.
- [ ] `settlement-trace --id` shows registration through ACK.
- [ ] Daily reporting exposes pending, overdue, retry, quarantine, unacked, and
      degraded states.
- [ ] Shadow comparisons pass before each lane is changed to kernel ownership.
- [ ] Existing CSV paths, schemas, messages, and statistics remain compatible.
- [ ] Live Alpha and strategy behavior are unchanged.
- [ ] Legacy pending files are archived and verified before removal.
- [ ] `cargo fmt --check` and `cargo test` pass.
