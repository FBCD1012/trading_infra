//! Standalone prospective frozen RAW Path inference. No training or trading.
use crate::{
    fixed_joint_model::FrozenPath,
    fixed_joint_oos::{merge_trades, DEADLINE_MS, GRACE_MS, MAXIMUM_POINT_TRADE_AGE_MS, WINDOW_MS},
    ten_minute_path_risk_v2::project_non_crossing_quantiles,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
};
use trading_core::{
    liquidity_service::AggTradeSnapshot,
    path_structure_raw_v2::{
        PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    },
    raw_path_features::{prefix_features, FEATURE_NAMES},
};
use trading_infra::{path_structure_sources::PathStructureLiquidityFacts, storage::atomic_json};

pub const PROTOCOL: &str = "raw_path_live_prediction.v1";

pub fn build_sha() -> String {
    let mut h = Sha256::new();
    for b in [
        include_bytes!("raw_path_live.rs").as_slice(),
        include_bytes!("fixed_joint_model.rs").as_slice(),
        include_bytes!("../../trading-core/src/raw_path_features.rs").as_slice(),
        include_bytes!("fixed_joint_oos.rs").as_slice(),
        include_bytes!("../../trading-infra/src/path_structure_sources.rs").as_slice(),
    ] {
        h.update(b);
    }
    format!("{:x}", h.finalize())
}

pub fn load_model(path: &Path) -> Result<FrozenPath> {
    Ok(load_model_bound(path)?.0)
}

/// Bind parsing and identity to the same immutable byte snapshot.
pub fn load_model_bound(path: &Path) -> Result<(FrozenPath, String)> {
    let bytes = fs::read(path)
        .with_context(|| format!("failed to read path artifact {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_slice(&bytes)?;
    ensure!(
        v["label_reference"] == "phase_price" && v["projection"] == "clip_nonnegative_then_sort",
        "PATH_LABEL_OR_PROJECTION_MISMATCH"
    );
    let model: FrozenPath = serde_json::from_value(v)?;
    model.validate()?;
    Ok((model, format!("{:x}", Sha256::digest(bytes))))
}

/// Exactly the frozen trainer's clip-then-sort inference, without direction bases.
pub fn predict_phase(
    model: &FrozenPath,
    phase: i64,
    features: &[f64],
) -> Result<([f64; 3], [f64; 3])> {
    model.validate()?;
    ensure!(
        [120, 180].contains(&phase)
            && features.len() == FEATURE_NAMES.len()
            && features.iter().all(|v| v.is_finite()),
        "INVALID_PATH_PHASE_FEATURES"
    );
    let mut sides = Vec::new();
    for side in ["up", "down"] {
        let head = model
            .heads
            .iter()
            .find(|h| h.phase == phase && h.side == side)
            .context("PATH_HEAD_MISSING")?;
        let q = if head.models.is_empty() {
            head.constants
        } else {
            [
                head.models[0].predict(features)?,
                head.models[1].predict(features)?,
                head.models[2].predict(features)?,
            ]
        };
        ensure!(q.iter().all(|v| v.is_finite()), "NONFINITE_PATH_OUTPUT");
        sides.push(project_non_crossing_quantiles(q.map(|v| v.max(0.))));
    }
    Ok((sides[0], sides[1]))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathPrediction {
    pub schema_version: String,
    pub event_id: String,
    pub symbol: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub phase_seconds: i64,
    pub feature_as_of_ms: i64,
    pub prediction_time_ms: i64,
    pub reference_price: f64,
    pub label_reference: String,
    pub quantiles: [f64; 3],
    pub up_bps: [f64; 3],
    pub down_bps: [f64; 3],
    pub features: Vec<f64>,
    pub first_trade_id: u64,
    pub last_trade_id: u64,
    pub maximum_received_at_ms: i64,
    pub source_generated_at_ms: i64,
    pub model_sha256: String,
    pub build_sha: String,
    pub session_id: String,
    pub run_id: String,
    pub source_session_id: Option<String>,
    pub source_run_id: Option<String>,
    pub source_event_id: Option<String>,
    pub calibrated: bool,
    pub actionable: bool,
}
impl PathPrediction {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == PROTOCOL
                && self.symbol == "BTCUSDT"
                && [120, 180].contains(&self.phase_seconds)
                && self.window_start_ms % WINDOW_MS == 0
                && self.target_settlement_ms == self.window_start_ms + WINDOW_MS
                && self.feature_as_of_ms == self.window_start_ms + self.phase_seconds * 1000
                && (self.feature_as_of_ms + GRACE_MS..=self.feature_as_of_ms + DEADLINE_MS)
                    .contains(&self.prediction_time_ms)
                && self.maximum_received_at_ms <= self.prediction_time_ms
                && self.source_generated_at_ms <= self.prediction_time_ms
                && self.reference_price.is_finite()
                && self.reference_price > 0.
                && self.label_reference == "phase_price"
                && self.quantiles == [0.5, 0.8, 0.95]
                && !self.actionable
                && !self.calibrated
                && self.features.len() == FEATURE_NAMES.len()
                && self.features.iter().all(|v| v.is_finite())
                && [&self.up_bps, &self.down_bps]
                    .iter()
                    .all(|q| q.iter().all(|v| v.is_finite() && *v >= 0.)
                        && q.windows(2).all(|w| w[0] <= w[1]))
                && self.first_trade_id <= self.last_trade_id
                && !self.event_id.is_empty()
                && !self.session_id.is_empty()
                && !self.run_id.is_empty(),
            "INVALID_PATH_PREDICTION"
        );
        Ok(())
    }
}

struct Active {
    observation: Observation,
    points: Vec<Point>,
    connected_at_ms: i64,
    source_run_id: Option<String>,
}
pub struct PathLive {
    model: FrozenPath,
    model_sha256: String,
    build: String,
    session: String,
    run: String,
    process_started_ms: i64,
    observed_from_ms: i64,
    last_attempted_window: i64,
    trades: BTreeMap<u64, AggTradeSnapshot>,
    active: Option<Active>,
    clock: Option<fn() -> i64>,
    pub status: String,
}
impl PathLive {
    pub fn new(
        model: FrozenPath,
        model_sha256: String,
        now: i64,
        session: String,
        run: String,
    ) -> Result<Self> {
        model.validate()?;
        ensure!(
            now >= 0 && !session.is_empty() && !run.is_empty(),
            "INVALID_PATH_PROCESS_IDENTITY"
        );
        Ok(Self {
            model,
            model_sha256,
            build: build_sha(),
            session,
            run,
            process_started_ms: now,
            observed_from_ms: now,
            last_attempted_window: now.div_euclid(WINDOW_MS) * WINDOW_MS,
            trades: BTreeMap::new(),
            active: None,
            clock: None,
            status: "WAITING_NEXT_WINDOW".into(),
        })
    }
    pub fn set_clock(&mut self, clock: fn() -> i64) {
        self.clock = Some(clock);
    }
    fn completed_at(&self, now: i64) -> i64 {
        self.clock.map_or(now, |c| c().max(now))
    }
    fn reject(&mut self, now: i64, reason: &str) {
        let window = self
            .active
            .take()
            .map_or(now.div_euclid(WINDOW_MS) * WINDOW_MS, |a| {
                a.observation.window_start_ms
            });
        self.last_attempted_window = self.last_attempted_window.max(window);
        let status = format!("DEGRADED:{reason}");
        if self.status != status {
            tracing::warn!(event_code="analysis.evaluate.rejected",module="raw-path-live",window_id=%window,rejection_reason=reason,"path inference window rejected");
        }
        self.status = status;
    }
    pub fn disconnected(&mut self, now: i64) {
        self.reject(now, "SOURCE_UNAVAILABLE");
        self.trades.clear();
        self.observed_from_ms = now;
    }
    fn latest(&self, ts: i64) -> Option<&AggTradeSnapshot> {
        self.trades
            .values()
            .filter(|t| t.ts.timestamp_millis() <= ts)
            .max_by_key(|t| (t.ts.timestamp_millis(), t.aggregate_trade_id))
    }
    pub fn tick(
        &mut self,
        facts: &PathStructureLiquidityFacts,
        now: i64,
    ) -> Result<Vec<PathPrediction>> {
        let connected = (|| -> Result<i64> {
            ensure!(
                facts.symbol == "BTCUSDT"
                    && facts.generated_at_ms <= now
                    && now - facts.generated_at_ms <= DEADLINE_MS,
                "SOURCE_SYMBOL_OR_CLOCK_INVALID"
            );
            let t = facts
                .agg_trade_transport
                .as_ref()
                .context("AGGTRADE_TRANSPORT_UNAVAILABLE")?;
            ensure!(
                t.schema_version == "agg_trade_transport.v1"
                    && t.observed_at_ms <= now
                    && now - t.observed_at_ms <= DEADLINE_MS,
                "AGGTRADE_TRANSPORT_CLOCK_INVALID"
            );
            ensure!(
                t.connected && t.outage_started_ms.is_none(),
                "AGGTRADE_DISCONNECTED"
            );
            let connected = t
                .connected_at_ms
                .context("AGGTRADE_TRANSPORT_UNAVAILABLE")?;
            ensure!(
                connected <= t.observed_at_ms,
                "AGGTRADE_TRANSPORT_CLOCK_INVALID"
            );
            if let Some(a) = &self.active {
                ensure!(
                    a.connected_at_ms == connected && a.source_run_id == facts.source_run_id,
                    "AGGTRADE_CONNECTION_CHANGED"
                );
            }
            Ok(connected)
        })();
        let connected = match connected {
            Ok(c) => c,
            Err(e) => {
                self.reject(now, &e.to_string());
                self.trades.clear();
                self.observed_from_ms = now;
                return Ok(Vec::new());
            }
        };
        let old_last = self.trades.keys().next_back().copied();
        if self
            .active
            .as_ref()
            .and_then(|a| a.points.last())
            .is_some_and(|p| {
                facts.recent_agg_trades.iter().any(|t| {
                    old_last.is_some_and(|id| t.aggregate_trade_id.is_some_and(|next| next > id))
                        && t.ts.timestamp_millis() <= p.second_ms
                })
            })
        {
            self.reject(now, "LATE_TRADE_AFTER_SECOND_FREEZE");
        }
        self.trades
            .retain(|_, t| t.ts.timestamp_millis() >= now - WINDOW_MS - 10000);
        if let Err(e) = merge_trades(&mut self.trades, &facts.recent_agg_trades, now) {
            self.reject(now, &e.to_string());
            self.trades.clear();
            self.observed_from_ms = now;
            return Ok(Vec::new());
        }
        match self.latest(now) {
            None => {
                self.reject(now, "SOURCE_TRADE_MISSING");
                return Ok(Vec::new());
            }
            // Active prefixes use the frozen second's age below, exactly as training.
            // The one-second receive grace is not extra price staleness at feature as-of.
            Some(t)
                if self.active.is_none()
                    && now - t.ts.timestamp_millis() > MAXIMUM_POINT_TRADE_AGE_MS =>
            {
                self.reject(now, "SOURCE_TRADE_STALE");
                return Ok(Vec::new());
            }
            _ => {}
        }
        let start = now.div_euclid(WINDOW_MS) * WINDOW_MS;
        if start > self.last_attempted_window && now >= start + GRACE_MS {
            self.last_attempted_window = start;
            if let Err(e) = self.freeze(start, now, connected, facts) {
                self.reject(now, &e.to_string());
            }
        }
        let mut out = Vec::new();
        if self.active.is_some() {
            if let Err(e) = self.advance(facts, now, &mut out) {
                self.reject(now, &e.to_string());
            }
        }
        Ok(out)
    }
    fn freeze(
        &mut self,
        start: i64,
        now: i64,
        connected: i64,
        facts: &PathStructureLiquidityFacts,
    ) -> Result<()> {
        ensure!(
            start > self.process_started_ms
                && start > self.model.selected_through_ms
                && self.observed_from_ms <= start
                && connected <= start
                && (start + GRACE_MS..=start + DEADLINE_MS).contains(&now),
            "T0_LATE_OR_NOT_PROSPECTIVE"
        );
        let t = self.latest(start).context("T0_TRADE_MISSING")?;
        ensure!(
            start - t.ts.timestamp_millis() <= DEADLINE_MS,
            "T0_TRADE_STALE"
        );
        let observation = Observation {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: format!("raw-path-live:BTCUSDT:{start}"),
            symbol: facts.symbol.clone(),
            window_start_ms: start,
            target_settlement_ms: start + WINDOW_MS,
            observation_time_ms: start,
            strike_price: t.price,
            source_as_of_ms: t.ts.timestamp_millis(),
            source_age_ms: start - t.ts.timestamp_millis(),
            source_sequence_continuous: true,
            config_hash: PROTOCOL.into(),
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: self.build.clone(),
            actionable: false,
        };
        observation.validate()?;
        ensure!(
            self.completed_at(now) <= start + DEADLINE_MS,
            "COMPUTE_DEADLINE_MISSED"
        );
        self.active = Some(Active {
            observation,
            points: Vec::new(),
            connected_at_ms: connected,
            source_run_id: facts.source_run_id.clone(),
        });
        self.status = "OBSERVING_PREFIX".into();
        Ok(())
    }
    fn advance(
        &mut self,
        facts: &PathStructureLiquidityFacts,
        now: i64,
        out: &mut Vec<PathPrediction>,
    ) -> Result<()> {
        let mut a = self.active.take().context("NO_ACTIVE_PATH_WINDOW")?;
        let start = a.observation.window_start_ms;
        while a.points.len() <= 180 {
            let second = start + a.points.len() as i64 * 1000;
            if now < second + GRACE_MS {
                break;
            }
            ensure!(now <= second + DEADLINE_MS, "SECOND_DEADLINE_MISSED");
            let t = self.latest(second).context("SECOND_TRADE_MISSING")?;
            ensure!(
                second - t.ts.timestamp_millis() <= MAXIMUM_POINT_TRADE_AGE_MS,
                "SECOND_TRADE_STALE"
            );
            let (mut buy, mut sell, mut count, mut max) = (0., 0., 0, 0.0_f64);
            for t in self.trades.values().filter(|t| {
                second - 1000 < t.ts.timestamp_millis() && t.ts.timestamp_millis() <= second
            }) {
                let v = t.price * t.quantity;
                if t.aggressive_buy {
                    buy += v;
                } else {
                    sell += v;
                }
                max = max.max(v);
                count += 1;
            }
            a.points.push(Point {
                schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                event_id: a.observation.event_id.clone(),
                window_start_ms: start,
                target_settlement_ms: start + WINDOW_MS,
                second_ms: second,
                as_of_ms: t.ts.timestamp_millis(),
                reference_price: t.price,
                signed_distance_to_strike_bps: (t.price / a.observation.strike_price - 1.) * 10000.,
                aggressive_buy_notional: buy,
                aggressive_sell_notional: sell,
                trade_count: count,
                max_trade_notional: max,
                source_age_ms: second - t.ts.timestamp_millis(),
                sequence_continuous: true,
                valid: true,
                collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                collector_build_sha: self.build.clone(),
                actionable: false,
            });
            let phase = a.points.len() as i64 - 1;
            if [120, 180].contains(&phase) {
                let features = prefix_features(&a.observation, &a.points, phase)?;
                let (up_bps, down_bps) = predict_phase(&self.model, phase, &features)?;
                let selected = self
                    .trades
                    .iter()
                    .filter(|(_, t)| t.ts.timestamp_millis() <= second)
                    .collect::<Vec<_>>();
                let decision = self.completed_at(now);
                ensure!(decision <= second + DEADLINE_MS, "COMPUTE_DEADLINE_MISSED");
                let p = PathPrediction {
                    schema_version: PROTOCOL.into(),
                    event_id: format!("{}:{phase}", a.observation.event_id),
                    symbol: "BTCUSDT".into(),
                    window_start_ms: start,
                    target_settlement_ms: start + WINDOW_MS,
                    phase_seconds: phase,
                    feature_as_of_ms: second,
                    prediction_time_ms: decision,
                    reference_price: t.price,
                    label_reference: "phase_price".into(),
                    quantiles: [0.5, 0.8, 0.95],
                    up_bps,
                    down_bps,
                    features,
                    first_trade_id: *selected.first().context("EMPTY_PHASE_TRADES")?.0,
                    last_trade_id: *selected.last().unwrap().0,
                    maximum_received_at_ms: selected
                        .iter()
                        .map(|(_, t)| t.local_received_at.timestamp_millis())
                        .max()
                        .unwrap(),
                    source_generated_at_ms: facts.generated_at_ms,
                    model_sha256: self.model_sha256.clone(),
                    build_sha: self.build.clone(),
                    session_id: self.session.clone(),
                    run_id: self.run.clone(),
                    source_session_id: facts.source_session_id.clone(),
                    source_run_id: facts.source_run_id.clone(),
                    source_event_id: facts.source_event_id.clone(),
                    calibrated: false,
                    actionable: false,
                };
                p.validate()?;
                out.push(p);
                tracing::info!(event_code="analysis.evaluate.completed",module="raw-path-live",window_id=%start,phase,model_id=%self.model_sha256,"frozen path phase inferred");
            }
        }
        if a.points.len() > 180 {
            self.status = "PREDICTED_WAITING_NEXT_WINDOW".into();
        } else {
            self.active = Some(a);
        }
        Ok(())
    }
}

/// Separate single-writer inference ledger; never touches RAW collector state.
pub struct PredictionSink {
    file: File,
    output: std::path::PathBuf,
    model_sha256: String,
    seen: BTreeSet<String>,
}
impl PredictionSink {
    pub fn open(output: &Path, model_sha256: &str) -> Result<Self> {
        fs::create_dir_all(output)?;
        let manifest = output.join("manifest.json");
        if manifest.exists() {
            let v: serde_json::Value = atomic_json::read(&manifest)?;
            ensure!(
                v["schema_version"] == PROTOCOL && v["model_sha256"] == model_sha256,
                "PATH_OUTPUT_MODEL_MISMATCH"
            );
        } else {
            ensure!(
                !output.join("predictions.jsonl").exists(),
                "PATH_LEDGER_WITHOUT_MANIFEST"
            );
            atomic_json::write_pretty_fully_durable(
                &manifest,
                &serde_json::json!({"schema_version":PROTOCOL,"model_sha256":model_sha256,"build_sha":build_sha(),"actionable":false}),
            )?;
        }
        let path = output.join("predictions.jsonl");
        let mut seen = BTreeSet::new();
        if path.exists() {
            for line in BufReader::new(File::open(&path)?).lines() {
                let p: PathPrediction = serde_json::from_str(&line?)?;
                p.validate()?;
                ensure!(
                    p.model_sha256 == model_sha256 && seen.insert(p.event_id),
                    "INVALID_PATH_LEDGER_IDENTITY"
                );
            }
        }
        Ok(Self {
            file: OpenOptions::new().create(true).append(true).open(path)?,
            output: output.into(),
            model_sha256: model_sha256.into(),
            seen,
        })
    }
    pub fn persist(&mut self, p: &PathPrediction) -> Result<()> {
        p.validate()?;
        ensure!(
            p.model_sha256 == self.model_sha256 && !self.seen.contains(&p.event_id),
            "PATH_PREDICTION_DUPLICATE_OR_MODEL_MISMATCH"
        );
        let mut bytes = serde_json::to_vec(p)?;
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.file.sync_data()?;
        self.seen.insert(p.event_id.clone());
        atomic_json::write_pretty_fully_durable(&self.output.join("latest.json"), p)?;
        tracing::info!(event_code="research.persist.completed",module="raw-path-live",window_id=%p.window_start_ms,event_id=%p.event_id,model_id=%p.model_sha256,"path prediction durably recorded");
        Ok(())
    }
}
