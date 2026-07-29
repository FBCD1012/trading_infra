# Compact Runtime Heartbeat Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep the one-minute terminal heartbeat visible while fitting healthy runtime state, all three freshness ages, and simple Poly lifecycle state into one compact line.

**Architecture:** Keep ownership in the display/runtime layer. `format_strategy_heartbeat_cn` will emit the compact core and conditional diagnostics; a small display helper will merge only the exact simple Poly rollover state into that line, while runtime keeps detailed Poly and crowding events on separate lines.

**Tech Stack:** Rust, Tokio runtime, Chrono, existing terminal styling and unit-test modules.

---

### Task 1: Specify compact heartbeat behavior with failing tests

**Files:**
- Modify: `src/app/tests/display.rs:80-280`
- Modify: `src/app/tests/helpers.rs:15-30`

**Step 1: Replace verbose healthy-heartbeat assertions**

Update `heartbeat_cn_reports_live_status_without_legacy_scan_hint` to assert the compact fields:

```rust
assert!(text.contains("[保活]"));
assert!(text.contains("W2/10"));
assert!(text.contains("BTC 63700.0"));
assert!(text.contains("背景 震荡50·区间"));
assert!(text.contains("10m 等待首次评估"));
assert!(text.contains("Alpha —"));
assert!(text.contains("数据 OK"));
assert!(text.contains("age K246ms/P0ms/L无"));
```

Also assert that the removed verbose labels are absent: `策略运行中`, `实时Alpha`, `当前价=`, `价格源=`, `K线背景=`, `背景偏向=`, `Alpha数据=`, `K线age=`, `价格age=`, and `盘口age=`.

**Step 2: Update decision and health assertions**

Require compact decision state such as `10m 下行趋势·偏空`, compact Alpha state such as `Alpha R2S-HQ·偏空`, and conditional diagnostics:

```rust
assert!(text.contains("异常 OI过期"));
assert!(text.contains("源 不可用"));
assert!(text.contains("预热 合约1m 20/99, 现货1m 40/60, 预计约79分钟"));
```

Healthy `AggTradeLast` must not emit a source token. Every case must still contain `age K.../P.../L...`.

**Step 3: Add simple/detailed Poly composition tests**

Export a new helper through `src/app/tests/helpers.rs`, then add tests equivalent to:

```rust
let compact = append_polymarket_status_cn("[保活] core".into(), "[Poly] 状态=等待换期");
assert_eq!(compact, "[保活] core | Poly 换期");

let detailed = append_polymarket_status_cn(
    "[保活] core".into(),
    "[Poly] 5m 最可能=Up 63.5% 状态=实时",
);
assert_eq!(detailed, "[保活] core\n[Poly] 5m 最可能=Up 63.5% 状态=实时");
```

**Step 4: Run focused tests and verify red**

Run:

```bash
cargo test app::tests::display -- --nocapture
```

Expected: FAIL because the formatter still emits verbose labels and the Poly composition helper does not exist.

### Task 2: Implement the compact display formatter

**Files:**
- Modify: `src/app/display.rs:50-185`

**Step 1: Add compact label helpers**

Add private helpers that map data health to `OK`, `预热`, `降级`, or `过期`; format direction without repeated `偏向=` prose; and produce the fixed `age K.../P.../L...` token using the existing `format_age_ms` function.

**Step 2: Rewrite only the heartbeat string**

Build the healthy line in this order:

```text
[保活] TIME | Wn/10 | BTC PRICE | 背景 REGIME·DIRECTION | 10m DECISION·DIRECTION | Alpha RULE·DIRECTION | 数据 HEALTH | age K.../P.../L...
```

Use `Alpha —` and `10m 等待首次评估` when no evaluated Alpha/decision exists. Keep one decimal place for the heartbeat BTC price.

**Step 3: Append diagnostics conditionally**

- Append `异常 OI过期` only when OI is stale.
- Omit source for `AggTradeLast`; append `源 K线实时`, `源 K线收盘`, or `源 不可用` for the other sources.
- Append `预热 <progress>` only while warmup is incomplete.
- Preserve the fixed ages in every health state.

**Step 4: Add the Poly composition helper**

Implement:

```rust
pub(super) fn append_polymarket_status_cn(mut heartbeat: String, status: &str) -> String {
    if status == "[Poly] 状态=等待换期" {
        heartbeat.push_str(" | Poly 换期");
    } else {
        heartbeat.push('\n');
        heartbeat.push_str(status);
    }
    heartbeat
}
```

Keep terminal styling semantic by adding compact `数据 OK`, abnormal health, and unavailable-source tokens to the existing styling table.

**Step 5: Run focused tests and verify green**

Run:

```bash
cargo test app::tests::display -- --nocapture
```

Expected: all display tests pass.

### Task 3: Use compact Poly composition in the runtime

**Files:**
- Modify: `src/app/runtime.rs:145-180`

**Step 1: Replace unconditional Poly newline composition**

Import `append_polymarket_status_cn` and replace the manual newline/push sequence with the helper. Leave crowding composition unchanged so `[拥挤]` remains a separate event line.

**Step 2: Run runtime and display tests**

Run:

```bash
cargo test app::tests::display app::tests::liquidation_retail -- --nocapture
```

If Cargo accepts only one filter, run the two filters separately. Expected: both groups pass, including the unchanged one-minute heartbeat interval and crowding separation.

### Task 4: Verify boundaries and commit

**Files:**
- Modify only if formatting requires it: `src/app/display.rs`, `src/app/runtime.rs`, `src/app/tests/display.rs`, `src/app/tests/helpers.rs`

**Step 1: Format and check the patch**

Run:

```bash
cargo fmt --all -- --check
git diff --check
git diff --stat
```

Expected: no formatting or whitespace errors; no Alpha, settlement, CSV, config, or collection files changed.

**Step 2: Run the full suite**

Run:

```bash
cargo test --quiet
```

Expected: exit status 0 with no failing unit, integration, or script tests.

**Step 3: Commit only the implementation files**

```bash
git add src/app/display.rs src/app/runtime.rs src/app/tests/display.rs src/app/tests/helpers.rs docs/plans/2026-07-29-compact-runtime-heartbeat.md
git commit -m "refactor: compact runtime heartbeat display"
```

Do not stage generated `output/` or `tmp/` directories.
