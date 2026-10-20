//! Prospective, research-only evaluation of the frozen shock exhaustion candidate.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{
        LiquidityApiSnapshotV2, WallEvidenceReasonV2, WallInterpretationV2, WallLifecycleStateV2,
        WallObservationV2,
    },
};

use crate::shock_response::{
    horizon_outcome, multi_scale_flow_windows, trade_shock_features, FlowWindow,
    FrozenShockCandidate, HorizonOutcome, ShockState, StateSample, TradeEvent, TradeShockFeatures,
};

pub const PROTOCOL: &str = "shock_candidate_future_oos.v3";
pub const MULTI_SCALE_HORIZONS_MS: [i64; 8] =
    [3_000, 5_000, 8_000, 13_000, 21_000, 30_000, 45_000, 60_000];
const SAMPLE_TARGET: usize = 1_000;
const PROGRESS_BAR_WIDTH: usize = 28;
const MARKET_SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressSnapshot {
    pub collection: Option<crate::collection_progress::CollectionProgress>,
    pub status: String,
    pub observations: usize,
    pub settlements: usize,
    pub pending_settlements: usize,
    pub unavailable_settlements: usize,
    pub wall_settlements: usize,
    pub wall_pending_settlements: usize,
    pub wall_quarantined: usize,
    pub trade_only_observations: usize,
    pub triggers: usize,
    pub market_spinner_index: usize,
    pub market_stalled_ms: Option<i64>,
    pub supervisor: Option<SupervisorProgressSnapshot>,
    pub failed_retest: Option<FailedRetestProgressSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SupervisorProgressSnapshot {
    pub phase: String,
    pub remaining_ms: Option<i64>,
    pub blockers: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailedRetestProgressSnapshot {
    pub historical_settled_episodes: usize,
    pub historical_settled_checkpoints: usize,
    pub historical_independent_ten_minute_episodes: usize,
    pub seeded_episodes: usize,
    pub settled_episodes: usize,
    pub independent_ten_minute_episodes: usize,
    pub active_episodes: usize,
    pub failed_retests: usize,
    pub breakthroughs: usize,
    pub pending_settlements: usize,
    pub unavailable_settlements: usize,
    pub qualified_joint: usize,
    pub qualified_joint_episodes: usize,
    pub trade_baseline_only: usize,
    pub quarantined: usize,
}

pub fn advance_market_spinner(
    previous_trade_id: Option<u64>,
    current_trade_id: Option<u64>,
    spinner_index: usize,
) -> (Option<u64>, usize) {
    match current_trade_id {
        Some(current) if previous_trade_id != Some(current) => {
            (Some(current), (spinner_index + 1) % MARKET_SPINNER.len())
        }
        _ => (previous_trade_id, spinner_index),
    }
}

pub fn should_emit_progress(
    previous: Option<&ProgressSnapshot>,
    current: &ProgressSnapshot,
) -> bool {
    previous != Some(current)
}

pub fn should_emit_noninteractive_progress(
    previous: Option<&ProgressSnapshot>,
    current: &ProgressSnapshot,
) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    let normalize = |snapshot: &ProgressSnapshot| {
        let mut normalized = snapshot.clone();
        normalized.market_spinner_index = 0;
        normalized.market_stalled_ms = normalized.market_stalled_ms.map(|_| 0);
        if let Some(supervisor) = normalized.supervisor.as_mut() {
            supervisor.remaining_ms = None;
        }
        normalized
    };
    normalize(previous) != normalize(current)
}

fn progress_bar(completed: usize) -> (String, f64) {
    let bounded = completed.min(SAMPLE_TARGET);
    let filled = ((bounded * PROGRESS_BAR_WIDTH) + SAMPLE_TARGET / 2) / SAMPLE_TARGET;
    let bar = format!(
        "{}{}",
        "█".repeat(filled),
        "░".repeat(PROGRESS_BAR_WIDTH - filled)
    );
    let percent = bounded as f64 * 100.0 / SAMPLE_TARGET as f64;
    (bar, percent)
}

pub fn progress_line(progress: &ProgressSnapshot) -> String {
    let (flow_bar, flow_percent) = progress_bar(progress.settlements);
    let (wall_bar, wall_percent) = progress_bar(progress.wall_settlements);
    let spinner = MARKET_SPINNER[progress.market_spinner_index % MARKET_SPINNER.len()];
    let market_state = progress.market_stalled_ms.map_or_else(
        || "流动".to_string(),
        |age_ms| format!("停滞{:.1}s", age_ms as f64 / 1_000.0),
    );
    let runtime = progress.supervisor.as_ref().map_or_else(
        || format!("状态 {} | 监督 -- | 恢复 --", progress.status),
        |supervisor| {
            let recovery = supervisor
                .remaining_ms
                .map(|remaining| format!("{:.1}s", remaining.max(0) as f64 / 1_000.0))
                .unwrap_or_else(|| "--".into());
            let admission = if supervisor.phase == "COLLECTING" {
                "样本开放"
            } else {
                "样本冻结"
            };
            format!(
                "状态 {} | {} | 恢复 {}",
                supervisor.phase, admission, recovery
            )
        },
    );
    let failed_retest = progress.failed_retest.as_ref().map_or_else(
        || "事件链  未启用".to_string(),
        |state| {
            let (history_bar, history_percent) =
                progress_bar(state.historical_settled_episodes);
            let (live_bar, live_percent) = progress_bar(state.qualified_joint_episodes);
            format!(
                "V6历史事件 [{history_bar}] {}/{} {:.1}% | checkpoint {} | 独立10m {}\n\
                 V6实时联合 [{live_bar}] {}/{} {:.1}% | checkpoint {} | 独立10m {} | 成交旁路{} | 隔离{} | 待结算{}\n\
                 事件状态   冲击{} | 活跃{} | 失败重测{} | 突破{} | 不可用{}",
                state.historical_settled_episodes,
                SAMPLE_TARGET,
                history_percent,
                state.historical_settled_checkpoints,
                state.historical_independent_ten_minute_episodes,
                state.qualified_joint_episodes,
                SAMPLE_TARGET,
                live_percent,
                state.qualified_joint,
                state.independent_ten_minute_episodes,
                state.trade_baseline_only,
                state.quarantined,
                state.pending_settlements,
                state.seeded_episodes,
                state.active_episodes,
                state.failed_retests,
                state.breakthroughs,
                state.unavailable_settlements
            )
        },
    );
    let collection = progress
        .collection
        .as_ref()
        .map(|p| format!("\n{}", p.lines().join("\n")))
        .unwrap_or_default();
    format!(
        "{runtime}\n\
         成交基线  [{flow_bar}] {}/{} {:.1}% | 待结算{} | 隔离{}\n\
         Wall联合  [{wall_bar}] {}/{} {:.1}% | 待结算{} | 隔离{} | 成交旁路{}\n\
         {failed_retest}{collection}\n\
         行情 {spinner} {market_state} | 反扫触发{} | {}",
        progress.settlements,
        SAMPLE_TARGET,
        flow_percent,
        progress.pending_settlements,
        progress.unavailable_settlements,
        progress.wall_settlements,
        SAMPLE_TARGET,
        wall_percent,
        progress.wall_pending_settlements,
        progress.wall_quarantined,
        progress.trade_only_observations,
        progress.triggers,
        progress.status
    )
}

pub fn terminal_progress_clear() -> &'static str {
    "\r\x1b[2K\x1b[1A\r\x1b[2K\x1b[1A\r\x1b[2K\x1b[1A\r\x1b[2K"
}

pub fn terminal_progress_clear_for(progress: &ProgressSnapshot) -> String {
    let line_count = progress_line(progress).lines().count();
    let mut clear = String::from("\r\x1b[2K");
    for _ in 1..line_count {
        clear.push_str("\x1b[1A\r\x1b[2K");
    }
    clear
}

pub fn terminal_progress_frame(progress: &ProgressSnapshot, replace_existing: bool) -> String {
    if progress.collection.is_some() {
        let prefix = if replace_existing {
            terminal_progress_clear_for(progress)
        } else {
            "\r\x1b[2K".into()
        };
        return format!("{prefix}\x1b[?7l{}\x1b[?7h", progress_line(progress));
    }
    let prefix = if replace_existing {
        return format!(
            "{}{}",
            terminal_progress_clear_for(progress),
            progress_line(progress)
        );
    } else {
        "\r\x1b[2K"
    };
    format!("{prefix}{}", progress_line(progress))
}

pub fn wall_snapshot_is_training_grade(snapshot: &LiquidityApiSnapshotV2, cutoff_ms: i64) -> bool {
    wall_snapshot_grade(snapshot, cutoff_ms, false)
}

/// V3 live joint policy only. Shared shock/event consumers keep the old gate.
pub(crate) fn current_qualified_wall_snapshot_is_training_grade(
    snapshot: &LiquidityApiSnapshotV2,
    cutoff_ms: i64,
) -> bool {
    wall_snapshot_grade(snapshot, cutoff_ms, true)
}

fn current_qualified_wall(wall: &WallObservationV2, cutoff_ms: i64) -> bool {
    // Legacy producers could leave a vanished candidate in Forming. State alone
    // is not evidence of current visibility; a reappearance balances a disappearance.
    wall.disappeared_count == wall.reappeared_count
        && wall.current_quantity > 0.0
        && wall
            .book_presence
            .as_ref()
            .is_none_or(|p| p.visible && p.qualified_as_wall && p.observed_at_ms <= cutoff_ms)
        && matches!(
            wall.state,
            WallLifecycleStateV2::Forming
                | WallLifecycleStateV2::Standing
                | WallLifecycleStateV2::Approached
                | WallLifecycleStateV2::Executing
                | WallLifecycleStateV2::Refilling
        )
}

fn wall_records_complete(
    snapshot: &LiquidityApiSnapshotV2,
    cutoff_ms: i64,
    current_view: bool,
) -> bool {
    snapshot.walls.iter().all(|wall| {
        // An ignored residual cannot be selected or contribute interpretation
        // counts. Keep a complete active wall on the SAME side: never manufacture
        // a trained null-side encoding merely to bypass pending attribution.
        let unrelated_pending_residual = current_view
            && wall
                .book_presence
                .as_ref()
                .is_some_and(|p| !p.qualified_as_wall && p.observed_at_ms <= cutoff_ms)
            && matches!(
                wall.interpretation,
                WallInterpretationV2::Unresolved | WallInterpretationV2::Unclassified
            )
            && snapshot.walls.iter().any(|candidate| {
                candidate.side == wall.side
                    && !candidate.attribution_pending
                    && current_qualified_wall(candidate, cutoff_ms)
            });
        wall.observed_at.timestamp_millis() <= cutoff_ms
            && wall.sources_fresh
            && wall.depth_sequence_continuous
            && (!wall.attribution_pending || unrelated_pending_residual)
    })
}

fn wall_snapshot_grade(
    snapshot: &LiquidityApiSnapshotV2,
    cutoff_ms: i64,
    current_view: bool,
) -> bool {
    const MAX_WALL_AGE_MS: i64 = 2_000;
    let generated_at_ms = snapshot.generated_at.timestamp_millis();
    let topology_at_ms = snapshot
        .topology_observed_at
        .map(|timestamp| timestamp.timestamp_millis());
    snapshot.schema_version == "liquidity_api_snapshot.v2"
        && snapshot.symbol == "BTCUSDT"
        && snapshot.warmed_up
        && snapshot.depth_sequence_continuous
        && (0..=MAX_WALL_AGE_MS).contains(&cutoff_ms.saturating_sub(generated_at_ms))
        && topology_at_ms.is_some_and(|observed_at_ms| {
            (0..=MAX_WALL_AGE_MS).contains(&cutoff_ms.saturating_sub(observed_at_ms))
        })
        && [
            snapshot.depth_age_ms,
            snapshot.book_ticker_age_ms,
            snapshot.agg_trade_age_ms,
        ]
        .into_iter()
        .all(|age_ms| age_ms.is_some_and(|age| (0..=MAX_WALL_AGE_MS).contains(&age)))
        && wall_records_complete(snapshot, cutoff_ms, current_view)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DynamicWallFrameV1 {
    pub schema_version: String,
    pub cutoff_ms: i64,
    pub latest_snapshot_ms: i64,
    pub history_span_ms: i64,
    pub bid_vacuum_count: usize,
    pub ask_vacuum_count: usize,
    pub bid: Option<DynamicWallSideV1>,
    pub ask: Option<DynamicWallSideV1>,
    pub quality_reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DynamicWallSideV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub book_presence: Option<trading_core::liquidity_wall_v2::WallBookPresenceV1>,
    pub side: LiquiditySide,
    pub wall_id: String,
    pub visible_wall_count: usize,
    pub confirmed_wall_count: usize,
    pub absorbing_wall_count: usize,
    pub iceberg_wall_count: usize,
    pub suspected_spoof_count: usize,
    pub current_distance_bps: f64,
    pub peak_notional_usdt: f64,
    pub history_ms: i64,
    pub approach_bps: f64,
    pub quantity_change_ratio: f64,
    pub retreat_elasticity_per_bps: f64,
    pub wall_price_move_bps: f64,
    pub relative_distance_change_bps: f64,
    pub moved_count_delta: u32,
    pub execution_ratio: f64,
    pub cancellation_ratio: f64,
    pub refill_ratio: f64,
    pub refill_latency_upper_bound_ms: Option<i64>,
    pub refill_cycle_evidence_min: u32,
    pub refill_resilience: f64,
    pub attack_quantity: f64,
    pub opposite_quantity: f64,
    pub net_pressure_share: f64,
    pub aligned_displacement_bps: f64,
    pub response_efficiency_bps: f64,
}

fn wall_snapshot_is_causal_history(
    snapshot: &LiquidityApiSnapshotV2,
    cutoff_ms: i64,
    current_view: bool,
) -> bool {
    snapshot.schema_version == "liquidity_api_snapshot.v2"
        && snapshot.symbol == "BTCUSDT"
        && snapshot.generated_at.timestamp_millis() <= cutoff_ms
        && snapshot.warmed_up
        && snapshot.depth_sequence_continuous
        && [
            snapshot.depth_age_ms,
            snapshot.book_ticker_age_ms,
            snapshot.agg_trade_age_ms,
        ]
        .into_iter()
        .all(|age_ms| age_ms.is_some_and(|age| (0..=2_000).contains(&age)))
        && wall_records_complete(snapshot, cutoff_ms, current_view)
}

pub fn build_dynamic_wall_frame(
    snapshots: &[LiquidityApiSnapshotV2],
    trades: &[TradeEvent],
    cutoff_ms: i64,
    reference_price: f64,
) -> Option<DynamicWallFrameV1> {
    build_wall_frame(snapshots, trades, cutoff_ms, reference_price, false)
}

pub(crate) fn build_current_qualified_wall_frame(
    snapshots: &[LiquidityApiSnapshotV2],
    trades: &[TradeEvent],
    cutoff_ms: i64,
    reference_price: f64,
) -> Option<DynamicWallFrameV1> {
    build_wall_frame(snapshots, trades, cutoff_ms, reference_price, true)
}

fn build_wall_frame(
    snapshots: &[LiquidityApiSnapshotV2],
    trades: &[TradeEvent],
    cutoff_ms: i64,
    reference_price: f64,
    current_view: bool,
) -> Option<DynamicWallFrameV1> {
    if !reference_price.is_finite() || reference_price <= 0.0 {
        return None;
    }
    let causal = snapshots
        .iter()
        .filter(|snapshot| wall_snapshot_is_causal_history(snapshot, cutoff_ms, current_view))
        .filter(|snapshot| snapshot.generated_at.timestamp_millis() >= cutoff_ms - 60_000)
        .collect::<Vec<_>>();
    let latest = causal
        .iter()
        .rev()
        .copied()
        .find(|snapshot| wall_snapshot_grade(snapshot, cutoff_ms, current_view))?;
    let latest_ms = latest.generated_at.timestamp_millis();
    let first_ms = causal.first().map_or(latest_ms, |snapshot| {
        snapshot.generated_at.timestamp_millis()
    });
    let vacuum_count = |side| {
        latest
            .vacuum_regions
            .iter()
            .filter(|region| region.side == side)
            .count()
    };
    let mut quality_reasons = Vec::new();
    if causal.len() < 2 {
        quality_reasons.push("WALL_HISTORY_TOO_SHORT".into());
    }
    Some(DynamicWallFrameV1 {
        schema_version: "dynamic_wall_frame.v1".into(),
        cutoff_ms,
        latest_snapshot_ms: latest_ms,
        history_span_ms: latest_ms.saturating_sub(first_ms),
        bid_vacuum_count: vacuum_count(LiquiditySide::Below),
        ask_vacuum_count: vacuum_count(LiquiditySide::Above),
        bid: build_dynamic_wall_side(
            &causal,
            latest,
            trades,
            cutoff_ms,
            reference_price,
            LiquiditySide::Below,
        ),
        ask: build_dynamic_wall_side(
            &causal,
            latest,
            trades,
            cutoff_ms,
            reference_price,
            LiquiditySide::Above,
        ),
        quality_reasons,
    })
}

fn build_dynamic_wall_side(
    history: &[&LiquidityApiSnapshotV2],
    latest: &LiquidityApiSnapshotV2,
    trades: &[TradeEvent],
    cutoff_ms: i64,
    reference_price: f64,
    side: LiquiditySide,
) -> Option<DynamicWallSideV1> {
    let walls = latest
        .walls
        .iter()
        .filter(|wall| wall.side == side)
        .collect::<Vec<_>>();
    let is_active = |wall: &WallObservationV2| current_qualified_wall(wall, cutoff_ms);
    let current = walls
        .iter()
        .copied()
        .filter(|wall| is_active(wall))
        .min_by(|left, right| {
            left.current_distance_bps
                .total_cmp(&right.current_distance_bps)
        })
        .or_else(|| {
            walls
                .iter()
                .copied()
                .max_by_key(|wall| wall.observed_at.timestamp_millis())
        })?;
    let previous = history.iter().rev().skip(1).find_map(|snapshot| {
        snapshot
            .walls
            .iter()
            .find(|wall| wall.wall_id == current.wall_id)
    });
    let peak = current.peak_quantity.max(f64::EPSILON);
    let (
        history_ms,
        approach_bps,
        quantity_change_ratio,
        wall_price_move_bps,
        relative_distance_change_bps,
        moved_count_delta,
    ): (i64, f64, f64, f64, f64, u32) = previous.map_or((0, 0.0, 0.0, 0.0, 0.0, 0), |old| {
        let old_quantity = old.current_quantity.max(f64::EPSILON);
        (
            current
                .observed_at
                .timestamp_millis()
                .saturating_sub(old.observed_at.timestamp_millis()),
            (old.current_distance_bps - current.current_distance_bps).max(0.0),
            (current.current_quantity - old.current_quantity) / old_quantity,
            10_000.0 * (current.inner_price / old.inner_price - 1.0),
            current.current_distance_bps - old.current_distance_bps,
            current.moved_count.saturating_sub(old.moved_count),
        )
    });
    let retreat_elasticity_per_bps = if approach_bps > f64::EPSILON {
        (-quantity_change_ratio).max(0.0) / approach_bps
    } else {
        0.0
    };
    let execution_ratio = current.matched_trade_quantity.max(0.0) / peak;
    let cancellation_ratio = current.estimated_cancelled_quantity.max(0.0) / peak;
    let refill_ratio = if current.matched_trade_quantity > f64::EPSILON {
        current.refilled_quantity.max(0.0) / current.matched_trade_quantity
    } else {
        0.0
    };
    let refill_latency_upper_bound_ms = previous.and_then(|old| {
        (current.refilled_quantity > old.refilled_quantity
            && current.matched_trade_quantity >= old.matched_trade_quantity
            && old.matched_trade_quantity > 0.0)
            .then(|| {
                current
                    .observed_at
                    .timestamp_millis()
                    .saturating_sub(old.observed_at.timestamp_millis())
            })
    });
    let refill_resilience = refill_latency_upper_bound_ms.map_or(0.0, |latency| {
        refill_ratio * (-(latency.max(0) as f64) / 1_000.0).exp()
    });
    let (attack_quantity, opposite_quantity, aligned_displacement_bps) =
        wall_attack_response(trades, cutoff_ms, reference_price, side);
    let total = attack_quantity + opposite_quantity;
    let net_pressure_share = if total > f64::EPSILON {
        (attack_quantity - opposite_quantity) / total
    } else {
        0.0
    };
    let response_efficiency_bps = aligned_displacement_bps / (net_pressure_share.abs() + 0.10);
    let count_interpretation = |target| {
        walls
            .iter()
            .filter(|wall| wall.interpretation == target)
            .count()
    };
    Some(DynamicWallSideV1 {
        book_presence: current.book_presence.clone(),
        side,
        wall_id: current.wall_id.clone(),
        visible_wall_count: walls.iter().filter(|wall| is_active(wall)).count(),
        confirmed_wall_count: count_interpretation(WallInterpretationV2::ConfirmedLiquidity),
        absorbing_wall_count: count_interpretation(WallInterpretationV2::AbsorbingLiquidity),
        iceberg_wall_count: count_interpretation(WallInterpretationV2::PossibleIceberg),
        suspected_spoof_count: count_interpretation(WallInterpretationV2::SuspectedSpoof),
        current_distance_bps: current.current_distance_bps,
        peak_notional_usdt: current.peak_notional_usdt,
        history_ms,
        approach_bps,
        quantity_change_ratio,
        retreat_elasticity_per_bps,
        wall_price_move_bps,
        relative_distance_change_bps,
        moved_count_delta,
        execution_ratio,
        cancellation_ratio,
        refill_ratio,
        refill_latency_upper_bound_ms,
        refill_cycle_evidence_min: if current
            .evidence
            .contains(&WallEvidenceReasonV2::MultipleExecutionRefillCycles)
        {
            2
        } else if current
            .evidence
            .contains(&WallEvidenceReasonV2::ExecutionRefillCycleObserved)
        {
            1
        } else {
            0
        },
        refill_resilience,
        attack_quantity,
        opposite_quantity,
        net_pressure_share,
        aligned_displacement_bps,
        response_efficiency_bps,
    })
}

fn wall_attack_response(
    trades: &[TradeEvent],
    cutoff_ms: i64,
    reference_price: f64,
    side: LiquiditySide,
) -> (f64, f64, f64) {
    let window = trades
        .iter()
        .filter(|trade| trade.time_ms > cutoff_ms - 5_000 && trade.time_ms <= cutoff_ms)
        .collect::<Vec<_>>();
    let mut aggressive_buy = 0.0;
    let mut aggressive_sell = 0.0;
    for trade in &window {
        if trade.buyer_maker {
            aggressive_sell += trade.quantity.max(0.0);
        } else {
            aggressive_buy += trade.quantity.max(0.0);
        }
    }
    let last_price = window.last().map_or(reference_price, |trade| trade.price);
    let first_price = window.first().map_or(reference_price, |trade| trade.price);
    let raw_displacement = if first_price > f64::EPSILON {
        10_000.0 * (last_price / first_price - 1.0)
    } else {
        0.0
    };
    match side {
        LiquiditySide::Above => (aggressive_buy, aggressive_sell, raw_displacement),
        LiquiditySide::Below => (aggressive_sell, aggressive_buy, -raw_displacement),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShockObservation {
    pub schema_version: String,
    pub event_id: String,
    pub window_start_ms: i64,
    pub phase_ms: i64,
    pub cutoff_ms: i64,
    pub observed_at_ms: i64,
    pub target_ms: i64,
    pub entry_price: f64,
    pub prefix_direction: f64,
    pub state: ShockState,
    pub triggered: bool,
    pub state_input: StateSample,
    pub frozen_features: TradeShockFeatures,
    pub multi_scale: Vec<FlowWindow>,
    #[serde(default)]
    pub wall_v2_snapshot: Option<LiquidityApiSnapshotV2>,
    #[serde(default)]
    pub dynamic_wall: Option<DynamicWallFrameV1>,
    #[serde(default)]
    pub dynamic_wall_unavailable_reason: Option<String>,
    pub actionable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShockSettlement {
    pub schema_version: String,
    pub event_id: String,
    pub target_ms: i64,
    pub recorded_at_ms: i64,
    pub terminal_price: f64,
    pub terminal_return_bps: f64,
    pub reversal: bool,
    pub continuation: bool,
    pub mae_bps: f64,
    pub mfe_bps: f64,
    pub actionable: bool,
}

fn prior_trade(events: &[TradeEvent], time_ms: i64) -> Result<&TradeEvent> {
    events
        .iter()
        .rev()
        .find(|event| event.time_ms <= time_ms)
        .context("missing prior trade")
}

fn state_input(features: &TradeShockFeatures, cutoff_ms: i64) -> Result<StateSample> {
    Ok(StateSample {
        time_ms: cutoff_ms,
        pressure: features.windows[0].net_pressure_share,
        pressure_acceleration: features.pressure_acceleration_5_vs_15(),
        aligned_response_change: features
            .response_change_5_vs_15()
            .context("zero pressure has undefined response change")?,
        short_displacement_bps: features.windows[0].displacement_bps,
        medium_pressure: features.windows[1].net_pressure_share,
    })
}

pub fn evaluate_phase(
    candidate: &FrozenShockCandidate,
    events: &[TradeEvent],
    window_start_ms: i64,
    phase_ms: i64,
    observed_at_ms: i64,
) -> Result<ShockObservation> {
    candidate.validate()?;
    ensure!(
        matches!(phase_ms, 120_000 | 180_000),
        "unsupported prospective phase"
    );
    let cutoff_ms = window_start_ms + phase_ms;
    ensure!(
        cutoff_ms > candidate.inspected_through_ms
            && (cutoff_ms + 1_000..=cutoff_ms + 2_000).contains(&observed_at_ms),
        "phase is not prospective or missed its deadline"
    );
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].time_ms < pair[1].time_ms
                || (pair[0].time_ms == pair[1].time_ms
                    && pair[0].aggregate_id < pair[1].aggregate_id)
        }),
        "trades are not strictly ordered"
    );
    let strike = prior_trade(events, window_start_ms)?;
    let entry = prior_trade(events, cutoff_ms)?;
    ensure!(
        cutoff_ms - entry.time_ms <= 3_000 && entry.price != strike.price,
        "stale entry or flat prefix direction"
    );
    let prefix_direction = if entry.price > strike.price {
        1.0
    } else {
        -1.0
    };
    let frozen_events = events
        .iter()
        .filter(|event| event.time_ms > cutoff_ms - 30_000 && event.time_ms <= cutoff_ms)
        .cloned()
        .collect::<Vec<_>>();
    let sidecar_events = events
        .iter()
        .filter(|event| event.time_ms > cutoff_ms - 60_000 && event.time_ms <= cutoff_ms)
        .cloned()
        .collect::<Vec<_>>();
    let frozen_features = trade_shock_features(&frozen_events, cutoff_ms)?;
    let state_input = state_input(&frozen_features, cutoff_ms)?;
    let state = candidate.classify(&state_input)?;
    let multi_scale =
        multi_scale_flow_windows(&sidecar_events, cutoff_ms, &MULTI_SCALE_HORIZONS_MS)?;
    Ok(ShockObservation {
        schema_version: PROTOCOL.into(),
        event_id: format!("shock-oos:BTCUSDT:{window_start_ms}:{phase_ms}"),
        window_start_ms,
        phase_ms,
        cutoff_ms,
        observed_at_ms,
        target_ms: cutoff_ms + candidate.selected_horizon_ms,
        entry_price: entry.price,
        prefix_direction,
        triggered: state == candidate.selected_state,
        state,
        state_input,
        frozen_features,
        multi_scale,
        wall_v2_snapshot: None,
        dynamic_wall: None,
        dynamic_wall_unavailable_reason: None,
        actionable: false,
    })
}

pub fn settle_observation(
    observation: &ShockObservation,
    future: &[TradeEvent],
    recorded_at_ms: i64,
) -> Result<ShockSettlement> {
    ensure!(
        recorded_at_ms >= observation.target_ms + 1_000
            && recorded_at_ms <= observation.target_ms + 2_000,
        "settlement deadline missed"
    );
    let HorizonOutcome {
        terminal_return_bps,
        reversal,
        continuation,
        mae_bps,
        mfe_bps,
        ..
    } = horizon_outcome(
        future,
        observation.cutoff_ms,
        observation.entry_price,
        observation.prefix_direction,
        observation.target_ms - observation.cutoff_ms,
    )?;
    let terminal = prior_trade(future, observation.target_ms)?;
    Ok(ShockSettlement {
        schema_version: PROTOCOL.into(),
        event_id: observation.event_id.clone(),
        target_ms: observation.target_ms,
        recorded_at_ms,
        terminal_price: terminal.price,
        terminal_return_bps,
        reversal,
        continuation,
        mae_bps,
        mfe_bps,
        actionable: false,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::shock_response::{FrozenShockCandidate, ShockState, StateThresholds, TradeEvent};
    use chrono::{TimeZone, Utc};
    use trading_core::{
        liquidity_domain::LiquiditySide,
        liquidity_wall_v2::{
            LiquidityApiSnapshotV2, WallEvidenceReasonV2, WallInterpretationV2,
            WallLifecycleStateV2, WallObservationV2,
        },
    };

    pub(crate) fn wall_snapshot(generated_at_ms: i64) -> LiquidityApiSnapshotV2 {
        LiquidityApiSnapshotV2 {
            trade_input: None,
            aggregate_depth: None,
            adaptive_depth: None,
            near_book: None,
            schema_version: "liquidity_api_snapshot.v2".into(),
            generated_at: Utc.timestamp_millis_opt(generated_at_ms).single().unwrap(),
            symbol: "BTCUSDT".into(),
            run_id: "wall-run".into(),
            config_hash: "wall-config".into(),
            warmed_up: true,
            trustworthy_bid_coverage_bps: 50.0,
            trustworthy_ask_coverage_bps: 50.0,
            topology_observed_at: Some(Utc.timestamp_millis_opt(generated_at_ms).single().unwrap()),
            depth_sequence_continuous: true,
            depth_age_ms: Some(10),
            book_ticker_age_ms: Some(10),
            agg_trade_age_ms: Some(10),
            pending_attributions: 0,
            persistence_paused_low_disk: false,
            persistence_available_bytes: Some(1_000_000),
            persistence_last_error: None,
            persistence_worker_running: true,
            persistence_topology_rows_rejected: 0,
            persistence_topology_logical_bytes: 0,
            persistence_topology_compressed_bytes: 0,
            persistence_topology_compression_ratio: None,
            persistence_topology_projected_bytes_per_day: None,
            bid_segments: Vec::new(),
            ask_segments: Vec::new(),
            vacuum_regions: Vec::new(),
            walls: Vec::new(),
        }
    }

    #[test]
    fn physically_present_subthreshold_wall_is_not_a_frozen_expert_candidate() {
        let mut snapshot = wall_snapshot(10_000);
        let mut order = wall(
            10_000,
            LiquiditySide::Below,
            99.99,
            1.0,
            100.0,
            100.0,
            0.0,
            0.0,
            0.0,
        );
        order.book_presence = Some(trading_core::liquidity_wall_v2::WallBookPresenceV1 {
            observed_at_ms: 10_000,
            depth_update_id: 7,
            visible: true,
            qualified_as_wall: false,
        });
        snapshot.walls.push(order);
        let frame =
            build_dynamic_wall_frame(&[snapshot.clone(), snapshot], &[], 10_000, 100.0).unwrap();
        assert_eq!(frame.bid.unwrap().visible_wall_count, 0);
    }

    pub(crate) fn wall(
        observed_at_ms: i64,
        side: LiquiditySide,
        price: f64,
        distance_bps: f64,
        current_quantity: f64,
        peak_quantity: f64,
        matched_trade_quantity: f64,
        estimated_cancelled_quantity: f64,
        refilled_quantity: f64,
    ) -> WallObservationV2 {
        WallObservationV2 {
            book_presence: None,
            wall_id: "wall-1".into(),
            observed_at: Utc.timestamp_millis_opt(observed_at_ms).single().unwrap(),
            side,
            inner_price: price,
            outer_price: price,
            current_quantity,
            min_quantity: current_quantity,
            max_quantity: peak_quantity,
            peak_quantity,
            current_notional_usdt: current_quantity * price,
            min_notional_usdt: current_quantity * price,
            max_notional_usdt: peak_quantity * price,
            peak_notional_usdt: peak_quantity * price,
            side_notional_share: 0.10,
            segment_notional_share: 0.50,
            local_median_multiple: 5.0,
            side_notional_rank: 1,
            side_notional_percentile: 0.99,
            notional_before_wall: 10_000.0,
            notional_after_wall: 20_000.0,
            opposite_cumulative_notional_ratio: Some(2.0),
            initial_distance_bps: 10.0,
            current_distance_bps: distance_bps,
            minimum_distance_bps: distance_bps,
            added_quantity: refilled_quantity,
            estimated_cancelled_quantity,
            matched_trade_quantity,
            refilled_quantity,
            appeared_count: 1,
            disappeared_count: 0,
            reappeared_count: 0,
            moved_count: 0,
            consecutive_updates: 4,
            first_depth_update_id: 1,
            last_depth_update_id: 2,
            first_aggregate_trade_id: Some(1),
            last_aggregate_trade_id: Some(2),
            state: WallLifecycleStateV2::Approached,
            interpretation: WallInterpretationV2::Unclassified,
            evidence: vec![WallEvidenceReasonV2::PriceApproachedWall],
            attribution_pending: false,
            sources_fresh: true,
            depth_sequence_continuous: true,
            config_hash: "wall-config".into(),
        }
    }

    #[test]
    fn dynamic_wall_does_not_count_disappeared_legacy_forming_wall_as_active() {
        let cutoff = 720_000;
        let mut snapshot = wall_snapshot(cutoff - 100);
        let mut gone = wall(
            cutoff - 100,
            LiquiditySide::Above,
            100.5,
            0.01,
            50.0,
            100.0,
            0.0,
            50.0,
            0.0,
        );
        gone.state = WallLifecycleStateV2::Forming;
        gone.consecutive_updates = 1;
        gone.disappeared_count = 1;
        snapshot.walls.push(gone.clone());
        let frame = build_dynamic_wall_frame(&[snapshot.clone()], &[], cutoff, 100.0).unwrap();
        assert_eq!(frame.ask.unwrap().visible_wall_count, 0);

        let mut live = gone.clone();
        live.wall_id = "current-wall".into();
        live.disappeared_count = 0;
        live.current_distance_bps = 5.0;
        snapshot.walls.push(live);
        let frame = build_dynamic_wall_frame(&[snapshot.clone()], &[], cutoff, 100.0).unwrap();
        assert_eq!(frame.ask.unwrap().wall_id, "current-wall");

        snapshot.walls[0].reappeared_count = 1;
        let frame = build_dynamic_wall_frame(&[snapshot], &[], cutoff, 100.0).unwrap();
        assert_eq!(frame.ask.unwrap().wall_id, gone.wall_id);
    }

    #[test]
    fn dynamic_wall_frame_uses_only_causal_snapshots_and_measures_retreat() {
        let cutoff = 720_000;
        let mut earlier = wall_snapshot(cutoff - 1_000);
        earlier.walls.push(wall(
            cutoff - 1_000,
            LiquiditySide::Above,
            101.0,
            10.0,
            100.0,
            100.0,
            0.0,
            0.0,
            0.0,
        ));
        let mut latest = wall_snapshot(cutoff - 100);
        latest.walls.push(wall(
            cutoff - 100,
            LiquiditySide::Above,
            100.5,
            5.0,
            50.0,
            100.0,
            5.0,
            45.0,
            0.0,
        ));
        let mut future = wall_snapshot(cutoff + 1);
        future.walls.push(wall(
            cutoff + 1,
            LiquiditySide::Above,
            99.0,
            1.0,
            1.0,
            100.0,
            5.0,
            94.0,
            0.0,
        ));

        let frame = build_dynamic_wall_frame(
            &[earlier, latest, future],
            &trades(cutoff, false),
            cutoff,
            101.0,
        )
        .unwrap();
        let ask = frame.ask.expect("ask feature");
        assert_eq!(frame.latest_snapshot_ms, cutoff - 100);
        assert_eq!(ask.wall_id, "wall-1");
        assert!((ask.approach_bps - 5.0).abs() < 1e-9);
        assert!((ask.quantity_change_ratio + 0.5).abs() < 1e-9);
        assert!((ask.retreat_elasticity_per_bps - 0.1).abs() < 1e-9);
        assert!((ask.wall_price_move_bps + 49.504_950_495).abs() < 1e-6);
    }

    #[test]
    fn dynamic_wall_frame_regularizes_zero_pressure_and_measures_refill_resilience() {
        let cutoff = 720_000;
        let mut earlier = wall_snapshot(cutoff - 1_000);
        earlier.walls.push(wall(
            cutoff - 1_000,
            LiquiditySide::Below,
            99.0,
            10.0,
            80.0,
            100.0,
            20.0,
            0.0,
            0.0,
        ));
        let mut latest = wall_snapshot(cutoff - 100);
        latest.walls.push(wall(
            cutoff - 100,
            LiquiditySide::Below,
            99.0,
            8.0,
            95.0,
            100.0,
            20.0,
            0.0,
            15.0,
        ));
        let flat_flow = vec![TradeEvent {
            aggregate_id: 1,
            time_ms: cutoff - 100,
            price: 100.0,
            quantity: 0.0,
            buyer_maker: false,
        }];

        let frame =
            build_dynamic_wall_frame(&[earlier, latest], &flat_flow, cutoff, 100.0).unwrap();
        let bid = frame.bid.expect("bid feature");
        assert!(bid.response_efficiency_bps.is_finite());
        assert_eq!(bid.response_efficiency_bps, 0.0);
        assert_eq!(bid.refill_latency_upper_bound_ms, Some(900));
        assert!(bid.refill_resilience > 0.0 && bid.refill_resilience < 0.75);
    }

    fn candidate() -> FrozenShockCandidate {
        FrozenShockCandidate {
            schema_version: "shock_exhaustion_candidate.v1".into(),
            candidate_id: "fixture".into(),
            symbol: "BTCUSDT".into(),
            feature_protocol: "shock_response_features.v1".into(),
            state_protocol: "shock_state_classifier.v1".into(),
            training_start_ms: 1,
            training_end_ms: 100,
            inspected_through_ms: 100,
            thresholds: StateThresholds {
                pressure_abs: 0.5,
                response_change_abs: 1.0,
                trained_through_ms: 100,
                training_rows: 128,
            },
            selected_state: ShockState::ExhaustionAbsorption,
            selected_horizon_ms: 300_000,
            dataset_sha256: "a".repeat(64),
            sources_sha256: "b".repeat(64),
            model_code_sha256: "c".repeat(64),
            calibrated: false,
            actionable: false,
            release_ready: false,
        }
    }

    fn trades(cutoff: i64, short_sell: bool) -> Vec<TradeEvent> {
        let mut result = vec![TradeEvent {
            aggregate_id: 1,
            time_ms: 600_000,
            price: 99.0,
            quantity: 1.0,
            buyer_maker: false,
        }];
        result.extend((0..=60).map(|offset| {
            let in_short = offset >= 56;
            TradeEvent {
                aggregate_id: offset as u64 + 2,
                time_ms: cutoff - 60_000 + offset * 1_000,
                price: if in_short {
                    101.0
                } else {
                    100.0 + offset as f64 * 0.01
                },
                quantity: if in_short { 10.0 } else { 1.0 },
                buyer_maker: short_sell && in_short,
            }
        }));
        result
    }

    #[test]
    fn every_eligible_phase_produces_an_observation_with_sidecar_scales() {
        let cutoff = 720_000;
        let observation = evaluate_phase(
            &candidate(),
            &trades(cutoff, false),
            600_000,
            120_000,
            cutoff + 1_000,
        )
        .unwrap();
        assert_eq!(observation.phase_ms, 120_000);
        assert_eq!(
            observation
                .multi_scale
                .iter()
                .map(|w| w.horizon_ms)
                .collect::<Vec<_>>(),
            MULTI_SCALE_HORIZONS_MS
        );
        assert!(!observation.actionable);
    }

    #[test]
    fn v3_dynamic_wall_sidecar_cannot_change_frozen_trigger() {
        assert_eq!(PROTOCOL, "shock_candidate_future_oos.v3");
        let cutoff = 720_000;
        let baseline = evaluate_phase(
            &candidate(),
            &trades(cutoff, false),
            600_000,
            120_000,
            cutoff + 1_000,
        )
        .unwrap();
        let mut with_wall = baseline.clone();
        with_wall.dynamic_wall = Some(DynamicWallFrameV1 {
            schema_version: "dynamic_wall_frame.v1".into(),
            cutoff_ms: cutoff,
            latest_snapshot_ms: cutoff - 100,
            history_span_ms: 900,
            bid_vacuum_count: 0,
            ask_vacuum_count: 0,
            bid: None,
            ask: None,
            quality_reasons: vec![],
        });
        assert_eq!(baseline.state, with_wall.state);
        assert_eq!(baseline.triggered, with_wall.triggered);
        assert_eq!(baseline.frozen_features, with_wall.frozen_features);
    }

    #[test]
    fn settlement_labels_reversal_relative_to_frozen_prefix_direction() {
        let cutoff = 720_000;
        let observation = evaluate_phase(
            &candidate(),
            &trades(cutoff, false),
            600_000,
            120_000,
            cutoff + 1_000,
        )
        .unwrap();
        let mut future = vec![TradeEvent {
            aggregate_id: 999,
            time_ms: cutoff + 300_000,
            price: observation.entry_price - 1.0,
            quantity: 1.0,
            buyer_maker: true,
        }];
        let settlement = settle_observation(&observation, &mut future, cutoff + 301_000).unwrap();
        assert!(settlement.reversal);
        assert_eq!(settlement.target_ms, cutoff + 300_000);
    }

    #[test]
    fn cli_progress_refreshes_when_counts_change_without_status_change() {
        let prior = ProgressSnapshot {
            collection: None,
            status: "COLLECTING".into(),
            observations: 0,
            settlements: 0,
            pending_settlements: 0,
            unavailable_settlements: 0,
            wall_settlements: 0,
            wall_pending_settlements: 0,
            wall_quarantined: 0,
            trade_only_observations: 0,
            triggers: 0,
            market_spinner_index: 0,
            market_stalled_ms: None,
            supervisor: None,
            failed_retest: None,
        };
        let current = ProgressSnapshot {
            collection: None,
            status: "COLLECTING".into(),
            observations: 1,
            settlements: 0,
            pending_settlements: 1,
            unavailable_settlements: 0,
            wall_settlements: 0,
            wall_pending_settlements: 0,
            wall_quarantined: 0,
            trade_only_observations: 1,
            triggers: 0,
            market_spinner_index: 1,
            market_stalled_ms: None,
            supervisor: None,
            failed_retest: None,
        };
        assert!(should_emit_progress(Some(&prior), &current));
        assert!(!should_emit_progress(Some(&current), &current));
    }

    #[test]
    fn noninteractive_progress_ignores_animation_and_countdown_ticks() {
        let prior = ProgressSnapshot {
            collection: None,
            status: "WAITING_FOR_FULL_GRADE".into(),
            observations: 10,
            settlements: 9,
            pending_settlements: 1,
            unavailable_settlements: 0,
            wall_settlements: 8,
            wall_pending_settlements: 1,
            wall_quarantined: 0,
            trade_only_observations: 1,
            triggers: 2,
            market_spinner_index: 1,
            market_stalled_ms: Some(500),
            supervisor: Some(SupervisorProgressSnapshot {
                phase: "DEGRADED_GRACE".into(),
                remaining_ms: Some(9_000),
                blockers: vec!["DEPTH_UNAVAILABLE".into()],
            }),
            failed_retest: None,
        };
        let mut animation_tick = prior.clone();
        animation_tick.market_spinner_index = 2;
        animation_tick.market_stalled_ms = Some(1_000);
        animation_tick.supervisor.as_mut().unwrap().remaining_ms = Some(8_500);

        assert!(!should_emit_noninteractive_progress(
            Some(&prior),
            &animation_tick
        ));

        let mut recovered = animation_tick.clone();
        recovered.market_stalled_ms = None;
        assert!(should_emit_noninteractive_progress(
            Some(&animation_tick),
            &recovered
        ));

        let mut new_sample = animation_tick.clone();
        new_sample.observations += 1;
        assert!(should_emit_noninteractive_progress(
            Some(&animation_tick),
            &new_sample
        ));
    }

    #[test]
    fn cli_progress_separates_history_and_live_without_terminal_control_codes() {
        let progress = ProgressSnapshot {
            collection: None,
            status: "COLLECTING".into(),
            observations: 211,
            settlements: 209,
            pending_settlements: 1,
            unavailable_settlements: 1,
            wall_settlements: 17,
            wall_pending_settlements: 2,
            wall_quarantined: 3,
            trade_only_observations: 189,
            triggers: 4,
            market_spinner_index: 0,
            market_stalled_ms: None,
            supervisor: Some(SupervisorProgressSnapshot {
                phase: "COLLECTING".into(),
                remaining_ms: None,
                blockers: vec![],
            }),
            failed_retest: Some(FailedRetestProgressSnapshot {
                historical_settled_episodes: 876,
                historical_settled_checkpoints: 1_681,
                historical_independent_ten_minute_episodes: 61,
                seeded_episodes: 211,
                settled_episodes: 142,
                independent_ten_minute_episodes: 17,
                active_episodes: 2,
                failed_retests: 3,
                breakthroughs: 4,
                pending_settlements: 5,
                unavailable_settlements: 6,
                qualified_joint: 120,
                qualified_joint_episodes: 72,
                trade_baseline_only: 16,
                quarantined: 6,
            }),
        };
        let line = progress_line(&progress);
        assert_eq!(
            line,
            "状态 COLLECTING | 样本开放 | 恢复 --\n成交基线  [██████░░░░░░░░░░░░░░░░░░░░░░] 209/1000 20.9% | 待结算1 | 隔离1\nWall联合  [░░░░░░░░░░░░░░░░░░░░░░░░░░░░] 17/1000 1.7% | 待结算2 | 隔离3 | 成交旁路189\nV6历史事件 [█████████████████████████░░░] 876/1000 87.6% | checkpoint 1681 | 独立10m 61\nV6实时联合 [██░░░░░░░░░░░░░░░░░░░░░░░░░░] 72/1000 7.2% | checkpoint 120 | 独立10m 17 | 成交旁路16 | 隔离6 | 待结算5\n事件状态   冲击211 | 活跃2 | 失败重测3 | 突破4 | 不可用6\n行情 ⠋ 流动 | 反扫触发4 | COLLECTING"
        );
        assert!(line.contains("V6实时联合"));
        assert!(line.contains("72/1000"));
        assert!(line.contains("V6历史事件"));
        assert!(line.contains("checkpoint 120"));
        assert!(line.contains("独立10m 17"));
        assert_eq!(line.lines().count(), 7);
        assert!(!line.contains(['\r', '\x1b']));
    }

    #[test]
    fn cli_progress_restores_multilane_sample_bars_without_gate_noise() {
        let progress = ProgressSnapshot {
            collection: None,
            status: "WAITING_FOR_FULL_GRADE".into(),
            observations: 211,
            settlements: 209,
            pending_settlements: 1,
            unavailable_settlements: 1,
            wall_settlements: 17,
            wall_pending_settlements: 2,
            wall_quarantined: 3,
            trade_only_observations: 189,
            triggers: 4,
            market_spinner_index: 0,
            market_stalled_ms: Some(2_000),
            supervisor: Some(SupervisorProgressSnapshot {
                phase: "PAUSED".into(),
                remaining_ms: Some(28_000),
                blockers: vec!["DEPTH_UNAVAILABLE".into(), "WALL_NOT_READY".into()],
            }),
            failed_retest: Some(FailedRetestProgressSnapshot {
                historical_settled_episodes: 876,
                historical_settled_checkpoints: 1_681,
                historical_independent_ten_minute_episodes: 61,
                seeded_episodes: 211,
                settled_episodes: 142,
                independent_ten_minute_episodes: 17,
                active_episodes: 2,
                failed_retests: 3,
                breakthroughs: 4,
                pending_settlements: 5,
                unavailable_settlements: 6,
                qualified_joint: 120,
                qualified_joint_episodes: 72,
                trade_baseline_only: 16,
                quarantined: 6,
            }),
        };

        let line = progress_line(&progress);
        assert!(line.contains("成交基线  ["));
        assert!(line.contains("Wall联合  ["));
        assert!(line.contains("V6历史事件 ["));
        assert!(line.contains("V6实时联合 ["));
        assert!(line.contains("状态 PAUSED | 样本冻结 | 恢复 28.0s"));
        assert!(!line.contains("DEPTH_UNAVAILABLE"));
        assert!(!line.contains("WALL_NOT_READY"));
    }

    #[test]
    fn cli_progress_caps_sample_target_without_hiding_actual_counts() {
        let zero = progress_line(&ProgressSnapshot {
            collection: None,
            status: "WARMING_UP".into(),
            observations: 0,
            settlements: 0,
            pending_settlements: 0,
            unavailable_settlements: 0,
            wall_settlements: 0,
            wall_pending_settlements: 0,
            wall_quarantined: 0,
            trade_only_observations: 0,
            triggers: 0,
            market_spinner_index: 0,
            market_stalled_ms: None,
            supervisor: None,
            failed_retest: None,
        });
        assert_eq!(
            zero,
            "状态 WARMING_UP | 监督 -- | 恢复 --\n成交基线  [░░░░░░░░░░░░░░░░░░░░░░░░░░░░] 0/1000 0.0% | 待结算0 | 隔离0\nWall联合  [░░░░░░░░░░░░░░░░░░░░░░░░░░░░] 0/1000 0.0% | 待结算0 | 隔离0 | 成交旁路0\n事件链  未启用\n行情 ⠋ 流动 | 反扫触发0 | WARMING_UP"
        );

        let beyond_target = progress_line(&ProgressSnapshot {
            collection: None,
            status: "COLLECTING".into(),
            observations: 1_205,
            settlements: 1_204,
            pending_settlements: 1,
            unavailable_settlements: 0,
            wall_settlements: 1_050,
            wall_pending_settlements: 1,
            wall_quarantined: 2,
            trade_only_observations: 152,
            triggers: 19,
            market_spinner_index: 4,
            market_stalled_ms: Some(2_300),
            supervisor: None,
            failed_retest: None,
        });
        assert!(beyond_target.contains("1204/1000 100.0%"));
        assert!(beyond_target.contains("1050/1000 100.0%"));
        assert!(beyond_target.contains("待结算1 | 隔离2 | 成交旁路152"));
    }

    #[test]
    fn wall_snapshot_must_be_causal_fresh_and_execution_grade() {
        let cutoff_ms = 720_000;
        let valid = wall_snapshot(cutoff_ms - 250);
        assert!(wall_snapshot_is_training_grade(&valid, cutoff_ms));

        let future = wall_snapshot(cutoff_ms + 1);
        assert!(!wall_snapshot_is_training_grade(&future, cutoff_ms));

        let mut stale = wall_snapshot(cutoff_ms - 2_001);
        stale.depth_age_ms = Some(2_001);
        assert!(!wall_snapshot_is_training_grade(&stale, cutoff_ms));

        let mut discontinuous = valid;
        discontinuous.depth_sequence_continuous = false;
        assert!(!wall_snapshot_is_training_grade(&discontinuous, cutoff_ms));
    }

    #[test]
    fn interactive_progress_replaces_the_existing_multiline_block() {
        let progress = ProgressSnapshot {
            collection: None,
            status: "COLLECTING".into(),
            observations: 211,
            settlements: 209,
            pending_settlements: 1,
            unavailable_settlements: 1,
            wall_settlements: 17,
            wall_pending_settlements: 2,
            wall_quarantined: 3,
            trade_only_observations: 189,
            triggers: 4,
            market_spinner_index: 0,
            market_stalled_ms: None,
            supervisor: None,
            failed_retest: None,
        };
        let first = terminal_progress_frame(&progress, false);
        assert!(first.starts_with("\r\x1b[2K状态"));
        assert_eq!(first.matches("\x1b[1A").count(), 0);

        let replacement = terminal_progress_frame(&progress, true);
        assert_eq!(replacement.matches("\x1b[1A").count(), 4);
        assert!(replacement.ends_with("COLLECTING"));
    }

    #[test]
    fn interactive_progress_clears_every_rendered_line_with_history() {
        let progress = ProgressSnapshot {
            collection: None,
            status: "COLLECTING".into(),
            observations: 211,
            settlements: 209,
            pending_settlements: 1,
            unavailable_settlements: 1,
            wall_settlements: 17,
            wall_pending_settlements: 2,
            wall_quarantined: 3,
            trade_only_observations: 189,
            triggers: 4,
            market_spinner_index: 0,
            market_stalled_ms: None,
            supervisor: None,
            failed_retest: Some(FailedRetestProgressSnapshot {
                historical_settled_episodes: 876,
                historical_settled_checkpoints: 1_681,
                historical_independent_ten_minute_episodes: 61,
                seeded_episodes: 211,
                settled_episodes: 142,
                independent_ten_minute_episodes: 17,
                active_episodes: 2,
                failed_retests: 3,
                breakthroughs: 4,
                pending_settlements: 5,
                unavailable_settlements: 6,
                qualified_joint: 120,
                qualified_joint_episodes: 72,
                trade_baseline_only: 16,
                quarantined: 6,
            }),
        };

        let replacement = terminal_progress_frame(&progress, true);
        assert_eq!(replacement.matches("\x1b[1A").count(), 6);
    }

    #[test]
    fn market_spinner_advances_only_when_aggregate_trade_id_changes() {
        assert_eq!(advance_market_spinner(None, Some(100), 0), (Some(100), 1));
        assert_eq!(
            advance_market_spinner(Some(100), Some(100), 1),
            (Some(100), 1)
        );
        assert_eq!(
            advance_market_spinner(Some(100), Some(101), 1),
            (Some(101), 2)
        );
        assert_eq!(advance_market_spinner(Some(101), None, 2), (Some(101), 2));
    }
}
