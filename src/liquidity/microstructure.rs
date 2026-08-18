use std::{collections::BTreeMap, fs::OpenOptions, io::Write, path::Path};

use serde::{Deserialize, Serialize};

use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_rows};

use super::domain::types::{FlowWindowSummary, MultiWindowFlowProfile, MultiWindowFlowState};

const IMPULSE_IMBALANCE_THRESHOLD: f64 = 0.25;
const PRICE_CONFIRM_BPS: f64 = 1.5;
const CHASE_MOVE_BPS: f64 = 5.0;
const ABSORPTION_RECLAIM_BPS: f64 = 0.25;
const CONTINUATION_EXPANSION_RATIO: f64 = 1.25;
const CONTINUATION_IMPACT_DECAY_RATIO: f64 = 0.55;

pub fn classify_multi_window_flow(windows: Vec<FlowWindowSummary>) -> MultiWindowFlowProfile {
    let flow_decay_score = flow_decay_score(&windows);
    let state = classify_flow_state(&windows);

    MultiWindowFlowProfile {
        windows,
        flow_decay_score,
        state,
    }
}

pub fn flow_decay_score(windows: &[FlowWindowSummary]) -> f64 {
    let mut weighted_sum = 0.0;
    let mut weight_sum = 0.0;
    for window in windows {
        let total_qty = window.buy_qty + window.sell_qty;
        if total_qty <= f64::EPSILON || window.weight <= 0.0 {
            continue;
        }
        weighted_sum += window.weight * (window.net_qty / total_qty);
        weight_sum += window.weight;
    }

    if weight_sum <= f64::EPSILON {
        0.0
    } else {
        weighted_sum / weight_sum
    }
}

fn classify_flow_state(windows: &[FlowWindowSummary]) -> MultiWindowFlowState {
    if windows.is_empty() {
        return MultiWindowFlowState::Unavailable;
    }

    let w10 = find_window(windows, 10);
    let w30 = find_window(windows, 30);
    let w60 = find_window(windows, 60);
    let w180 = find_window(windows, 180);
    let w300 = find_window(windows, 300);
    let w600 = find_window(windows, 600);

    if let (Some(recent), Some(context)) = (w10.or(w30), w180.or(w300)) {
        if is_impulsive(recent)
            && recent.net_qty.signum() != context.net_qty.signum()
            && context.net_qty.abs() > f64::EPSILON
        {
            return MultiWindowFlowState::MeanReversionRisk;
        }
    }

    if let Some(window) = w60 {
        if is_absorbed(window, w180) {
            if is_absorption_confirmed(window, &[w180, w300]) {
                return MultiWindowFlowState::AbsorptionConfirmed;
            }
            return MultiWindowFlowState::AbsorbedFlow;
        }
    }

    if let (Some(recent), Some(context)) = (w10.or(w30), w180.or(w300)) {
        if is_late_chase(recent, context) {
            return MultiWindowFlowState::LateChaseRisk;
        }
    }

    if let (Some(short), Some(mid)) = (w60, w180) {
        if is_directionally_confirmed(short)
            && is_directionally_confirmed(mid)
            && same_flow_direction(short, mid)
            && w300.is_none_or(|long| same_flow_direction(short, long))
        {
            if is_exhausted_continuation(short, mid, w300, w600) {
                return MultiWindowFlowState::ExhaustedContinuation;
            }
            if is_valid_continuation(short, mid, w300, w600) {
                return MultiWindowFlowState::ValidContinuation;
            }
            return MultiWindowFlowState::ContinuationFlow;
        }
    }

    if w60.is_some_and(is_directionally_confirmed) || w30.is_some_and(is_directionally_confirmed) {
        return MultiWindowFlowState::EffectiveImpulse;
    }

    if w10.is_some_and(is_impulsive) || w30.is_some_and(is_impulsive) {
        return MultiWindowFlowState::ImpulseOnly;
    }

    MultiWindowFlowState::Unavailable
}

fn find_window(windows: &[FlowWindowSummary], window_secs: u64) -> Option<&FlowWindowSummary> {
    windows
        .iter()
        .find(|window| window.window_secs == window_secs)
}

fn is_impulsive(window: &FlowWindowSummary) -> bool {
    window.aggressor_imbalance >= IMPULSE_IMBALANCE_THRESHOLD
}

fn is_directionally_confirmed(window: &FlowWindowSummary) -> bool {
    is_impulsive(window)
        && window.price_change_bps.is_some_and(|price_change| {
            price_change.abs() >= PRICE_CONFIRM_BPS
                && price_change.signum() == window.net_qty.signum()
        })
}

fn is_absorbed(window: &FlowWindowSummary, context: Option<&FlowWindowSummary>) -> bool {
    if !is_impulsive(window) {
        return false;
    }

    let weak_or_opposite_price = window.price_change_bps.is_none_or(|price_change| {
        price_change.abs() < PRICE_CONFIRM_BPS || price_change.signum() != window.net_qty.signum()
    });
    if !weak_or_opposite_price {
        return false;
    }

    context.is_none_or(|context| context_price_fails_to_follow(context, window.net_qty.signum()))
}

fn context_price_fails_to_follow(context: &FlowWindowSummary, flow_sign: f64) -> bool {
    context.price_change_bps.is_none_or(|price_change| {
        price_change.abs() < PRICE_CONFIRM_BPS || price_change.signum() != flow_sign
    })
}

fn is_absorption_confirmed(
    absorbed_window: &FlowWindowSummary,
    contexts: &[Option<&FlowWindowSummary>],
) -> bool {
    let flow_sign = absorbed_window.net_qty.signum();
    contexts.iter().flatten().any(|context| {
        context.price_change_bps.is_some_and(|price_change| {
            price_change.abs() >= ABSORPTION_RECLAIM_BPS && price_change.signum() != flow_sign
        })
    })
}

fn is_late_chase(recent: &FlowWindowSummary, context: &FlowWindowSummary) -> bool {
    let Some(recent_move) = recent.price_change_bps else {
        return false;
    };
    let Some(context_move) = context.price_change_bps else {
        return false;
    };
    if recent_move.abs() < CHASE_MOVE_BPS || !is_impulsive(recent) {
        return false;
    }

    let recent_total = recent.buy_qty + recent.sell_qty;
    let context_total = context.buy_qty + context.sell_qty;
    let recent_signed_imbalance = if recent_total > f64::EPSILON {
        recent.net_qty / recent_total
    } else {
        0.0
    };
    let context_signed_imbalance = if context_total > f64::EPSILON {
        context.net_qty / context_total
    } else {
        0.0
    };

    recent_move.signum() == recent.net_qty.signum()
        && context_move.abs() < recent_move.abs() * 0.5
        && context_signed_imbalance.abs() < recent_signed_imbalance.abs() * 0.75
}

fn is_valid_continuation(
    short: &FlowWindowSummary,
    mid: &FlowWindowSummary,
    w300: Option<&FlowWindowSummary>,
    w600: Option<&FlowWindowSummary>,
) -> bool {
    let Some(w300) = w300 else {
        return false;
    };
    let Some(w600) = w600 else {
        return false;
    };
    expands_price_progress(short, mid)
        && preserves_impact_efficiency(short, mid)
        && same_flow_direction(mid, w300)
        && expands_price_progress(mid, w300)
        && preserves_impact_efficiency(mid, w300)
        && same_flow_direction(w300, w600)
        && expands_price_progress(w300, w600)
        && preserves_impact_efficiency(w300, w600)
}

fn is_exhausted_continuation(
    short: &FlowWindowSummary,
    mid: &FlowWindowSummary,
    w300: Option<&FlowWindowSummary>,
    w600: Option<&FlowWindowSummary>,
) -> bool {
    !expands_price_progress(short, mid)
        || !preserves_impact_efficiency(short, mid)
        || w300.is_some_and(|w300| {
            !same_flow_direction(mid, w300)
                || !expands_price_progress(mid, w300)
                || !preserves_impact_efficiency(mid, w300)
        })
        || w600.is_some_and(|w600| {
            w300.is_some_and(|w300| {
                !same_flow_direction(w300, w600)
                    || !expands_price_progress(w300, w600)
                    || !preserves_impact_efficiency(w300, w600)
            })
        })
}

fn expands_price_progress(shorter: &FlowWindowSummary, longer: &FlowWindowSummary) -> bool {
    let Some(short_move) = shorter.price_change_bps else {
        return false;
    };
    let Some(long_move) = longer.price_change_bps else {
        return false;
    };
    short_move.signum() == long_move.signum()
        && long_move.abs() >= short_move.abs() * CONTINUATION_EXPANSION_RATIO
}

fn preserves_impact_efficiency(shorter: &FlowWindowSummary, longer: &FlowWindowSummary) -> bool {
    let Some(short_impact) = shorter.impact_efficiency else {
        return false;
    };
    let Some(long_impact) = longer.impact_efficiency else {
        return false;
    };
    long_impact >= short_impact * CONTINUATION_IMPACT_DECAY_RATIO
}

fn same_flow_direction(left: &FlowWindowSummary, right: &FlowWindowSummary) -> bool {
    left.net_qty.signum() == right.net_qty.signum() && right.net_qty.abs() > f64::EPSILON
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PriceBucketSide {
    Bid,
    Ask,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct DepthLevel {
    pub price: f64,
    pub quantity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthDeltaLevel {
    pub side: PriceBucketSide,
    pub price: f64,
    pub old_qty: f64,
    pub new_qty: f64,
    pub add_qty: f64,
    pub cancel_qty_est: f64,
    pub execute_qty_est: f64,
    pub cancel_rate: f64,
    pub add_rate: f64,
    pub churn_score: f64,
    pub vacuum_score: f64,
}

pub fn classify_depth_delta_levels(
    side: PriceBucketSide,
    old_levels: &[DepthLevel],
    new_levels: &[DepthLevel],
    executed_levels: &[DepthLevel],
    elapsed_secs: f64,
) -> Vec<DepthDeltaLevel> {
    let old_by_price = levels_by_price(old_levels);
    let new_by_price = levels_by_price(new_levels);
    let executed_by_price = levels_by_price(executed_levels);
    let mut prices = old_by_price.keys().copied().collect::<Vec<_>>();
    for price in new_by_price.keys() {
        if !old_by_price.contains_key(price) {
            prices.push(*price);
        }
    }
    prices.sort_unstable();

    let elapsed = elapsed_secs.max(f64::EPSILON);
    prices
        .into_iter()
        .map(|price_key| {
            let old_qty = old_by_price.get(&price_key).copied().unwrap_or(0.0);
            let new_qty = new_by_price.get(&price_key).copied().unwrap_or(0.0);
            let executed_qty = executed_by_price.get(&price_key).copied().unwrap_or(0.0);
            let reduction = (old_qty - new_qty).max(0.0);
            let execute_qty_est = reduction.min(executed_qty);
            let cancel_qty_est = (reduction - execute_qty_est).max(0.0);
            let add_qty = (new_qty - old_qty).max(0.0);
            let old_qty_floor = old_qty.max(f64::EPSILON);
            let churn_qty = add_qty.min(cancel_qty_est);

            DepthDeltaLevel {
                side,
                price: price_key as f64 / 100_000_000.0,
                old_qty,
                new_qty,
                add_qty,
                cancel_qty_est,
                execute_qty_est,
                cancel_rate: cancel_qty_est / old_qty_floor / elapsed,
                add_rate: add_qty / old_qty_floor / elapsed,
                churn_score: churn_qty / old_qty_floor,
                vacuum_score: cancel_qty_est / old_qty_floor,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthDeltaTapeMetadata {
    pub schema_version: String,
    pub observation_id: String,
    pub symbol: String,
    pub exchange_event_time_ms: Option<i64>,
    pub transaction_time_ms: Option<i64>,
    pub received_time_ms: i64,
    pub first_update_id: u64,
    pub final_update_id: u64,
    pub previous_final_update_id: Option<u64>,
}

impl Default for DepthDeltaTapeMetadata {
    fn default() -> Self {
        Self {
            schema_version: "depth.v3".to_string(),
            observation_id: "depth:unknown".to_string(),
            symbol: String::new(),
            exchange_event_time_ms: None,
            transaction_time_ms: None,
            received_time_ms: 0,
            first_update_id: 0,
            final_update_id: 0,
            previous_final_update_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthDeltaTapeRow {
    pub schema_version: String,
    pub observation_id: String,
    pub symbol: String,
    pub ts_ms: i64,
    pub exchange_event_time_ms: Option<i64>,
    pub transaction_time_ms: Option<i64>,
    pub received_time_ms: i64,
    pub first_update_id: u64,
    pub final_update_id: u64,
    pub previous_final_update_id: Option<u64>,
    pub side: PriceBucketSide,
    pub price: f64,
    pub old_qty: f64,
    pub new_qty: f64,
    pub add_qty: f64,
    pub cancel_qty_est: f64,
    pub execute_qty_est: f64,
    pub cancel_rate: f64,
    pub add_rate: f64,
    pub churn_score: f64,
    pub vacuum_score: f64,
    pub behavior: String,
}

impl DepthDeltaTapeRow {
    pub fn from_deltas(ts_ms: i64, deltas: &[DepthDeltaLevel]) -> Vec<Self> {
        Self::from_deltas_with_metadata(ts_ms, &DepthDeltaTapeMetadata::default(), deltas)
    }

    pub fn from_deltas_with_metadata(
        ts_ms: i64,
        metadata: &DepthDeltaTapeMetadata,
        deltas: &[DepthDeltaLevel],
    ) -> Vec<Self> {
        deltas
            .iter()
            .filter(|delta| {
                delta.add_qty > 0.0 || delta.cancel_qty_est > 0.0 || delta.execute_qty_est > 0.0
            })
            .map(|delta| Self {
                schema_version: metadata.schema_version.clone(),
                observation_id: metadata.observation_id.clone(),
                symbol: metadata.symbol.clone(),
                ts_ms,
                exchange_event_time_ms: metadata.exchange_event_time_ms,
                transaction_time_ms: metadata.transaction_time_ms,
                received_time_ms: metadata.received_time_ms,
                first_update_id: metadata.first_update_id,
                final_update_id: metadata.final_update_id,
                previous_final_update_id: metadata.previous_final_update_id,
                side: delta.side,
                price: delta.price,
                old_qty: delta.old_qty,
                new_qty: delta.new_qty,
                add_qty: delta.add_qty,
                cancel_qty_est: delta.cancel_qty_est,
                execute_qty_est: delta.execute_qty_est,
                cancel_rate: delta.cancel_rate,
                add_rate: delta.add_rate,
                churn_score: delta.churn_score,
                vacuum_score: delta.vacuum_score,
                behavior: classify_depth_delta_behavior(delta).to_string(),
            })
            .collect()
    }
}

pub fn append_depth_delta_tape_csv(path: &Path, rows: &[DepthDeltaTapeRow]) -> anyhow::Result<()> {
    append_depth_delta_tape_csv_inner(path, rows)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthDeltaTapeRetention {
    pub max_bytes: u64,
    pub max_archives: usize,
}

pub fn append_depth_delta_tape_csv_with_retention(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
    retention: DepthDeltaTapeRetention,
) -> anyhow::Result<()> {
    crate::storage::rotate_compressed_if_needed(
        path,
        crate::storage::StorageRetention {
            max_file_bytes: retention.max_bytes,
            max_archives: retention.max_archives,
        },
    )?;
    append_depth_delta_tape_csv_inner(path, rows)
}

fn append_depth_delta_tape_csv_inner(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    trading_infra::storage::managed_csv::with_path_lock(path, || {
        append_depth_delta_tape_csv_unlocked(path, rows)
    })
}

fn append_depth_delta_tape_csv_unlocked(
    path: &Path,
    rows: &[DepthDeltaTapeRow],
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if needs_header {
        writeln!(
            file,
            "schema_version,observation_id,symbol,ts_ms,exchange_event_time_ms,transaction_time_ms,received_time_ms,first_update_id,final_update_id,previous_final_update_id,side,price,old_qty,new_qty,add_qty,cancel_qty_est,execute_qty_est,cancel_rate,add_rate,churn_score,vacuum_score,behavior"
        )?;
    }
    for row in rows {
        writeln!(
            file,
            "{},{},{},{},{},{},{},{},{},{},{:?},{:.2},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{:.6},{}",
            row.schema_version,
            row.observation_id,
            row.symbol,
            row.ts_ms,
            row.exchange_event_time_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.transaction_time_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.received_time_ms,
            row.first_update_id,
            row.final_update_id,
            row.previous_final_update_id
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.side,
            row.price,
            row.old_qty,
            row.new_qty,
            row.add_qty,
            row.cancel_qty_est,
            row.execute_qty_est,
            row.cancel_rate,
            row.add_rate,
            row.churn_score,
            row.vacuum_score,
            row.behavior
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct DepthBehaviorWindowRow {
    pub window_start_ms: i64,
    pub window_secs: u64,
    pub row_count: usize,
    pub bid_pulling_count: usize,
    pub ask_pulling_count: usize,
    pub bid_refill_count: usize,
    pub ask_refill_count: usize,
    pub execute_count: usize,
    pub cancel_qty_est: f64,
    pub add_qty: f64,
    pub execute_qty_est: f64,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    pub bid_add_then_cancel_qty: f64,
    pub ask_add_then_cancel_qty: f64,
    pub bid_cancel_then_refill_qty: f64,
    pub ask_cancel_then_refill_qty: f64,
    pub bid_add_then_cancel_share: f64,
    pub ask_add_then_cancel_share: f64,
    pub bid_cancel_then_refill_share: f64,
    pub ask_cancel_then_refill_share: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DepthBehaviorSnapshotV1 {
    pub observed_at_ms: i64,
    pub source_window_start_ms: i64,
    pub source_window_secs: u64,
    pub row_count: usize,
    pub bid_pulling_count: usize,
    pub ask_pulling_count: usize,
    pub bid_refill_count: usize,
    pub ask_refill_count: usize,
    pub execute_count: usize,
    pub cancel_qty_est: f64,
    pub add_qty: f64,
    pub execute_qty_est: f64,
    pub max_churn_score: f64,
    pub max_vacuum_score: f64,
    #[serde(default)]
    pub bid_add_then_cancel_qty: f64,
    #[serde(default)]
    pub ask_add_then_cancel_qty: f64,
    #[serde(default)]
    pub bid_cancel_then_refill_qty: f64,
    #[serde(default)]
    pub ask_cancel_then_refill_qty: f64,
    #[serde(default)]
    pub bid_add_then_cancel_share: f64,
    #[serde(default)]
    pub ask_add_then_cancel_share: f64,
    #[serde(default)]
    pub bid_cancel_then_refill_share: f64,
    #[serde(default)]
    pub ask_cancel_then_refill_share: f64,
    pub rapid_execution: bool,
    pub suspected_spoof_liquidity: bool,
}

impl DepthBehaviorSnapshotV1 {
    pub fn from_window(row: &DepthBehaviorWindowRow) -> Self {
        let rapid_execution = row.window_secs <= 5
            && row.execute_count > 0
            && row.execute_qty_est.is_finite()
            && row.execute_qty_est > 0.0;
        let max_add_then_cancel_share = row
            .bid_add_then_cancel_share
            .max(row.ask_add_then_cancel_share);
        let suspected_spoof_liquidity = max_add_then_cancel_share > 0.0
            && row.cancel_qty_est.is_finite()
            && row.execute_qty_est.is_finite()
            && row.cancel_qty_est > row.execute_qty_est * 1.5
            && max_add_then_cancel_share >= 0.25;
        Self {
            observed_at_ms: row.window_start_ms.saturating_add(
                i64::try_from(row.window_secs)
                    .unwrap_or(i64::MAX)
                    .saturating_mul(1_000),
            ),
            source_window_start_ms: row.window_start_ms,
            source_window_secs: row.window_secs,
            row_count: row.row_count,
            bid_pulling_count: row.bid_pulling_count,
            ask_pulling_count: row.ask_pulling_count,
            bid_refill_count: row.bid_refill_count,
            ask_refill_count: row.ask_refill_count,
            execute_count: row.execute_count,
            cancel_qty_est: row.cancel_qty_est,
            add_qty: row.add_qty,
            execute_qty_est: row.execute_qty_est,
            max_churn_score: row.max_churn_score,
            max_vacuum_score: row.max_vacuum_score,
            bid_add_then_cancel_qty: row.bid_add_then_cancel_qty,
            ask_add_then_cancel_qty: row.ask_add_then_cancel_qty,
            bid_cancel_then_refill_qty: row.bid_cancel_then_refill_qty,
            ask_cancel_then_refill_qty: row.ask_cancel_then_refill_qty,
            bid_add_then_cancel_share: row.bid_add_then_cancel_share,
            ask_add_then_cancel_share: row.ask_add_then_cancel_share,
            bid_cancel_then_refill_share: row.bid_cancel_then_refill_share,
            ask_cancel_then_refill_share: row.ask_cancel_then_refill_share,
            rapid_execution,
            suspected_spoof_liquidity,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DepthBehaviorWindowAccumulator {
    windows: Vec<DepthBehaviorWindowState>,
}

#[derive(Debug, Clone)]
struct DepthBehaviorWindowState {
    window_secs: u64,
    window_start_ms: Option<i64>,
    row: DepthBehaviorWindowRow,
    lifecycle_by_level: BTreeMap<(u8, i64), DepthLevelLifecycle>,
    bid_changed_qty: f64,
    ask_changed_qty: f64,
}

#[derive(Debug, Clone, Copy, Default)]
struct DepthLevelLifecycle {
    outstanding_added_qty: f64,
    outstanding_cancelled_qty: f64,
}

impl DepthBehaviorWindowAccumulator {
    pub fn new(mut window_secs: Vec<u64>) -> Self {
        window_secs.sort_unstable();
        window_secs.dedup();
        let windows = window_secs
            .into_iter()
            .filter(|secs| *secs > 0)
            .map(DepthBehaviorWindowState::new)
            .collect();
        Self { windows }
    }

    pub fn observe(
        &mut self,
        ts_ms: i64,
        rows: &[DepthDeltaTapeRow],
    ) -> Vec<DepthBehaviorWindowRow> {
        let mut emitted = Vec::new();
        for window in &mut self.windows {
            emitted.extend(window.observe(ts_ms, rows));
        }
        emitted
    }
}

impl DepthBehaviorWindowState {
    fn new(window_secs: u64) -> Self {
        Self {
            window_secs,
            window_start_ms: None,
            row: DepthBehaviorWindowRow::empty(0, window_secs),
            lifecycle_by_level: BTreeMap::new(),
            bid_changed_qty: 0.0,
            ask_changed_qty: 0.0,
        }
    }

    fn observe(
        &mut self,
        ts_ms: i64,
        rows: &[DepthDeltaTapeRow],
    ) -> Option<DepthBehaviorWindowRow> {
        let window_ms = (self.window_secs as i64) * 1_000;
        let start = (ts_ms / window_ms) * window_ms;
        let mut emitted = None;
        if self.window_start_ms != Some(start) {
            if self.window_start_ms.is_some() && self.row.row_count > 0 {
                emitted = Some(self.row.clone());
            }
            self.window_start_ms = Some(start);
            self.row = DepthBehaviorWindowRow::empty(start, self.window_secs);
            self.lifecycle_by_level.clear();
            self.bid_changed_qty = 0.0;
            self.ask_changed_qty = 0.0;
        }
        self.row.add_rows(
            rows,
            &mut self.lifecycle_by_level,
            &mut self.bid_changed_qty,
            &mut self.ask_changed_qty,
        );
        emitted
    }
}

impl DepthBehaviorWindowRow {
    fn empty(window_start_ms: i64, window_secs: u64) -> Self {
        Self {
            window_start_ms,
            window_secs,
            row_count: 0,
            bid_pulling_count: 0,
            ask_pulling_count: 0,
            bid_refill_count: 0,
            ask_refill_count: 0,
            execute_count: 0,
            cancel_qty_est: 0.0,
            add_qty: 0.0,
            execute_qty_est: 0.0,
            max_churn_score: 0.0,
            max_vacuum_score: 0.0,
            bid_add_then_cancel_qty: 0.0,
            ask_add_then_cancel_qty: 0.0,
            bid_cancel_then_refill_qty: 0.0,
            ask_cancel_then_refill_qty: 0.0,
            bid_add_then_cancel_share: 0.0,
            ask_add_then_cancel_share: 0.0,
            bid_cancel_then_refill_share: 0.0,
            ask_cancel_then_refill_share: 0.0,
        }
    }

    fn add_rows(
        &mut self,
        rows: &[DepthDeltaTapeRow],
        lifecycle_by_level: &mut BTreeMap<(u8, i64), DepthLevelLifecycle>,
        bid_changed_qty: &mut f64,
        ask_changed_qty: &mut f64,
    ) {
        for row in rows {
            let side_key = match row.side {
                PriceBucketSide::Bid => 0,
                PriceBucketSide::Ask => 1,
            };
            let price_key = (row.price * 100_000_000.0).round() as i64;
            let lifecycle = lifecycle_by_level.entry((side_key, price_key)).or_default();

            if row.cancel_qty_est > 0.0 {
                let add_then_cancel_qty = row.cancel_qty_est.min(lifecycle.outstanding_added_qty);
                lifecycle.outstanding_added_qty -= add_then_cancel_qty;
                lifecycle.outstanding_cancelled_qty += row.cancel_qty_est;
                match row.side {
                    PriceBucketSide::Bid => self.bid_add_then_cancel_qty += add_then_cancel_qty,
                    PriceBucketSide::Ask => self.ask_add_then_cancel_qty += add_then_cancel_qty,
                }
            }
            if row.add_qty > 0.0 {
                let cancel_then_refill_qty = row.add_qty.min(lifecycle.outstanding_cancelled_qty);
                lifecycle.outstanding_cancelled_qty -= cancel_then_refill_qty;
                lifecycle.outstanding_added_qty += row.add_qty;
                match row.side {
                    PriceBucketSide::Bid => {
                        self.bid_cancel_then_refill_qty += cancel_then_refill_qty
                    }
                    PriceBucketSide::Ask => {
                        self.ask_cancel_then_refill_qty += cancel_then_refill_qty
                    }
                }
            }

            let changed_qty = row.add_qty + row.cancel_qty_est + row.execute_qty_est;
            match row.side {
                PriceBucketSide::Bid => *bid_changed_qty += changed_qty,
                PriceBucketSide::Ask => *ask_changed_qty += changed_qty,
            }
            self.row_count += 1;
            match (row.side, row.behavior.as_str()) {
                (PriceBucketSide::Bid, "BidPulling" | "BidPullingWithExecution") => {
                    self.bid_pulling_count += 1;
                }
                (PriceBucketSide::Ask, "AskPulling" | "AskPullingWithExecution") => {
                    self.ask_pulling_count += 1;
                }
                (PriceBucketSide::Bid, "Refill") => self.bid_refill_count += 1,
                (PriceBucketSide::Ask, "Refill") => self.ask_refill_count += 1,
                _ => {}
            }
            if row.execute_qty_est > 0.0 || row.behavior == "Execute" {
                self.execute_count += 1;
            }
            self.cancel_qty_est += row.cancel_qty_est;
            self.add_qty += row.add_qty;
            self.execute_qty_est += row.execute_qty_est;
            self.max_churn_score = self.max_churn_score.max(row.churn_score);
            self.max_vacuum_score = self.max_vacuum_score.max(row.vacuum_score);
        }
        self.bid_add_then_cancel_share = safe_share(self.bid_add_then_cancel_qty, *bid_changed_qty);
        self.ask_add_then_cancel_share = safe_share(self.ask_add_then_cancel_qty, *ask_changed_qty);
        self.bid_cancel_then_refill_share =
            safe_share(self.bid_cancel_then_refill_qty, *bid_changed_qty);
        self.ask_cancel_then_refill_share =
            safe_share(self.ask_cancel_then_refill_qty, *ask_changed_qty);
    }
}

fn safe_share(numerator: f64, denominator: f64) -> f64 {
    if numerator.is_finite() && denominator.is_finite() && denominator > f64::EPSILON {
        (numerator / denominator).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub fn append_depth_behavior_window_csv(
    path: &Path,
    rows: &[DepthBehaviorWindowRow],
) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let fields = rows
        .iter()
        .map(depth_behavior_window_fields)
        .collect::<Vec<_>>();
    append_csv_rows(
        path,
        DEPTH_BEHAVIOR_WINDOW_CSV_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

const DEPTH_BEHAVIOR_WINDOW_CSV_HEADER: &str = "window_start_ms,window_secs,row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share";

fn depth_behavior_window_fields(row: &DepthBehaviorWindowRow) -> Vec<String> {
    vec![
        row.window_start_ms.to_string(),
        row.window_secs.to_string(),
        row.row_count.to_string(),
        row.bid_pulling_count.to_string(),
        row.ask_pulling_count.to_string(),
        row.bid_refill_count.to_string(),
        row.ask_refill_count.to_string(),
        row.execute_count.to_string(),
        format!("{:.6}", row.cancel_qty_est),
        format!("{:.6}", row.add_qty),
        format!("{:.6}", row.execute_qty_est),
        format!("{:.6}", row.max_churn_score),
        format!("{:.6}", row.max_vacuum_score),
        format!("{:.6}", row.bid_add_then_cancel_qty),
        format!("{:.6}", row.ask_add_then_cancel_qty),
        format!("{:.6}", row.bid_cancel_then_refill_qty),
        format!("{:.6}", row.ask_cancel_then_refill_qty),
        format!("{:.6}", row.bid_add_then_cancel_share),
        format!("{:.6}", row.ask_add_then_cancel_share),
        format!("{:.6}", row.bid_cancel_then_refill_share),
        format!("{:.6}", row.ask_cancel_then_refill_share),
    ]
}

fn classify_depth_delta_behavior(delta: &DepthDeltaLevel) -> &'static str {
    if delta.cancel_qty_est > 0.0 && delta.execute_qty_est > 0.0 {
        return match delta.side {
            PriceBucketSide::Bid => "BidPullingWithExecution",
            PriceBucketSide::Ask => "AskPullingWithExecution",
        };
    }
    if delta.cancel_qty_est > 0.0 {
        return match delta.side {
            PriceBucketSide::Bid => "BidPulling",
            PriceBucketSide::Ask => "AskPulling",
        };
    }
    if delta.execute_qty_est > 0.0 {
        return "Execute";
    }
    if delta.add_qty > 0.0 {
        return "Refill";
    }
    "Stable"
}

fn levels_by_price(levels: &[DepthLevel]) -> BTreeMap<i64, f64> {
    levels
        .iter()
        .filter(|level| level.price.is_finite() && level.quantity.is_finite())
        .map(|level| {
            (
                (level.price * 100_000_000.0).round() as i64,
                level.quantity.max(0.0),
            )
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ShadowOrderMode {
    Passive,
    QueueJoin,
    QueueImprove,
    TakerBaseline,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ShadowOrderSide {
    Buy,
    Sell,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShadowQueueOrder {
    pub mode: ShadowOrderMode,
    pub side: ShadowOrderSide,
    pub intended_price: f64,
    pub quantity: f64,
    pub queue_ahead_qty: f64,
    pub created_at_ms: i64,
    pub filled_qty: f64,
    pub fill_time_ms: Option<i64>,
    pub fill_price: Option<f64>,
}

impl ShadowQueueOrder {
    pub fn new(
        mode: ShadowOrderMode,
        side: ShadowOrderSide,
        intended_price: f64,
        quantity: f64,
        queue_ahead_qty: f64,
        created_at_ms: i64,
    ) -> Self {
        let mut order = Self {
            mode,
            side,
            intended_price,
            quantity,
            queue_ahead_qty,
            created_at_ms,
            filled_qty: 0.0,
            fill_time_ms: None,
            fill_price: None,
        };
        if mode == ShadowOrderMode::TakerBaseline {
            order.filled_qty = quantity.max(0.0);
            order.fill_time_ms = Some(0);
            order.fill_price = Some(intended_price);
        }
        order
    }

    pub fn apply_trade(
        &mut self,
        trade_price: f64,
        trade_qty: f64,
        aggressive_buy: bool,
        trade_ts_ms: i64,
    ) {
        if self.fill_time_ms.is_some()
            || trade_qty <= 0.0
            || !self.trade_hits_order(trade_price, aggressive_buy)
        {
            return;
        }

        let mut remaining_trade = trade_qty;
        let queue_consumed = self.queue_ahead_qty.min(remaining_trade);
        self.queue_ahead_qty -= queue_consumed;
        remaining_trade -= queue_consumed;

        if self.queue_ahead_qty <= f64::EPSILON && remaining_trade > 0.0 {
            let fill = (self.quantity - self.filled_qty).min(remaining_trade);
            self.filled_qty += fill;
            if self.filled_qty + f64::EPSILON >= self.quantity {
                self.fill_time_ms = Some((trade_ts_ms - self.created_at_ms).max(0));
                self.fill_price = Some(self.intended_price);
            }
        }
    }

    pub fn fill_rate(&self) -> f64 {
        if self.quantity <= f64::EPSILON {
            0.0
        } else {
            (self.filled_qty / self.quantity).clamp(0.0, 1.0)
        }
    }

    pub fn markout_bps(&self, future_price: f64) -> Option<f64> {
        let fill_price = self.fill_price?;
        if fill_price <= f64::EPSILON || !future_price.is_finite() {
            return None;
        }
        let raw = (future_price / fill_price - 1.0) * 10_000.0;
        Some(match self.side {
            ShadowOrderSide::Buy => raw,
            ShadowOrderSide::Sell => -raw,
        })
    }

    pub fn is_toxic_fill(&self, future_price: f64) -> bool {
        self.markout_bps(future_price)
            .is_some_and(|markout| markout < 0.0)
    }

    fn trade_hits_order(&self, trade_price: f64, aggressive_buy: bool) -> bool {
        match self.side {
            ShadowOrderSide::Buy => !aggressive_buy && trade_price <= self.intended_price,
            ShadowOrderSide::Sell => aggressive_buy && trade_price >= self.intended_price,
        }
    }
}

#[cfg(test)]
mod managed_path_lock_tests {
    use super::*;
    use std::path::PathBuf;

    const CURRENT_DEPTH_BEHAVIOR_HEADER: &str = "window_start_ms,window_secs,row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share";

    fn depth_behavior_row(window_start_ms: i64) -> DepthBehaviorWindowRow {
        DepthBehaviorWindowRow {
            window_start_ms,
            window_secs: 1,
            row_count: 4,
            bid_pulling_count: 1,
            ask_pulling_count: 1,
            bid_refill_count: 1,
            ask_refill_count: 1,
            execute_count: 1,
            cancel_qty_est: 2.0,
            add_qty: 3.0,
            execute_qty_est: 0.5,
            max_churn_score: 0.25,
            max_vacuum_score: 0.75,
            bid_add_then_cancel_qty: 0.4,
            ask_add_then_cancel_qty: 0.5,
            bid_cancel_then_refill_qty: 0.2,
            ask_cancel_then_refill_qty: 0.3,
            bid_add_then_cancel_share: 0.1,
            ask_add_then_cancel_share: 0.2,
            bid_cancel_then_refill_share: 0.05,
            ask_cancel_then_refill_share: 0.06,
        }
    }

    fn legacy_siblings(path: &Path) -> Vec<PathBuf> {
        let prefix = format!("{}.", path.file_stem().unwrap().to_string_lossy());
        std::fs::read_dir(path.parent().unwrap())
            .expect("read temporary directory")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| {
                let name = candidate.file_name().unwrap().to_string_lossy();
                name.starts_with(&prefix) && name.contains(".legacy.")
            })
            .collect()
    }

    #[test]
    fn depth_behavior_append_rotates_legacy_header() {
        let path = std::env::temp_dir().join(format!(
            "depth-behavior-schema-rotation-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let legacy_fixture = "legacy_a,legacy_b\nold,record\n";
        std::fs::write(&path, legacy_fixture).expect("write legacy depth behavior fixture");

        append_depth_behavior_window_csv(&path, &[depth_behavior_row(1_000)])
            .expect("append first current depth behavior row");

        let current = std::fs::read_to_string(&path).expect("read current depth behavior csv");
        let current_lines = current.lines().collect::<Vec<_>>();
        assert_eq!(current_lines[0], CURRENT_DEPTH_BEHAVIOR_HEADER);
        assert_eq!(current_lines.len(), 2);
        assert!(
            current_lines
                .iter()
                .all(|line| line.split(',').count() == 21)
        );

        let legacy = legacy_siblings(&path);
        assert_eq!(legacy.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&legacy[0]).expect("read rotated legacy fixture"),
            legacy_fixture
        );

        append_depth_behavior_window_csv(&path, &[depth_behavior_row(2_000)])
            .expect("append second current depth behavior row");
        assert_eq!(legacy_siblings(&path).len(), 1);
        assert_eq!(
            std::fs::read_to_string(&path)
                .expect("read twice-appended depth behavior csv")
                .lines()
                .count(),
            3
        );

        let _ = std::fs::remove_file(path);
        for legacy_path in legacy {
            let _ = std::fs::remove_file(legacy_path);
        }
    }

    #[test]
    fn managed_path_lock_blocks_depth_behavior_append() {
        let path = std::env::temp_dir().join(format!(
            "depth-behavior-path-lock-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let _ = std::fs::remove_file(&path);
        let holder_path = path.clone();
        let append_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (append_done_tx, append_done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            trading_infra::storage::managed_csv::with_path_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held path lock");
                release_rx.recv().expect("release held path lock");
                Ok(())
            })
            .expect("hold managed path lock");
        });
        locked_rx.recv().expect("path lock acquired");

        let appender = std::thread::spawn(move || {
            append_depth_behavior_window_csv(
                &append_path,
                &[DepthBehaviorWindowRow {
                    window_start_ms: 1_000,
                    window_secs: 1,
                    row_count: 1,
                    bid_pulling_count: 0,
                    ask_pulling_count: 0,
                    bid_refill_count: 1,
                    ask_refill_count: 0,
                    execute_count: 0,
                    cancel_qty_est: 0.0,
                    add_qty: 1.0,
                    execute_qty_est: 0.0,
                    max_churn_score: 0.0,
                    max_vacuum_score: 0.0,
                    bid_add_then_cancel_qty: 0.0,
                    ask_add_then_cancel_qty: 0.0,
                    bid_cancel_then_refill_qty: 0.0,
                    ask_cancel_then_refill_qty: 0.0,
                    bid_add_then_cancel_share: 0.0,
                    ask_add_then_cancel_share: 0.0,
                    bid_cancel_then_refill_share: 0.0,
                    ask_cancel_then_refill_share: 0.0,
                }],
            )
            .expect("append after path lock release");
            append_done_tx.send(()).expect("signal append complete");
        });

        assert!(
            append_done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "depth behavior append must wait for managed rotation lock"
        );
        release_tx.send(()).expect("release path lock");
        append_done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("append completes after release");
        holder.join().expect("join lock holder");
        appender.join().expect("join appender");
        let contents = std::fs::read_to_string(&path).expect("read depth behavior csv");
        assert!(contents.contains("1000,1,1"));
        let _ = std::fs::remove_file(path);
    }
}
