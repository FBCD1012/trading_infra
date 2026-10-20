//! Receipt-causal adapter for local midpoint depth. This does not assert that
//! Binance's historical bookDepth reference-price convention is identical.
use crate::historical_dynamic_enhancement::{
    range_features_from_phases, DepthPoint, DynamicInference, FittedFamily, RangeFeatures,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use trading_core::{liquidity_wall_v2::LiquidityApiSnapshotV2, range_depth::RangeDepthV1};

/// Compact API receipt evidence; persist this alongside any eventual inference.
/// Missing/partial observations are barriers, not discarded rows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReceivedRangeDepth {
    pub received_at_ms: i64,
    pub generated_at_ms: i64,
    pub source_schema: String,
    pub symbol: String,
    /// Producer process from HTTP, never inferred from the wall engine ID.
    #[serde(default)]
    pub source_run_id: Option<String>,
    /// Wall engine generation; checked independently across all phases.
    pub run_id: String,
    pub config_hash: String,
    pub depth_sequence_continuous: bool,
    pub depth_age_ms: Option<i64>,
    pub depth: Option<RangeDepthV1>,
}

impl ReceivedRangeDepth {
    pub fn from_snapshot(snapshot: &LiquidityApiSnapshotV2, received_at_ms: i64) -> Self {
        Self {
            received_at_ms,
            generated_at_ms: snapshot.generated_at.timestamp_millis(),
            source_schema: snapshot.schema_version.clone(),
            symbol: snapshot.symbol.clone(),
            source_run_id: None,
            run_id: snapshot.run_id.clone(),
            config_hash: snapshot.config_hash.clone(),
            depth_sequence_continuous: snapshot.depth_sequence_continuous,
            depth_age_ms: snapshot.depth_age_ms,
            depth: snapshot.aggregate_depth.clone(),
        }
    }

    pub fn from_sourced_snapshot(
        response: &trading_infra::liquidity_wall_v2_client::SourcedWallSnapshot,
        received_at_ms: i64,
    ) -> Self {
        let mut observation = Self::from_snapshot(&response.snapshot, received_at_ms);
        observation.source_run_id = response.source_run_id.clone();
        observation
    }
}

/// Feature/inference seam, not release approval. Caller must still pin the
/// matching historical M2/M3/Path/joint identities and pass source acceptance.
/// An unavailable depth phase preserves the joint probability exactly; it
/// never silently switches to another family or supplies partial ranges.
pub fn predict_received_range(
    model: &FittedFamily,
    matching_joint_trade_inputs: &[f64],
    history: &[ReceivedRangeDepth],
    start_ms: i64,
    symbol: &str,
    max_age_ms: i64,
) -> Result<DynamicInference> {
    ensure!(
        model.family == "trade_range_depth",
        "LIVE_RANGE_MODEL_FAMILY"
    );
    match project_range_depth(history, start_ms, symbol, max_age_ms) {
        Ok(depth) => model.predict_dynamic(matching_joint_trade_inputs, Some(&depth), None),
        Err(e) => model.predict_dynamic(matching_joint_trade_inputs, None, Some(e.to_string())),
    }
}

/// Identical 12-value mathematical transform to historical research, with
/// additional live completeness, receipt clock, freshness and lineage checks.
/// The caller must supply all received observations (including invalid ones).
pub fn project_range_depth(
    history: &[ReceivedRangeDepth],
    start_ms: i64,
    symbol: &str,
    max_age_ms: i64,
) -> Result<RangeFeatures> {
    ensure!(
        start_ms >= 0 && (0..=60_000).contains(&max_age_ms),
        "RANGE_DEPTH_POLICY"
    );
    ensure!(
        history
            .windows(2)
            .all(|p| p[0].received_at_ms <= p[1].received_at_ms),
        "RANGE_DEPTH_RECEIPT_ORDER"
    );
    let mut selected = Vec::with_capacity(3);
    for offset in [0, 120_000, 180_000] {
        let cutoff = start_ms
            .checked_add(offset)
            .context("RANGE_DEPTH_CLOCK_OVERFLOW")?;
        let at = history
            .partition_point(|p| p.received_at_ms <= cutoff)
            .checked_sub(1)
            .context("RANGE_DEPTH_MISSING_PHASE")?;
        let o = &history[at];
        validate(o, cutoff, symbol, max_age_ms)?;
        selected.push(o);
    }
    let first = selected[0];
    let certificate = first.depth.as_ref().unwrap().snapshot_coverage;
    for pair in selected.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        ensure!(
            a.run_id == b.run_id && a.config_hash == b.config_hash,
            "RANGE_DEPTH_SOURCE_CHANGED"
        );
        let (da, db) = (a.depth.as_ref().unwrap(), b.depth.as_ref().unwrap());
        ensure!(
            db.snapshot_coverage == certificate,
            "RANGE_DEPTH_SNAPSHOT_CHANGED"
        );
        ensure!(
            db.depth_update_id > da.depth_update_id
                && db.exchange_event_at_ms > da.exchange_event_at_ms,
            "RANGE_DEPTH_SEQUENCE_REGRESSION"
        );
    }
    let points = selected
        .iter()
        .map(|o| {
            let d = o.depth.as_ref().unwrap();
            DepthPoint {
                time_ms: d.exchange_event_at_ms,
                bid: d.bands.map(|b| b.bid.notional_usdt),
                ask: d.bands.map(|b| b.ask.notional_usdt),
            }
        })
        .collect::<Vec<_>>();
    // Do not select again by event time: a late M3 receipt may carry an M2
    // timestamp but was never available to the M2 observation.
    range_features_from_phases([&points[0], &points[1], &points[2]])
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RangePhaseDiagnostic {
    pub phase: &'static str,
    pub rejection: Option<String>,
    /// A signed cross-machine clock observation, NOT a network latency or an
    /// estimated clock offset. Null when the original evidence is unavailable.
    pub exchange_minus_received_ms: Option<i64>,
}

/// Read-only diagnostics from the *saved* phase receipts, not live replacement
/// data. Validate every phase even when inference stopped at the first one.
/// These are per-phase checks, not a substitute for cross-phase admission.
/// Legacy records lacking phase audit return no diagnostics, never fabricated
/// success. No persisted prediction or gate is changed by this projection.
pub fn recorded_phase_diagnostics(row: &serde_json::Value) -> Vec<RangePhaseDiagnostic> {
    let Some(audit) = row["phase_audit"].as_array() else {
        return Vec::new();
    };
    let Some(start) = row["window_start_ms"].as_i64() else {
        return Vec::new();
    };
    [("M0", 0), ("M2", 120000), ("M3", 180000)]
        .into_iter()
        .enumerate()
        .map(|(index, (phase, offset))| {
            let observation = audit
                .get(index)
                .filter(|value| !value.is_null())
                .context("RANGE_DEPTH_MISSING_PHASE")
                .and_then(|value| {
                    serde_json::from_value::<ReceivedRangeDepth>(value.clone())
                        .map_err(|_| anyhow::anyhow!("RANGE_PHASE_AUDIT_INVALID"))
                });
            let exchange_minus_received_ms = observation
                .as_ref()
                .ok()
                .and_then(|o| o.depth.as_ref())
                .and_then(|d| d.exchange_event_at_ms.checked_sub(d.received_at_ms));
            let result = observation.and_then(|o| {
                let cutoff = start.checked_add(offset).context("RANGE_DEPTH_CLOCK")?;
                validate(&o, cutoff, "BTCUSDT", 60_000)
            });
            RangePhaseDiagnostic {
                phase,
                rejection: result.err().map(|e| e.to_string()),
                exchange_minus_received_ms,
            }
        })
        .collect()
}

fn validate(o: &ReceivedRangeDepth, cutoff: i64, symbol: &str, max_age: i64) -> Result<()> {
    ensure!(
        o.source_schema == "liquidity_api_snapshot.v2"
            && o.symbol == symbol
            && !o.run_id.is_empty()
            && !o.config_hash.is_empty(),
        "RANGE_DEPTH_SOURCE_IDENTITY"
    );
    ensure!(o.depth_sequence_continuous, "RANGE_DEPTH_SEQUENCE_GAP");
    let d = o.depth.as_ref().context("RANGE_DEPTH_UNAVAILABLE")?;
    ensure!(
        d.schema_version == "range_depth.v1"
            && d.reference_price_kind == "best_bid_ask_midpoint"
            && d.reference_mid_price.is_finite()
            && d.reference_mid_price > 0.0,
        "RANGE_DEPTH_CONTRACT"
    );
    ensure!(
        0 <= d.exchange_event_at_ms
            && d.exchange_event_at_ms <= d.received_at_ms
            && d.received_at_ms <= o.generated_at_ms
            && o.generated_at_ms <= o.received_at_ms
            && o.received_at_ms <= cutoff,
        "RANGE_DEPTH_CLOCK"
    );
    ensure!(
        cutoff - d.exchange_event_at_ms <= max_age
            // The HTTP service may already age this field at read time while
            // preserving generated_at. The absolute clock check above is the
            // cutoff-time bound; do not age the cached duration a second time.
            && o.depth_age_ms.is_some_and(|age| age >= 0 && age <= max_age),
        "RANGE_DEPTH_STALE"
    );
    let c = d.snapshot_coverage.context("RANGE_DEPTH_UNCERTIFIED")?;
    ensure!(
        c.valid() && c.snapshot_update_id <= d.depth_update_id,
        "RANGE_DEPTH_CERTIFICATE"
    );
    ensure!(
        d.bands.map(|b| b.radius_bps) == [20, 100, 200],
        "RANGE_DEPTH_BANDS"
    );
    for b in &d.bands {
        let fraction = f64::from(b.radius_bps) / 10_000.0;
        ensure!(
            b.bid.coverage_complete
                && b.ask.coverage_complete
                && c.bid_floor_price <= d.reference_mid_price * (1.0 - fraction)
                && c.ask_ceiling_price >= d.reference_mid_price * (1.0 + fraction),
            "RANGE_DEPTH_PARTIAL"
        );
        ensure!(
            [b.bid, b.ask].iter().all(|s| s.quantity.is_finite()
                && s.quantity >= 0.0
                && s.notional_usdt.is_finite()
                && s.notional_usdt >= 0.0)
                && (b.bid.notional_usdt + b.ask.notional_usdt).is_finite()
                && b.bid.notional_usdt + b.ask.notional_usdt > 0.0,
            "RANGE_DEPTH_VALUES"
        );
    }
    ensure!(
        d.bands
            .windows(2)
            .all(|p| p[0].bid.notional_usdt <= p[1].bid.notional_usdt
                && p[0].ask.notional_usdt <= p[1].ask.notional_usdt
                && p[0].bid.quantity <= p[1].bid.quantity
                && p[0].ask.quantity <= p[1].ask.quantity
                && p[0].bid.level_count <= p[1].bid.level_count
                && p[0].ask.level_count <= p[1].ask.level_count),
        "RANGE_DEPTH_NONMONOTONE"
    );
    Ok(())
}
