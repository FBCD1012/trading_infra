//! Prospective frozen RAW Path interaction OOS; no model fitting or trading.
use crate::{
    fixed_joint_model::FrozenPath,
    raw_joint_model::{probability_metrics, sha, Evidence, Window},
    raw_path_model::PhaseRow,
    ten_minute_m2::{validate_m2_model, FrozenM2ProbabilityModel, M2Candidate},
    vision_m0_replay::pre_t0_volatility,
};
use anyhow::{ensure, Context, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use trading_core::{
    liquidity_service::AggTradeSnapshot,
    path_structure_raw_v2::{
        PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    },
    raw_joint_probability::{fusion_feature_names, fusion_features, LogisticModel},
    raw_path_features::prefix_features,
};
use trading_infra::{
    path_structure_sources::PathStructureLiquidityFacts,
    storage::{
        atomic_json,
        csv::parse_line,
        managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
    },
};

pub const PROTOCOL: &str = "fixed_joint_future_oos.v2";
pub const WINDOW_MS: i64 = 600000;
pub const GRACE_MS: i64 = 1000;
pub const DEADLINE_MS: i64 = 2000;
/// Match the training RAW collector's last-price policy; not a processing deadline.
pub const MAXIMUM_POINT_TRADE_AGE_MS: i64 = 3000;
const MAX_TRADES: usize = 1_000_000;

pub fn build_sha() -> String {
    let mut digest = Sha256::new();
    for source in [
        include_bytes!("fixed_joint_oos.rs").as_slice(),
        include_bytes!("../../trading-core/src/raw_path_features.rs").as_slice(),
        include_bytes!("../../trading-core/src/raw_joint_probability.rs").as_slice(),
        include_bytes!("fixed_joint_model.rs").as_slice(),
        include_bytes!("dynamic_joint_live/features.rs").as_slice(),
        include_bytes!("dynamic_joint_live/bundle.rs").as_slice(),
        include_bytes!("dynamic_joint_live/recorder.rs").as_slice(),
        include_bytes!("dynamic_joint_live/model.rs").as_slice(),
        include_bytes!("available_trade_live.rs").as_slice(),
        include_bytes!("available_joint_data.rs").as_slice(),
        include_bytes!("observable_depth_training.rs").as_slice(),
        include_bytes!("live_range_depth.rs").as_slice(),
        include_bytes!("historical_dynamic_enhancement.rs").as_slice(),
        include_bytes!("dynamic_wall_gate.rs").as_slice(),
        include_bytes!("../../trading-infra/src/path_structure_sources.rs").as_slice(),
    ] {
        digest.update(source);
    }
    format!("{:x}", digest.finalize())
}

pub fn collection_identity(artifact_path: &Path) -> Result<Value> {
    Ok(json!({
        "schema_version": PROTOCOL,
        "model_sha256": sha(artifact_path)?,
        "build_sha": build_sha(),
        "variant": "interactive_path",
        "calibrated": false,
        "grace_ms": GRACE_MS,
        "deadline_ms": DEADLINE_MS,
        "maximum_point_trade_age_ms": MAXIMUM_POINT_TRADE_AGE_MS,
        "input_policy": "trade_stream_transport_and_continuity.v1",
        "symbol": "BTCUSDT",
        "m0_mode": "cached_closed_minutes_or_causal_trade_reconstruction",
        "interior_quiet_policy": "local_observed_drained_stream_v1",
        "actionable": false
    }))
}

pub fn collection_generation_key(artifact_path: &Path) -> Result<String> {
    let identity = collection_identity(artifact_path)?;
    let model = identity["model_sha256"]
        .as_str()
        .context("collection identity model SHA missing")?;
    let build = identity["build_sha"]
        .as_str()
        .context("collection identity build SHA missing")?;
    ensure!(
        [model, build].iter().all(|value| {
            value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        }),
        "COLLECTION_GENERATION_IDENTITY_INVALID"
    );
    Ok(format!("model-{model}-build-{build}"))
}

#[derive(Deserialize, Serialize)]
pub struct FrozenJoint {
    pub schema_version: String,
    pub variant_order: Vec<String>,
    pub models: Vec<LogisticModel>,
    pub m2: FrozenM2ProbabilityModel,
    pub m3: FrozenM2ProbabilityModel,
    pub path: FrozenPath,
    pub fusion_trained_through_ms: i64,
    pub calibrated_through_ms: i64,
    pub actionable: bool,
    pub release_ready: bool,
}
impl FrozenJoint {
    pub fn load(path: &Path) -> Result<Self> {
        let shape: Value = atomic_json::read(path)?;
        if shape["schema_version"] == crate::dynamic_joint_live::bundle::SCHEMA {
            return Ok(crate::dynamic_joint_live::bundle::FrozenDynamic::load(path)?.base);
        }
        if shape["schema_version"] == crate::available_trade_live::SCHEMA {
            return Ok(crate::available_trade_live::FrozenTrade::load(path)?.base);
        }
        let value: Self = atomic_json::read(path)?;
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<()> {
        let single = self.schema_version == "matched_direction_path_joint.v1";
        ensure!(
            (single || self.schema_version == "fixed_direction_path_joint.v1")
                && !self.actionable
                && !self.release_ready
                && if single {
                    self.variant_order == ["interactive_path"] && self.models.len() == 1
                } else {
                    self.variant_order == ["no_path", "additive_path", "interactive_path"]
                        && self.models.len() == 3
                },
            "invalid fixed joint artifact"
        );
        validate_m2_model(&self.m2)?;
        validate_m2_model(&self.m3)?;
        self.path.validate()?;
        ensure!(
            self.m2.candidate == M2Candidate::M2ZOnly
                && self.m3.candidate == M2Candidate::M3DistanceShadow,
            "unsupported direction bases"
        );
        for (i, m) in self.models.iter().enumerate() {
            m.validate()?;
            let expected = if single {
                fusion_feature_names(true)
            } else if i == 0 {
                vec!["logit_m2".to_string(), "logit_m3".to_string()]
            } else {
                fusion_feature_names(i == 2)
            };
            ensure!(m.feature_names == expected, "joint feature order mismatch");
        }
        ensure!(
            self.fusion_trained_through_ms >= self.path.selected_through_ms
                && self.calibrated_through_ms >= self.fusion_trained_through_ms
                && self.m2.trained_through_ms > 0
                && self.m3.trained_through_ms > 0,
            "invalid artifact cutoff clocks"
        );
        Ok(())
    }
    pub fn interactive(&self) -> &LogisticModel {
        self.models.last().expect("validated joint model")
    }
    pub fn cutoff(&self) -> i64 {
        self.calibrated_through_ms
            .max(self.path.selected_through_ms)
            .max(self.m2.trained_through_ms)
            .max(self.m3.trained_through_ms)
    }
}

pub fn admit_clock(
    start: i64,
    decision: i64,
    observed_from: i64,
    process_started: i64,
    model_cutoff: i64,
) -> Result<()> {
    ensure!(
        start % WINDOW_MS == 0
            && start > model_cutoff
            && start > process_started
            && observed_from <= start
            && (start + GRACE_MS..=start + DEADLINE_MS).contains(&decision),
        "T0_LATE_OR_NOT_PROSPECTIVE"
    );
    Ok(())
}
pub fn merge_trades(
    buffer: &mut BTreeMap<u64, AggTradeSnapshot>,
    incoming: &[AggTradeSnapshot],
    now: i64,
) -> Result<()> {
    // Validate into staging so a rejected snapshot never contaminates accepted state.
    let mut staged = BTreeMap::new();
    for t in incoming {
        let id = t.aggregate_trade_id.context("AGGTRADE_ID_MISSING")?;
        ensure!(
            t.ts.timestamp_millis() <= now
                && t.local_received_at.timestamp_millis() <= now
                && t.price.is_finite()
                && t.price > 0.
                && t.quantity.is_finite()
                && t.quantity > 0.,
            "INVALID_OR_FUTURE_TRADE"
        );
        if let Some(old) = buffer.get(&id).or_else(|| staged.get(&id)) {
            ensure!(old == t, "CONFLICTING_TRADE_ID");
        }
        staged.insert(id, t.clone());
    }
    let ids = buffer
        .keys()
        .chain(staged.keys())
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    ensure!(
        ids.len() <= MAX_TRADES
            && ids
                .iter()
                .zip(ids.iter().skip(1))
                .all(|(a, b)| a.checked_add(1) == Some(*b)),
        "AGGTRADE_SEQUENCE_GAP_OR_CAPACITY"
    );
    buffer.extend(staged);
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhaseSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_trade_features: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_trade_rejection: Option<String>,
    #[serde(default)]
    pub observed_ingestion: Option<trading_core::liquidity_service::AggTradeIngestionV1>,
    pub input_received_at_ms: i64,
    pub phase: i64,
    pub feature_as_of_ms: i64,
    pub available_at_ms: i64,
    pub source_generated_at_ms: i64,
    pub maximum_received_at_ms: i64,
    pub first_trade_id: u64,
    pub last_trade_id: u64,
    pub features: Vec<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prediction {
    pub schema_version: String,
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub prediction_time_ms: i64,
    pub model_sha256: String,
    pub build_sha: String,
    pub session_id: String,
    pub run_id: String,
    pub source_session_id: Option<String>,
    pub source_run_id: Option<String>,
    pub source_event_id: Option<String>,
    pub strike_price: f64,
    pub m0_volatility_bps: f64,
    pub m0_available_at_ms: i64,
    pub m0_source_tier: String,
    pub phases: Vec<PhaseSnapshot>,
    pub p2: f64,
    pub p3: f64,
    pub path_features: Vec<f64>,
    pub no_path_probability: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_inputs: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_input_rejection: Option<String>,
    pub interactive_probability: f64,
    pub calibrated: bool,
    pub actionable: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    pub event_id: String,
    pub target_settlement_ms: i64,
    pub recorded_at_ms: i64,
    pub price: Option<f64>,
    pub source_as_of_ms: Option<i64>,
    pub received_at_ms: Option<i64>,
    pub settled_up: Option<bool>,
    pub flat: bool,
    pub unavailable_reason: Option<String>,
    pub actionable: bool,
}

pub(crate) fn read_ledger<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    if !path.exists() {
        return Ok(vec![]);
    }
    let mut result = Vec::new();
    for (i, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let line = line?;
        if i == 0 {
            ensure!(line == "event_id,record_json", "OOS_LEDGER_HEADER_MISMATCH");
            continue;
        }
        let f = parse_line(&line);
        ensure!(f.len() == 2, "OOS_LEDGER_ROW_INVALID");
        let value: Value = serde_json::from_str(&f[1])?;
        ensure!(
            value
                .get("event_id")
                .and_then(Value::as_str)
                .is_none_or(|id| id == f[0]),
            "OOS_LEDGER_IDENTITY_MISMATCH"
        );
        result.push(serde_json::from_str(&f[1])?);
    }
    Ok(result)
}
pub(crate) fn durable_append<T: Serialize>(
    ledger: &mut IdempotentCsvLedger,
    path: &Path,
    key: &str,
    value: &T,
) -> Result<bool> {
    let inserted = ledger.append_if_new(key, &[key.to_string(), serde_json::to_string(value)?])?;
    if inserted {
        File::open(path)?.sync_all()?;
    }
    Ok(inserted)
}

struct Active {
    last_point_input_received_at_ms: i64,
    ingestion_counters: Option<(u64, u64)>,
    source_run_id: Option<String>,
    connected_at_ms: i64,
    m0_source_tier: String,
    observation: Observation,
    volatility: f64,
    m0_available_at_ms: i64,
    points: Vec<Point>,
    phases: Vec<PhaseSnapshot>,
}
pub struct JointOos {
    clock: Option<fn() -> i64>,
    collection_only: bool,
    pub artifact: FrozenJoint,
    pub model_sha256: String,
    pub build: String,
    pub process_started_ms: i64,
    pub predictions: Vec<Prediction>,
    pub settlements: Vec<Settlement>,
    pub rejected: BTreeMap<String, usize>,
    pub status: String,
    input_healthy: bool,
    last_window_rejection: Option<String>,
    output: PathBuf,
    prediction_ledger: IdempotentCsvLedger,
    settlement_ledger: IdempotentCsvLedger,
    rejection_ledger: IdempotentCsvLedger,
    phase_ledger: IdempotentCsvLedger,
    trades: BTreeMap<u64, AggTradeSnapshot>,
    observed_from_ms: i64,
    active: Option<Active>,
    last_attempted_window: i64,
    session: String,
    run: String,
}
impl JointOos {
    pub fn open(
        artifact_path: &Path,
        output: &Path,
        now: i64,
        session: String,
        run: String,
    ) -> Result<Self> {
        Self::open_mode(artifact_path, output, now, session, run, false)
    }
    pub fn open_collection(
        artifact_path: &Path,
        output: &Path,
        now: i64,
        session: String,
        run: String,
    ) -> Result<Self> {
        Self::open_mode(artifact_path, output, now, session, run, true)
    }
    fn open_mode(
        artifact_path: &Path,
        output: &Path,
        now: i64,
        session: String,
        run: String,
        collection_only: bool,
    ) -> Result<Self> {
        let artifact = FrozenJoint::load(artifact_path)?;
        ensure!(now > artifact.cutoff(), "ARTIFACT_CUTOFF_NOT_PRIOR");
        let identity = collection_identity(artifact_path)?;
        let hash = identity["model_sha256"]
            .as_str()
            .context("collection identity model SHA missing")?
            .to_string();
        let build = identity["build_sha"]
            .as_str()
            .context("collection identity build SHA missing")?
            .to_string();
        fs::create_dir_all(output)?;
        let ip = output.join("identity.json");
        if ip.exists() {
            let old: Value = atomic_json::read(&ip)?;
            ensure!(old == identity, "OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY");
        } else {
            atomic_json::write_pretty_durable_new(&ip, &identity)?;
            trading_infra::storage::atomic_file::write_bytes(
                &output.join("frozen_model.json"),
                &fs::read(artifact_path)?,
                trading_infra::storage::atomic_file::WritePolicy::RejectExisting,
                trading_infra::storage::atomic_file::Durability::FileSync,
            )?;
        }
        ensure!(
            sha(&output.join("frozen_model.json"))? == hash,
            "FROZEN_SNAPSHOT_HASH_MISMATCH"
        );
        // Both ledgers, not an eventually-written state file, are the durable recovery authority.
        let predictions: Vec<Prediction> = read_ledger(&output.join("predictions.csv"))?;
        let settlements: Vec<Settlement> = read_ledger(&output.join("settlements.csv"))?;
        let mut ids = std::collections::BTreeSet::new();
        for p in &predictions {
            ensure!(
                ids.insert(p.event_id.clone())
                    && p.schema_version == PROTOCOL
                    && p.model_sha256 == hash
                    && p.build_sha == build
                    && !p.actionable
                    && !p.calibrated
                    && p.target_settlement_ms == p.window_start_ms + WINDOW_MS
                    && p.window_start_ms > artifact.cutoff()
                    && p.window_start_ms % WINDOW_MS == 0
                    && p.prediction_time_ms <= now
                    && (p.window_start_ms + GRACE_MS..=p.window_start_ms + DEADLINE_MS)
                        .contains(&p.m0_available_at_ms)
                    && (p.window_start_ms + 181000..=p.window_start_ms + 182000)
                        .contains(&p.prediction_time_ms)
                    && p.phases.len() == 2
                    && p.phases
                        .iter()
                        .zip([120, 180])
                        .all(|(s, phase)| s.phase == phase
                            && s.feature_as_of_ms == p.window_start_ms + phase * 1000
                            && s.available_at_ms >= s.feature_as_of_ms + GRACE_MS
                            && s.available_at_ms <= s.feature_as_of_ms + DEADLINE_MS
                            && s.available_at_ms <= p.prediction_time_ms
                            && s.input_received_at_ms <= s.available_at_ms
                            && s.maximum_received_at_ms <= s.input_received_at_ms
                            && s.source_generated_at_ms <= s.input_received_at_ms
                            && s.features.len() == 20
                            && s.features.iter().all(|v| v.is_finite()))
                    && p.no_path_probability.is_some() == (artifact.models.len() == 3)
                    && p.no_path_probability
                        .is_none_or(|v| v.is_finite() && (0.0..=1.).contains(&v))
                    && [p.p2, p.p3, p.interactive_probability]
                        .iter()
                        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    && p.path_features.len() == 9
                    && p.path_features.iter().all(|v| v.is_finite())
                    && if artifact.models.len() == 1 {
                        p.dynamic_inputs.as_ref().is_some_and(|x| {
                            x.len() == 103
                                && x.iter().all(|v| v.is_finite())
                                && x[0].to_bits() == p.interactive_probability.to_bits()
                        }) && p.dynamic_input_rejection.is_none()
                            || (p.dynamic_inputs.is_none() && p.dynamic_input_rejection.is_some())
                    } else {
                        p.dynamic_inputs.is_none() && p.dynamic_input_rejection.is_none()
                    }
                    && p.m0_volatility_bps.is_finite()
                    && p.m0_volatility_bps > 0.
                    && p.strike_price.is_finite()
                    && p.strike_price > 0.,
                "OOS_RECOVERY_PREDICTION_INVALID"
            );
        }
        let prediction_index: BTreeMap<_, _> =
            predictions.iter().map(|p| (&p.event_id, p)).collect();
        let mut settlement_ids = std::collections::BTreeSet::new();
        for s in &settlements {
            let p = prediction_index
                .get(&s.event_id)
                .context("OOS_ORPHAN_SETTLEMENT")?;
            ensure!(
                settlement_ids.insert(s.event_id.clone())
                    && s.target_settlement_ms == p.target_settlement_ms
                    && s.recorded_at_ms >= s.target_settlement_ms + GRACE_MS
                    && !s.actionable
                    && s.source_as_of_ms
                        .is_none_or(|t| t <= s.target_settlement_ms)
                    && s.received_at_ms.is_none_or(|t| t <= s.recorded_at_ms),
                "OOS_RECOVERY_SETTLEMENT_INVALID"
            );
            if let Some(price) = s.price {
                ensure!(
                    price.is_finite()
                        && price > 0.
                        && s.flat == (price == p.strike_price)
                        && s.settled_up
                            == if s.flat {
                                None
                            } else {
                                Some(price > p.strike_price)
                            }
                        && s.unavailable_reason.is_none()
                        && s.source_as_of_ms
                            .is_some_and(|t| s.target_settlement_ms - t <= DEADLINE_MS)
                        && s.received_at_ms.is_some()
                        && s.recorded_at_ms <= s.target_settlement_ms + DEADLINE_MS,
                    "OOS_SETTLEMENT_LABEL_INVALID"
                );
            } else {
                ensure!(
                    s.settled_up.is_none() && !s.flat && s.unavailable_reason.is_some(),
                    "OOS_MISSING_SETTLEMENT_INVALID"
                );
            }
        }
        let policy = CsvHeaderPolicy::WriteIfMissing;
        let result = Self {
            clock: None,
            collection_only,
            artifact,
            model_sha256: hash,
            build,
            process_started_ms: now,
            predictions,
            settlements,
            rejected: BTreeMap::new(),
            status: "WARMING_UP".into(),
            output: output.into(),
            prediction_ledger: IdempotentCsvLedger::open(
                output.join("predictions.csv"),
                "event_id,record_json",
                policy,
                "event_id",
            )?,
            settlement_ledger: IdempotentCsvLedger::open(
                output.join("settlements.csv"),
                "event_id,record_json",
                policy,
                "event_id",
            )?,
            rejection_ledger: IdempotentCsvLedger::open(
                output.join("rejections.csv"),
                "event_id,record_json",
                policy,
                "event_id",
            )?,
            phase_ledger: IdempotentCsvLedger::open(
                output.join("phases.csv"),
                "event_id,record_json",
                policy,
                "event_id",
            )?,
            trades: BTreeMap::new(),
            input_healthy: false,
            last_window_rejection: None,
            observed_from_ms: now,
            active: None,
            last_attempted_window: now.div_euclid(WINDOW_MS) * WINDOW_MS - 1,
            session,
            run,
        };
        result.report(now)?;
        Ok(result)
    }
    /// Call only after copying new records to the collection's durable pair files.
    /// Ledgers and their dedup identities remain intact; only historical payloads
    /// leave memory. Full-history evaluation is an offline operation in this mode.
    pub fn release_collected_history(&mut self) {
        if self.collection_only {
            self.predictions
                .retain(|p| !self.settlement_ledger.contains(&p.event_id));
            self.settlements.clear();
        }
    }
    pub fn reject(&mut self, now: i64, reason: &str) -> Result<()> {
        self.reject_with_evidence(now, reason, None)
    }
    fn reject_with_evidence(
        &mut self,
        now: i64,
        reason: &str,
        evidence: Option<Value>,
    ) -> Result<()> {
        let window = self
            .active
            .take()
            .map_or(now.div_euclid(WINDOW_MS) * WINDOW_MS, |a| {
                a.observation.window_start_ms
            });
        let key = format!("{window}:{reason}");
        if durable_append(
            &mut self.rejection_ledger,
            &self.output.join("rejections.csv"),
            &key,
            &json!({"window_start_ms":window,"recorded_at_ms":now,"reason":reason,"run_id":self.run,"actionable":false,"evidence":evidence}),
        )? {
            *self.rejected.entry(reason.into()).or_default() += 1;
            tracing::warn!(event_code="analysis.evaluate.rejected",module="fixed-joint-oos",window_id=%window,rejection_reason=reason,evidence=?evidence,"joint OOS input rejected");
        }
        self.status = format!("DEGRADED:{reason}");
        self.last_window_rejection = Some(reason.into());
        Ok(())
    }
    pub fn set_clock(&mut self, clock: fn() -> i64) {
        self.clock = Some(clock);
    }
    fn completed_at(&self, input_received: i64) -> i64 {
        self.clock
            .map_or(input_received, |clock| clock().max(input_received))
    }
    pub fn disconnected(&mut self, now: i64) -> Result<()> {
        self.input_healthy = false;
        self.reject(now, "SOURCE_UNAVAILABLE")?;
        self.trades.clear();
        self.observed_from_ms = now;
        self.settle_due(now)?;
        self.report(now)
    }
    pub fn tick(&mut self, facts: &PathStructureLiquidityFacts, now: i64) -> Result<()> {
        ensure!(
            facts.symbol == "BTCUSDT"
                && facts.generated_at_ms <= now
                && now - facts.generated_at_ms <= DEADLINE_MS,
            "SOURCE_SYMBOL_OR_CLOCK_INVALID"
        );
        self.input_healthy = false;
        let transport = (|| -> Result<i64> {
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
                    a.ingestion_counters.is_some() == t.ingestion.is_some(),
                    "AGGTRADE_INGESTION_EVIDENCE_CHANGED"
                );
                if let (Some(old), Some(e)) = (a.ingestion_counters, t.ingestion.as_ref()) {
                    ensure!(
                        old == (e.gap_count, e.parse_rejections),
                        "AGGTRADE_INGESTION_GAP"
                    );
                }
                ensure!(
                    a.connected_at_ms == connected && a.source_run_id == facts.source_run_id,
                    "AGGTRADE_CONNECTION_CHANGED"
                );
            }
            Ok(connected)
        })();
        if let Err(e) = transport {
            self.reject(now, &e.to_string())?;
            self.trades.clear();
            self.observed_from_ms = now;
            self.settle_due(now)?;
            return self.report(now);
        }
        let oldest = now - WINDOW_MS - 10000;
        self.trades.retain(|_, t| t.ts.timestamp_millis() >= oldest);
        let old_last_id = self.trades.keys().next_back().copied();
        let late_evidence = self
            .active
            .as_ref()
            .and_then(|a| a.points.last().map(|point|(a,point)))
            .and_then(|(a,point)| {
                facts.recent_agg_trades.iter().find(|t| {
                    old_last_id.is_some_and(|id| t.aggregate_trade_id.is_some_and(|next| next > id))
                        && t.ts.timestamp_millis() <= point.second_ms
                }).map(|t| json!({"schema_version":"late_trade_freeze_diagnostic.v1",
                    "frozen_second_ms":point.second_ms,"previous_max_trade_id":old_last_id,
                    "offending_trade_id":t.aggregate_trade_id,"first_trade_id":t.first_trade_id,"last_trade_id":t.last_trade_id,
                    "trade_event_at_ms":t.ts.timestamp_millis(),
                    "exchange_event_at_ms":t.exchange_event_time.map(|v|v.timestamp_millis()),
                    "transaction_at_ms":t.transaction_time.map(|v|v.timestamp_millis()),
                    "trade_received_at_ms":t.local_received_at.timestamp_millis(),
                    "source_generated_at_ms":facts.generated_at_ms,"consumer_received_at_ms":now,
                    "previous_input_received_at_ms":a.last_point_input_received_at_ms,
                    "received_before_previous_input":t.local_received_at.timestamp_millis()<=a.last_point_input_received_at_ms,
                    "trade_receive_to_publish_ms":facts.generated_at_ms.saturating_sub(t.local_received_at.timestamp_millis()),
                    "publish_to_consumer_ms":now.saturating_sub(facts.generated_at_ms),
                    "source_run_id":facts.source_run_id,
                    "ingestion":facts.agg_trade_transport.as_ref().and_then(|s|s.ingestion.as_ref()),
                    "interpretation":"timestamps_and_ingestion_evidence_only_not_a_proven_delay_cause"}))
            });
        let late_revision = late_evidence.is_some();
        if late_revision {
            self.reject_with_evidence(now, "LATE_TRADE_AFTER_SECOND_FREEZE", late_evidence)?;
        }
        if let Err(e) = merge_trades(&mut self.trades, &facts.recent_agg_trades, now) {
            self.reject(now, &e.to_string())?;
            self.trades.clear();
            self.observed_from_ms = now;
            self.settle_due(now)?;
            return self.report(now);
        }
        self.input_healthy = self.latest(now).is_some_and(|t| {
            now - t.ts.timestamp_millis() <= MAXIMUM_POINT_TRADE_AGE_MS
                || observed_stream_ready(facts, now)
        });
        if self.input_healthy
            && !late_revision
            && self.active.is_none()
            && self.status.starts_with("DEGRADED:")
        {
            self.status = "RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW".into();
        }
        self.settle_due(now)?;
        let start = now.div_euclid(WINDOW_MS) * WINDOW_MS;
        if start > self.last_attempted_window && now >= start + GRACE_MS {
            self.last_attempted_window = start;
            if let Err(e) = self.freeze(start, now, facts) {
                self.reject(now, &e.to_string())?;
            }
        }
        if self.active.is_some() {
            if let Err(e) = self.advance(facts, now) {
                self.reject(now, &e.to_string())?;
            }
        }
        self.report(now)
    }
    fn latest(&self, ts: i64) -> Option<&AggTradeSnapshot> {
        self.trades
            .values()
            .filter(|t| t.ts.timestamp_millis() <= ts)
            .max_by_key(|t| (t.ts.timestamp_millis(), t.aggregate_trade_id))
    }
    fn freeze(&mut self, start: i64, now: i64, facts: &PathStructureLiquidityFacts) -> Result<()> {
        admit_clock(
            start,
            now,
            self.observed_from_ms,
            self.process_started_ms,
            self.artifact.cutoff(),
        )?;
        let connected_at_ms = facts
            .agg_trade_transport
            .as_ref()
            .and_then(|t| t.connected_at_ms)
            .context("AGGTRADE_TRANSPORT_UNAVAILABLE")?;
        ensure!(connected_at_ms <= start, "AGGTRADE_NOT_CONNECTED_BEFORE_T0");
        let cached = facts
            .ten_minute_pricing
            .as_ref()
            .filter(|p| {
                p.generated_at_ms == facts.generated_at_ms
                    && p.window_start_ms == start
                    && facts.closed_kline_health.closed_count_10m == 10
                    && facts.closed_kline_health.gap_count_10m == 0
                    && facts.closed_kline_health.last_closed_age_ms
                        == Some(facts.generated_at_ms - (start - 1))
            })
            .and_then(|p| p.realized_volatility_600s_bps)
            .filter(|v| v.is_finite() && *v >= 0.);
        let (volatility, tier) = if let Some(v) = cached {
            (
                (v * (600000_f64 / 540000.).sqrt()).max(0.01),
                "live_liquidity_closed_1m_cached",
            )
        } else {
            ensure!(
                self.trades
                    .values()
                    .any(|t| t.ts.timestamp_millis() <= start - WINDOW_MS),
                "M0_HISTORY_WARMING_UP"
            );
            let mut candles = Vec::new();
            for i in 0..10 {
                let close = start - 540001 + i * 60000;
                let t = self.latest(close).context("M0_MINUTE_MISSING")?;
                ensure!(
                    close - t.ts.timestamp_millis() <= DEADLINE_MS,
                    "M0_MINUTE_STALE"
                );
                candles.push((close, t.price));
            }
            (
                pre_t0_volatility(&candles, start)?,
                "live_received_aggtrade_closed_1m_reconstructed",
            )
        };
        let t = self.latest(start).context("T0_TRADE_MISSING")?;
        ensure!(
            start - t.ts.timestamp_millis() <= DEADLINE_MS || observed_stream_ready(facts, now),
            "T0_TRADE_STALE"
        );
        let o = Observation {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: format!("fixed-joint-oos:BTCUSDT:{start}"),
            symbol: "BTCUSDT".into(),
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
        o.validate()?;
        let available = self.completed_at(now);
        ensure!(available <= start + DEADLINE_MS, "COMPUTE_DEADLINE_MISSED");
        self.active = Some(Active {
            last_point_input_received_at_ms: now,
            ingestion_counters: facts
                .agg_trade_transport
                .as_ref()
                .and_then(|t| t.ingestion.as_ref())
                .map(|e| (e.gap_count, e.parse_rejections)),
            source_run_id: facts.source_run_id.clone(),
            connected_at_ms,
            m0_source_tier: tier.into(),
            observation: o,
            volatility,
            m0_available_at_ms: available,
            points: Vec::new(),
            phases: Vec::new(),
        });
        self.status = "COLLECTING".into();
        Ok(())
    }
    fn advance(&mut self, facts: &PathStructureLiquidityFacts, now: i64) -> Result<()> {
        let mut active = self.active.take().context("no active window")?;
        let start = active.observation.window_start_ms;
        while active.points.len() <= 180 {
            let second = start + active.points.len() as i64 * 1000;
            if now < second + GRACE_MS {
                break;
            }
            ensure!(now <= second + DEADLINE_MS, "SECOND_DEADLINE_MISSED");
            let t = self.latest(second).context("SECOND_TRADE_MISSING")?;
            // Only interior zero-flow seconds can use a continuity witness.
            // Keep phase-end source-age features within the frozen training policy.
            let phase_second = (second - start) / 1000;
            let witness = t
                .aggregate_trade_id
                .and_then(|id| id.checked_add(1))
                .and_then(|id| self.trades.get(&id))
                .filter(|next| confirmed_quiet_pair(t, next, second, now));
            let quiet_confirmed = ![0, 120, 180].contains(&phase_second) && witness.is_some();
            let observed_quiet = observed_stream_ready(facts, now);
            let stale = second - t.ts.timestamp_millis() > MAXIMUM_POINT_TRADE_AGE_MS;
            if stale && observed_quiet && [0, 120, 180].contains(&phase_second) {
                tracing::info!(event_code="joint.input.observed_quiet",window_id=%start,
                    phase=phase_second,source_age_ms=second-t.ts.timestamp_millis(),
                    ingestion=?facts.agg_trade_transport.as_ref().and_then(|t|t.ingestion.as_ref()),
                    "observed local stream drained; last known price, not proof of remote silence");
            }
            if stale && quiet_confirmed {
                let next = witness.unwrap();
                tracing::info!(event_code="joint.trade.quiet_confirmed",window_id=%start,
                    second_ms=second,reference_trade_id=?t.aggregate_trade_id,
                    witness_trade_id=?next.aggregate_trade_id,reference_time_ms=t.ts.timestamp_millis(),
                    witness_time_ms=next.ts.timestamp_millis(),
                    witness_received_ms=next.local_received_at.timestamp_millis(),observed_at_ms=now,
                    "consecutive aggregate and underlying IDs confirm zero flow; prior price retained");
            }
            if stale && !quiet_confirmed && !observed_quiet {
                let diagnostic = json!({"schema_version":"joint_stale_trade_diagnostic.v1",
                    "window_start_ms":start,"second_ms":second,"observed_at_ms":now,
                    "reference_trade_id":t.aggregate_trade_id,"reference_trade_time_ms":t.ts.timestamp_millis(),
                    "reference_received_at_ms":t.local_received_at.timestamp_millis(),
                    "reference_age_ms":second-t.ts.timestamp_millis(),
                    "latest_observed_trade":self.trades.values().next_back(),
                    "source_generated_at_ms":facts.generated_at_ms,"source_run_id":facts.source_run_id,
                    "reason":"SECOND_TRADE_STALE","threshold_ms":MAXIMUM_POINT_TRADE_AGE_MS});
                atomic_json::write_pretty_durable(
                    &self.output.join("last_stale_trade.json"),
                    &diagnostic,
                )?;
                tracing::warn!(event_code="joint.trade.stale_evidence", window_id=%start,
                    evidence=%diagnostic,"reference trade stale; not a measured processing delay");
            }
            ensure!(
                !stale || quiet_confirmed || observed_quiet,
                "SECOND_TRADE_STALE"
            );
            let mut buy = 0.;
            let mut sell = 0.;
            let mut count = 0;
            let mut max: f64 = 0.;
            for t in self.trades.values().filter(|t| {
                (second - 1000..second).contains(&t.ts.timestamp_millis())
                    || t.ts.timestamp_millis() == second
            }) {
                // Preserve historical (second-1000, second] interval exactly.
                if t.ts.timestamp_millis() <= second - 1000 {
                    continue;
                }
                let v = t.price * t.quantity;
                if t.aggressive_buy {
                    buy += v;
                } else {
                    sell += v;
                }
                max = max.max(v);
                count += 1;
            }
            active.points.push(Point {
                schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                event_id: active.observation.event_id.clone(),
                window_start_ms: start,
                target_settlement_ms: start + WINDOW_MS,
                second_ms: second,
                as_of_ms: t.ts.timestamp_millis(),
                reference_price: t.price,
                signed_distance_to_strike_bps: (t.price / active.observation.strike_price - 1.)
                    * 10000.,
                aggressive_buy_notional: buy,
                aggressive_sell_notional: sell,
                trade_count: count,
                max_trade_notional: max,
                source_age_ms: second - t.ts.timestamp_millis(),
                sequence_continuous: true,
                valid: true,
                collector_protocol: active.observation.collector_protocol.clone(),
                collector_build_sha: self.build.clone(),
                actionable: false,
            });
            active.last_point_input_received_at_ms = now;
            let phase = active.points.len() as i64 - 1;
            if [120, 180].contains(&phase) {
                let selected = self
                    .trades
                    .iter()
                    .filter(|(_, t)| t.ts.timestamp_millis() <= second)
                    .collect::<Vec<_>>();
                let features = prefix_features(&active.observation, &active.points, phase)?;
                let flow = if self.artifact.models.len() == 1 {
                    Some(crate::dynamic_joint_live::features::trade_flow(
                        self.trades.values(),
                        second,
                    ))
                } else {
                    None
                };
                let completed = self.completed_at(now);
                ensure!(completed <= second + DEADLINE_MS, "COMPUTE_DEADLINE_MISSED");
                let snapshot = PhaseSnapshot {
                    dynamic_trade_features: flow.as_ref().and_then(|f| f.as_ref().ok()).cloned(),
                    dynamic_trade_rejection: flow.and_then(|f| f.err()).map(|e| e.to_string()),
                    observed_ingestion: facts
                        .agg_trade_transport
                        .as_ref()
                        .and_then(|t| t.ingestion.clone()),
                    input_received_at_ms: now,
                    phase,
                    feature_as_of_ms: second,
                    available_at_ms: completed,
                    source_generated_at_ms: facts.generated_at_ms,
                    maximum_received_at_ms: selected
                        .iter()
                        .map(|(_, t)| t.local_received_at.timestamp_millis())
                        .max()
                        .context("empty phase trades")?,
                    first_trade_id: *selected.first().unwrap().0,
                    last_trade_id: *selected.last().unwrap().0,
                    features,
                };
                durable_append(
                    &mut self.phase_ledger,
                    &self.output.join("phases.csv"),
                    &format!("{}:{phase}", active.observation.event_id),
                    &snapshot,
                )?;
                active.phases.push(snapshot);
                tracing::info!(event_code="feature.compute.completed",module="fixed-joint-oos",window_id=%start,phase,latency_ms=now-second,"joint phase features frozen");
            }
        }
        if active.phases.len() == 2 {
            ensure!(now < start + WINDOW_MS, "PREDICTION_AFTER_OUTCOME");
            let row = |s: &PhaseSnapshot| PhaseRow {
                event_id: active.observation.event_id.clone(),
                window_start_ms: start,
                target_settlement_ms: start + WINDOW_MS,
                elapsed_seconds: s.phase,
                collector_protocol: active.observation.collector_protocol.clone(),
                collector_build_sha: self.build.clone(),
                features: s.features.clone(),
                up_bps: 0.,
                down_bps: 0.,
                actionable: false,
            };
            // Label placeholder is never persisted or used by frozen inference.
            let window = Window {
                event_id: active.observation.event_id.clone(),
                m2: row(&active.phases[0]),
                m3: row(&active.phases[1]),
                actual_up: false,
            };
            let e = self.artifact.path.evidence(
                &self.artifact.m2,
                &self.artifact.m3,
                &window,
                active.volatility,
            )?;
            let no_path = if self.artifact.models.len() == 3 {
                Some(self.artifact.models[0].predict(&[
                    trading_core::raw_joint_probability::logit(e.p2)?,
                    trading_core::raw_joint_probability::logit(e.p3)?,
                ])?)
            } else {
                None
            };
            let joint = self
                .artifact
                .interactive()
                .predict(&fusion_features(e.p2, e.p3, &e.path, true)?)?;
            let dynamic_result = if self.artifact.models.len() == 1 {
                use crate::dynamic_joint_live::features::{correction_inputs, path120};
                Some((|| -> Result<Vec<f64>> {
                    correction_inputs(
                        joint,
                        &e.path,
                        &path120(&self.artifact.path, &active.phases[0].features)?,
                        active.phases[0]
                            .dynamic_trade_features
                            .as_deref()
                            .with_context(|| {
                                active.phases[0]
                                    .dynamic_trade_rejection
                                    .clone()
                                    .unwrap_or("DYNAMIC_FLOW_MISSING".into())
                            })?,
                        active.phases[1]
                            .dynamic_trade_features
                            .as_deref()
                            .with_context(|| {
                                active.phases[1]
                                    .dynamic_trade_rejection
                                    .clone()
                                    .unwrap_or("DYNAMIC_FLOW_MISSING".into())
                            })?,
                    )
                })())
            } else {
                None
            };
            let decision = self.completed_at(now);
            ensure!(
                decision <= start + 180000 + DEADLINE_MS,
                "COMPUTE_DEADLINE_MISSED"
            );
            let p = Prediction {
                schema_version: PROTOCOL.into(),
                event_id: e.event_id.clone(),
                window_start_ms: start,
                target_settlement_ms: start + WINDOW_MS,
                prediction_time_ms: decision,
                model_sha256: self.model_sha256.clone(),
                build_sha: self.build.clone(),
                session_id: self.session.clone(),
                run_id: self.run.clone(),
                source_session_id: facts.source_session_id.clone(),
                source_run_id: facts.source_run_id.clone(),
                source_event_id: facts.source_event_id.clone(),
                strike_price: active.observation.strike_price,
                m0_volatility_bps: active.volatility,
                m0_available_at_ms: active.m0_available_at_ms,
                m0_source_tier: active.m0_source_tier,
                phases: active.phases,
                p2: e.p2,
                p3: e.p3,
                path_features: e.path,
                no_path_probability: no_path,
                dynamic_inputs: dynamic_result
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .cloned(),
                dynamic_input_rejection: dynamic_result
                    .and_then(|r| r.err())
                    .map(|e| e.to_string()),
                interactive_probability: joint,
                calibrated: false,
                actionable: false,
            };
            if durable_append(
                &mut self.prediction_ledger,
                &self.output.join("predictions.csv"),
                &p.event_id,
                &p,
            )? {
                tracing::info!(event_code="analysis.evaluate.completed",module="fixed-joint-oos",window_id=%start,probability=joint,model_id=%self.model_sha256,"joint probability prediction persisted before settlement");
                self.predictions.push(p);
            }
            self.status = "PREDICTED".into();
        } else {
            self.active = Some(active);
        }
        Ok(())
    }
    fn settle_due(&mut self, now: i64) -> Result<()> {
        for p in self.predictions.clone() {
            if self.settlement_ledger.contains(&p.event_id)
                || now < p.target_settlement_ms + GRACE_MS
            {
                continue;
            }
            let target = p.target_settlement_ms;
            let t = self.latest(target);
            let timely = now <= target + DEADLINE_MS;
            let valid = t.filter(|t| {
                timely
                    && target - t.ts.timestamp_millis() <= DEADLINE_MS
                    && t.local_received_at.timestamp_millis() <= now
            });
            let flat = valid.is_some_and(|t| t.price == p.strike_price);
            let s = Settlement {
                event_id: p.event_id.clone(),
                target_settlement_ms: target,
                recorded_at_ms: now,
                price: valid.map(|t| t.price),
                source_as_of_ms: valid.map(|t| t.ts.timestamp_millis()),
                received_at_ms: valid.map(|t| t.local_received_at.timestamp_millis()),
                settled_up: valid.filter(|_| !flat).map(|t| t.price > p.strike_price),
                flat,
                unavailable_reason: if valid.is_none() {
                    Some("SETTLEMENT_MISSING_OR_DEADLINE_MISSED".into())
                } else {
                    None
                },
                actionable: false,
            };
            if durable_append(
                &mut self.settlement_ledger,
                &self.output.join("settlements.csv"),
                &s.event_id,
                &s,
            )? {
                self.settlements.push(s);
            }
        }
        Ok(())
    }
    pub fn report(&self, now: i64) -> Result<()> {
        if self.collection_only {
            return Ok(());
        }
        let mut rows = Vec::new();
        let mut probabilities = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        for s in &self.settlements {
            if let Some(actual_up) = s.settled_up {
                let p = self
                    .predictions
                    .iter()
                    .find(|p| p.event_id == s.event_id)
                    .context("orphan settlement")?;
                rows.push(Evidence {
                    event_id: p.event_id.clone(),
                    window_start_ms: p.window_start_ms,
                    target_settlement_ms: p.target_settlement_ms,
                    base_trained_through_ms: self.artifact.cutoff(),
                    p2: p.p2,
                    p3: p.p3,
                    path: p.path_features.clone(),
                    actual_up,
                });
                for (out, value) in probabilities.iter_mut().zip([
                    Some(p.p2),
                    Some(p.p3),
                    p.no_path_probability,
                    Some(p.interactive_probability),
                ]) {
                    if let Some(value) = value {
                        out.push(value);
                    }
                }
            }
        }
        let mut metrics = serde_json::Map::new();
        let mut source_tiers = BTreeMap::<String, usize>::new();
        for p in &self.predictions {
            *source_tiers.entry(p.m0_source_tier.clone()).or_default() += 1;
        }
        for (name, p) in ["fixed_m2", "fixed_m3", "no_path", "interactive_path"]
            .into_iter()
            .zip(probabilities)
        {
            metrics.insert(
                name.into(),
                if rows.is_empty() || p.len() != rows.len() {
                    Value::Null
                } else {
                    probability_metrics(&rows, &p)?
                },
            );
        }
        atomic_json::write_pretty_durable(
            &self.output.join("report.json"),
            &json!({"schema_version":PROTOCOL,"updated_at_ms":now,"status":self.status,"input_healthy":self.input_healthy,"last_window_rejection":self.last_window_rejection,"model_sha256":self.model_sha256,"build_sha":self.build,"predictions":self.predictions.len(),"settlements":self.settlements.len(),"scored_windows":rows.len(),"pending":self.predictions.len()-self.settlements.len(),"rejections_this_run":self.rejected,"metrics":metrics,"future_oos":true,"calibrated":false,"actionable":false,"release_ready":false,"m0_source_tiers":source_tiers,"flat_windows":self.settlements.iter().filter(|s|s.flat).count(),"unavailable_settlements":self.settlements.iter().filter(|s|s.unavailable_reason.is_some()).count()}),
        )
    }
    pub fn progress_snapshot(&self, now: i64) -> Value {
        let current = now.div_euclid(WINDOW_MS) * WINDOW_MS;
        let next = if self.last_attempted_window >= current {
            current + WINDOW_MS
        } else {
            current
        };
        json!({"status":self.status,"input_healthy":self.input_healthy,
            "last_trade_age_ms":self.latest(now).map(|t|now-t.ts.timestamp_millis()),
            "next_attempt_ms":next+GRACE_MS,
            "prediction_due_ms":self.active.as_ref().map(|a|a.observation.window_start_ms+180000+GRACE_MS),
            "points":self.active.as_ref().map_or(0,|a|a.points.len()),
            "last_rejection":self.last_window_rejection})
    }
}
fn observed_stream_ready(facts: &PathStructureLiquidityFacts, now: i64) -> bool {
    let Some(t) = facts.agg_trade_transport.as_ref() else {
        return false;
    };
    t.connected
        && t.outage_started_ms.is_none()
        && t.observed_at_ms <= now
        && now - t.observed_at_ms <= DEADLINE_MS
        && t.ingestion.as_ref().is_some_and(|e| {
            t.connected_at_ms.is_some_and(|c| c <= e.observed_at_ms)
                && e.caught_up(
                    now,
                    facts
                        .recent_agg_trades
                        .iter()
                        .filter_map(|t| t.aggregate_trade_id)
                        .max(),
                )
        })
}
fn confirmed_quiet_pair(
    previous: &AggTradeSnapshot,
    next: &AggTradeSnapshot,
    second: i64,
    now: i64,
) -> bool {
    previous
        .aggregate_trade_id
        .and_then(|id| id.checked_add(1))
        .is_some_and(|id| Some(id) == next.aggregate_trade_id)
        && previous
            .last_trade_id
            .and_then(|id| id.checked_add(1))
            .is_some_and(|id| Some(id) == next.first_trade_id)
        && next
            .first_trade_id
            .zip(next.last_trade_id)
            .is_some_and(|(f, l)| f <= l)
        && previous
            .first_trade_id
            .zip(previous.last_trade_id)
            .is_some_and(|(f, l)| f <= l)
        && previous.ts.timestamp_millis() <= second
        && next.ts.timestamp_millis() > second
        && next.ts.timestamp_millis() <= now
        && next.local_received_at.timestamp_millis() <= now
        && now <= second + DEADLINE_MS
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_generation_key_uses_the_persisted_oos_identity() {
        let (input, output, _) = fixture();
        let expected = collection_identity(&input).unwrap();
        let key = collection_generation_key(&input).unwrap();
        let _oos =
            JointOos::open_collection(&input, &output, 1_199_000, "session".into(), "run".into())
                .unwrap();
        let saved: Value = atomic_json::read(&output.join("identity.json")).unwrap();
        assert_eq!(saved, expected);
        assert_eq!(
            key,
            format!(
                "model-{}-build-{}",
                expected["model_sha256"].as_str().unwrap(),
                expected["build_sha"].as_str().unwrap()
            )
        );
    }

    #[test]
    fn continuous_collection_pairs_real_collector_context_and_settlement_idempotently() {
        use crate::{
            adaptive_near_depth::ReceivedAdaptiveDepth,
            continuous_depth_collection::ContinuousCollection,
            live_range_depth::ReceivedRangeDepth,
        };
        use trading_core::{adaptive_depth::AdaptiveDepthV1, range_depth::SnapshotDepthCoverageV1};
        let (input, output, trades) = fixture();
        let mut oos =
            JointOos::open_collection(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        // Match the single-original-model bundle used by the collection launcher.
        oos.artifact.models = vec![oos.artifact.models[2].clone()];
        oos.artifact.variant_order = vec!["interactive_path".into()];
        let root = output.join("continuous_depth");
        let mut c = ContinuousCollection::open(&root, 1199000, 0).unwrap();
        for off in [0, 120000, 180000] {
            let t = 1200000 + off;
            c.ingest(
                vec![ReceivedAdaptiveDepth {
                    receipt: ReceivedRangeDepth {
                        received_at_ms: t,
                        generated_at_ms: t - 1,
                        source_schema: "liquidity_api_snapshot.v2".into(),
                        symbol: "BTCUSDT".into(),
                        source_run_id: Some("r".into()),
                        run_id: "wall".into(),
                        config_hash: "config".into(),
                        depth_sequence_continuous: true,
                        depth_age_ms: Some(3),
                        depth: None,
                    },
                    depth: AdaptiveDepthV1::from_book(
                        t as u64,
                        t - 2,
                        t - 3,
                        Some(SnapshotDepthCoverageV1 {
                            snapshot_update_id: 1,
                            bid_floor_price: 99.9,
                            ask_ceiling_price: 100.1,
                        }),
                        [(99.99, 2.)],
                        [(100.01, 3.)],
                    ),
                }],
                false,
                false,
                t + 1,
            )
            .unwrap();
        }
        for second in 1..=181 {
            let now = 1200000 + second * 1000 + 100;
            let mut f = facts(&trades, now);
            f.source_run_id = Some("r".into());
            oos.tick(&f, now).unwrap();
        }
        assert_eq!(oos.predictions.len(), 1);
        let p = &oos.predictions[0];
        c.record_context(p, &oos.artifact).unwrap();
        c.record_context(p, &oos.artifact).unwrap();
        let v: Value = atomic_json::read(&root.join("windows/1200000/context.json")).unwrap();
        assert_eq!(v["joint_eligible"], true);
        assert_eq!(v["context"].as_array().unwrap().len(), 99);
        assert_eq!(c.stats().paired_settled, 0);
        assert_eq!(c.stats().pending, 1);
        let now = 1801100;
        let mut f = facts(&trades, now);
        f.source_run_id = Some("r".into());
        oos.tick(&f, now).unwrap();
        c.record_settlement(&oos.settlements[0]).unwrap();
        c.record_settlement(&oos.settlements[0]).unwrap();
        assert_eq!(c.stats().paired_settled, 1);
        drop(c);
        let c = ContinuousCollection::open(&root, 1801200, 0).unwrap();
        assert_eq!(c.stats().paired_settled, 1);
        assert_eq!(c.stats().pending, 0);
        assert!(!c
            .panel(1800200, "COLLECTING", "*")
            .join(" ")
            .contains("开多"));
        // All alternatives keep the same immutable phase evidence; neither
        // missing context nor a different producer becomes a training pair.
        for (case, mismatch, flat, unavailable, missing_flow) in [
            ("source", true, false, false, false),
            ("flat", false, true, false, false),
            ("unavailable", false, false, true, false),
            ("flow", false, false, false, true),
        ] {
            let case_root = output.join(case);
            let dst = case_root.join("windows/1200000");
            fs::create_dir_all(&dst).unwrap();
            for name in [
                "phase_0.json",
                "phase_120000.json",
                "phase_180000.json",
                "depth.json",
            ] {
                fs::copy(root.join("windows/1200000").join(name), dst.join(name)).unwrap();
            }
            let mut c = ContinuousCollection::open(&case_root, 1801200, 0).unwrap();
            let mut p = oos.predictions[0].clone();
            if mismatch {
                p.source_run_id = Some("another-producer".into());
            }
            if missing_flow {
                p.phases[0].dynamic_trade_features = None;
            }
            c.record_context(&p, &oos.artifact).unwrap();
            let mut s = oos.settlements[0].clone();
            if flat {
                s.flat = true;
                s.settled_up = None;
                s.price = Some(p.strike_price);
            }
            if unavailable {
                s.price = None;
                s.settled_up = None;
                s.unavailable_reason = Some("gap".into());
            }
            c.record_settlement(&s).unwrap();
            assert_eq!(c.stats().paired_settled, usize::from(flat));
            let row: Value = atomic_json::read(&dst.join("settlement.json")).unwrap();
            if flat {
                assert_eq!(row["dataset"]["outcome"], 2);
            } else {
                assert!(row["dataset"].is_null());
            }
            let before = fs::read(dst.join("context.json")).unwrap();
            p.p3 = 0.123;
            assert!(c.record_context(&p, &oos.artifact).is_err());
            assert_eq!(before, fs::read(dst.join("context.json")).unwrap());
        }
        let prediction_path = output.join("predictions.csv");
        let before = fs::read(&prediction_path).unwrap();
        oos.release_collected_history();
        assert!(oos.predictions.is_empty() && oos.settlements.is_empty());
        assert_eq!(before, fs::read(&prediction_path).unwrap());
        oos.report(1802000).unwrap();
        assert!(
            !output.join("report.json").exists(),
            "collection never re-scores the full history per tick"
        );
    }
    #[test]
    #[ignore = "preserved latest trade fold; isolated synthetic market, no network"]
    fn available_trade_collector_pairs_without_depth_and_recovers_frozen_predictions() {
        use crate::{
            available_trade_live::{freeze, FrozenTrade},
            dynamic_joint_live::recorder::LiveDynamic,
        };
        let (old_input, output, mut trades) = fixture();
        let artifact = old_input.with_file_name("trade.json");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/research/available_trade_walkforward_20261006_v1/fold_06");
        freeze(&source, &artifact, 1791240000000).unwrap();
        let model = FrozenTrade::load(&artifact).unwrap();
        let start = 1791240600000;
        for t in &mut trades {
            t.ts += chrono::Duration::milliseconds(start - 1200000);
            t.local_received_at += chrono::Duration::milliseconds(start - 1200000);
        }
        let mut oos =
            JointOos::open(&artifact, &output, start - 1000, "s".into(), "r".into()).unwrap();
        let dir = output.join("dynamic_candidate");
        let mut live = LiveDynamic::open(&artifact, &dir, &oos).unwrap();
        for second in 1..=181 {
            let now = start + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        assert_eq!(oos.predictions.len(), 1);
        let p = &oos.predictions[0];
        let x = model.context(p).unwrap();
        assert_eq!(x.len(), 99);
        assert_eq!(
            &x[18..45],
            p.phases[1].dynamic_trade_features.as_ref().unwrap()
        );
        assert_eq!(
            &x[45..72],
            p.phases[0].dynamic_trade_features.as_ref().unwrap()
        );
        let details = model
            .model
            .predict_with_expert(
                &model.base_identity,
                start,
                p.interactive_probability,
                &x,
                Some(&[]),
            )
            .unwrap();
        let mut missing = p.clone();
        missing.phases[0].dynamic_trade_features = None;
        let fallback = model.prediction_row(&missing, start + 181100).unwrap();
        assert_eq!(fallback["final"][0], p.interactive_probability);
        assert_eq!(fallback["dynamic_weight"], 0.);
        assert_eq!(fallback["route"], "ORIGINAL_TRADE_INPUT_UNAVAILABLE");
        let mut bad = p.clone();
        bad.phases[1].available_at_ms = start + 190000;
        assert!(model.context(&bad).is_err());
        bad.model_sha256 = "wrong".into();
        assert!(model.prediction_row(&bad, start + 181100).is_err());
        live.record(p, || start + 182001).unwrap();
        assert_eq!(live.rejected_late, 1);
        live.record(p, || start + 181100).unwrap();
        live.record(p, || start + 181100).unwrap();
        assert_eq!(live.predictions.len(), 1);
        let row = &live.predictions[0];
        assert_eq!(row["final"][0], details.0);
        assert_eq!(row["dynamic_weight"], details.1);
        assert_eq!(row["expert_probability"], details.2.unwrap());
        assert_eq!(row["trade_eligible"], true);
        assert_eq!(row["range_eligible"], false);
        assert_eq!(
            row["input_audit"]["range_depth_bps"]["used_by_model"],
            false
        );
        assert_eq!(
            row["decision_flow"]["m2"]["distance_to_strike_bps"],
            p.phases[0].features[0]
        );
        assert_eq!(
            row["decision_flow"]["m3"]["distance_to_strike_bps"],
            p.phases[1].features[0]
        );
        assert_eq!(
            row["decision_flow"]["trade_expert"]["values"]
                .as_array()
                .unwrap()
                .len(),
            63
        );
        assert_eq!(
            row["decision_flow"]["gate"]["inputs"][0],
            p.interactive_probability
        );
        assert_eq!(row["decision_flow"]["gate"]["weight"], details.1);
        assert_eq!(live.report(&oos).unwrap()["scored"], 0);
        assert_eq!(live.report(&oos).unwrap()["pending"], 1);
        let now = start + 601100;
        oos.tick(&facts(&trades, now), now).unwrap();
        let report = live.report(&oos).unwrap();
        assert_eq!(report["scored"], 1);
        assert_eq!(report["enhancement_scored"], 1);
        let predictions = live.predictions.clone();
        drop(live);
        drop(oos);
        let restored =
            JointOos::open(&artifact, &output, start + 602000, "s2".into(), "r2".into()).unwrap();
        let live = LiveDynamic::open(&artifact, &dir, &restored).unwrap();
        assert_eq!(live.predictions, predictions);
        assert_eq!(live.report(&restored).unwrap()["scored"], 1);
        fs::remove_dir_all(old_input.parent().unwrap()).unwrap();
    }
    #[test]
    #[ignore = "local frozen full-model artifacts; isolated synthetic market only"]
    fn full_dynamic_collector_freezes_settles_and_restarts_without_reprediction() {
        use crate::dynamic_joint_live::{bundle::freeze, recorder::LiveDynamic};
        use crate::live_range_depth::ReceivedRangeDepth;
        use trading_core::range_depth::{RangeDepthV1, SnapshotDepthCoverageV1};
        let (old_input, output, mut trades) = fixture();
        let artifact = old_input.with_file_name("dynamic.json");
        let research = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../artifacts/research");
        freeze(
            &research.join("three_month_current_joint_20261002_v1/fold_06"),
            &research
                .join("historical_dynamic_enhancement_20261005_v2/fold_06/trade_range_depth.json"),
            &artifact,
            1791190000000,
        )
        .unwrap();
        let start = 1791190800000;
        for t in &mut trades {
            t.ts += chrono::Duration::milliseconds(start - 1200000);
            t.local_received_at += chrono::Duration::milliseconds(start - 1200000);
            t.aggressive_buy = true;
        }
        let mut oos =
            JointOos::open(&artifact, &output, start - 1000, "s".into(), "run".into()).unwrap();
        let dir = output.join("dynamic_candidate");
        let mut dynamic = LiveDynamic::open(&artifact, &dir, &oos).unwrap();
        let phases = [0, 120000, 180000]
            .into_iter()
            .enumerate()
            .map(|(i, off)| {
                let t = start + off - 100;
                ReceivedRangeDepth {
                    received_at_ms: t,
                    generated_at_ms: t - 1,
                    source_schema: "liquidity_api_snapshot.v2".into(),
                    symbol: "BTCUSDT".into(),
                    source_run_id: Some("r".into()),
                    run_id: "wall-v2-test".into(),
                    config_hash: "c".into(),
                    depth_sequence_continuous: true,
                    depth_age_ms: Some(3),
                    depth: Some(
                        RangeDepthV1::from_book(
                            i as u64 + 2,
                            t - 2,
                            t - 3,
                            Some(SnapshotDepthCoverageV1 {
                                snapshot_update_id: 1,
                                bid_floor_price: 98.,
                                ask_ceiling_price: 102.,
                            }),
                            [(99.99, 1.), (98., 2.)],
                            [(100.01, 1.), (102., 2.)],
                        )
                        .unwrap(),
                    ),
                }
            })
            .collect();
        for second in 1..=181 {
            let now = start + second * 1000 + 100;
            let mut f = facts(&trades, now);
            f.source_run_id = Some("r".into());
            oos.tick(&f, now).unwrap();
        }
        assert_eq!(oos.predictions.len(), 1);
        let p = &oos.predictions[0];
        assert!(p.phases.iter().all(|s| {
            s.dynamic_trade_features
                .as_ref()
                .is_some_and(|v| v.len() == 27)
        }));
        dynamic.history.ingest(phases, false, false, start + 181100);
        let clock_calls = std::cell::Cell::new(0);
        assert!(
            dynamic
                .record(p, || {
                    let n = clock_calls.get();
                    clock_calls.set(n + 1);
                    if n == 0 {
                        start + 181999
                    } else {
                        start + 182001
                    }
                })
                .is_ok(),
            "deadline crossing must not crash the collector"
        );
        assert!(dynamic.predictions.is_empty());
        assert_eq!(dynamic.rejected_late, 1);
        dynamic.record(p, || start + 181100).unwrap();
        assert_eq!(
            dynamic.predictions[0]["route"],
            "DYNAMIC_TRADE_RANGE_ENHANCEMENT"
        );
        assert_eq!(dynamic.predictions[0]["dynamic_weight"], 1.);
        dynamic.record(p, || start + 181100).unwrap();
        assert_eq!(dynamic.predictions.len(), 1);
        let now = start + 601100;
        let mut f = facts(&trades, now);
        f.source_run_id = Some("r".into());
        oos.tick(&f, now).unwrap();
        assert_eq!(dynamic.report(&oos).unwrap()["scored"], 1);
        let original = dynamic.predictions.clone();
        drop(dynamic);
        drop(oos);
        let restored = JointOos::open(
            &artifact,
            &output,
            start + 602000,
            "s2".into(),
            "run2".into(),
        )
        .unwrap();
        let restored_dynamic = LiveDynamic::open(&artifact, &dir, &restored).unwrap();
        assert_eq!(restored_dynamic.predictions, original);
        assert_eq!(restored_dynamic.report(&restored).unwrap()["scored"], 1);
        fs::remove_dir_all(old_input.parent().unwrap()).unwrap();
    }
    #[test]
    fn single_matching_joint_is_not_fabricated_as_three_models() {
        let (input, _, _) = fixture();
        let mut artifact = FrozenJoint::load(&input).unwrap();
        artifact.schema_version = "matched_direction_path_joint.v1".into();
        artifact.variant_order = vec!["interactive_path".into()];
        artifact.models = vec![artifact.models.remove(2)];
        assert!(artifact.validate().is_ok());
        atomic_json::write_pretty(&input, &artifact).unwrap();
        let (_, output, trades) = fixture();
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=181 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        assert_eq!(oos.predictions.len(), 1);
        assert!(oos.predictions[0].no_path_probability.is_none());
        assert_eq!(
            oos.predictions[0].dynamic_inputs.as_ref().unwrap().len(),
            103
        );
        let restored = JointOos::open(&input, &output, 1400000, "s2".into(), "r2".into()).unwrap();
        assert_eq!(
            restored.predictions[0].dynamic_inputs,
            oos.predictions[0].dynamic_inputs
        );
        artifact.variant_order = vec!["no_path".into()];
        assert!(artifact.validate().is_err());
        fs::remove_dir_all(input.parent().unwrap()).unwrap();
    }
    static FIXTURE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    fn fixture() -> (PathBuf, PathBuf, Vec<AggTradeSnapshot>) {
        let root = std::env::temp_dir().join(format!(
            "fixed-joint-oos-test-{}-{}-{}",
            std::process::id(),
            FIXTURE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let direction = |candidate: M2Candidate| FrozenM2ProbabilityModel {
            schema_version: crate::ten_minute_m2::M2_MODEL_SCHEMA_VERSION.into(),
            model_version: candidate.name().into(),
            protocol_hash: "fixture".into(),
            candidate,
            trained_through_ms: 1,
            feature_names: crate::ten_minute_m2::candidate_feature_names(candidate)
                .iter()
                .map(|s| s.to_string())
                .collect(),
            feature_means: vec![0.],
            feature_scales: vec![1.],
            coefficients: vec![0., 0.1],
            l2_penalty: 1.,
            training_summary: Default::default(),
            state: crate::ten_minute_m2::M2ModelState::CollectingOos,
            blockers: vec![],
            actionable: false,
        };
        let logistic = |names: Vec<String>| {
            let n = names.len();
            LogisticModel {
                feature_names: names,
                means: vec![0.; n],
                scales: vec![1.; n],
                coefficients: vec![0.01; n + 1],
                l2: 1.,
                actionable: false,
            }
        };
        let artifact = FrozenJoint {
            schema_version: "fixed_direction_path_joint.v1".into(),
            variant_order: vec![
                "no_path".into(),
                "additive_path".into(),
                "interactive_path".into(),
            ],
            models: vec![
                logistic(vec!["logit_m2".into(), "logit_m3".into()]),
                logistic(fusion_feature_names(false)),
                logistic(fusion_feature_names(true)),
            ],
            m2: direction(M2Candidate::M2ZOnly),
            m3: direction(M2Candidate::M3DistanceShadow),
            path: FrozenPath {
                schema_version: "raw_path_quantile_model.v1".into(),
                feature_names: trading_core::raw_path_features::FEATURE_NAMES
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                quantiles: [0.5, 0.8, 0.95],
                trained_through_ms: 1,
                selected_through_ms: 1,
                heads: [120, 180]
                    .into_iter()
                    .flat_map(|phase| {
                        ["up", "down"].into_iter().map(move |side| {
                            crate::fixed_joint_model::PathHead {
                                phase,
                                side: side.into(),
                                constants: [1., 2., 3.],
                                models: vec![],
                            }
                        })
                    })
                    .collect(),
                actionable: false,
            },
            fusion_trained_through_ms: 2,
            calibrated_through_ms: 3,
            actionable: false,
            release_ready: false,
        };
        let input = root.join("model.json");
        atomic_json::write_pretty(&input, &artifact).unwrap();
        let trades = (0..=1203)
            .map(|i| AggTradeSnapshot {
                aggregate_trade_id: Some(i + 1),
                first_trade_id: None,
                last_trade_id: None,
                ts: chrono::DateTime::from_timestamp_millis(599000 + i as i64 * 1000).unwrap(),
                local_received_at: chrono::DateTime::from_timestamp_millis(
                    599010 + i as i64 * 1000,
                )
                .unwrap(),
                price: 100. + i as f64 * 0.0001,
                quantity: 1.,
                aggressive_buy: i % 2 == 0,
                exchange_event_time: None,
                transaction_time: None,
                committed_frame: None,
            })
            .collect();
        (input, root.join("oos"), trades)
    }
    fn facts(trades: &[AggTradeSnapshot], now: i64) -> PathStructureLiquidityFacts {
        PathStructureLiquidityFacts {
            closed_kline_health: Default::default(),
            ten_minute_pricing: None,
            generated_at_ms: now,
            symbol: "BTCUSDT".into(),
            refresh_ms: 500,
            recent_agg_trades: trades
                .iter()
                .filter(|t| t.local_received_at.timestamp_millis() <= now)
                .cloned()
                .collect(),
            execution_grade: true,
            agg_trade_transport: Some(trading_core::liquidity_service::AggTradeTransportV1 {
                ingestion: None,
                schema_version: "agg_trade_transport.v1".into(),
                observed_at_ms: now,
                connected: true,
                connected_at_ms: Some(599000),
                outage_started_ms: None,
            }),
            source_session_id: None,
            source_run_id: None,
            source_event_id: None,
        }
    }
    #[test]
    fn unknown_disconnected_or_reconnected_transport_cannot_admit_a_window() {
        for failure in [
            "missing",
            "disconnected",
            "reconnected",
            "source_changed",
            "stale",
        ] {
            let (input, output, trades) = fixture();
            let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
            oos.tick(&facts(&trades, 1201100), 1201100).unwrap();
            let now = 1202100;
            let mut f = facts(&trades, now);
            match failure {
                "missing" => f.agg_trade_transport = None,
                "disconnected" => {
                    let t = f.agg_trade_transport.as_mut().unwrap();
                    t.connected = false;
                    t.connected_at_ms = None;
                    t.outage_started_ms = Some(now);
                }
                "reconnected" => {
                    f.agg_trade_transport.as_mut().unwrap().connected_at_ms = Some(now - 50)
                }
                "source_changed" => f.source_run_id = Some("new-run".into()),
                "stale" => f.agg_trade_transport.as_mut().unwrap().observed_at_ms = now - 2001,
                _ => unreachable!(),
            }
            oos.tick(&f, now).unwrap();
            assert!(oos.active.is_none(), "{failure} must invalidate the window");
            assert!(oos.predictions.is_empty());
            oos.tick(&facts(&trades, now + 100), now + 100).unwrap();
            assert!(oos.active.is_none(), "recovery must wait for next T0");
            assert_eq!(oos.status, "RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW");
        }
    }
    #[test]
    fn execution_grade_does_not_gate_trade_only_research() {
        let (input, output, trades) = fixture();
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=182 {
            let now = 1200000 + second * 1000 + 100;
            let mut f = facts(&trades, now);
            f.execution_grade = false;
            oos.tick(&f, now).unwrap();
        }
        assert_eq!(oos.predictions.len(), 1);
        assert!(!oos.rejected.contains_key("SOURCE_NOT_EXECUTION_GRADE"));
    }
    #[test]
    fn quiet_seconds_match_raw_collector_zero_flow_contract() {
        let (input, output, mut trades) = fixture();
        // A real 2.462s no-trade span can straddle the per-second grid.
        let last = trades
            .iter_mut()
            .find(|t| t.ts.timestamp_millis() == 1200000)
            .unwrap();
        last.ts = chrono::DateTime::from_timestamp_millis(1199538).unwrap();
        last.local_received_at = chrono::DateTime::from_timestamp_millis(1199700).unwrap();
        trades.retain(|t| ![1201000, 1202000].contains(&t.ts.timestamp_millis()));
        for (i, t) in trades.iter_mut().enumerate() {
            t.aggregate_trade_id = Some(i as u64 + 1);
        }
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=3 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        let active = oos
            .active
            .as_ref()
            .expect("two quiet seconds are not a lost connection");
        assert_eq!(
            active.points[2].reference_price,
            active.points[0].reference_price
        );
        assert_eq!(active.points[2].trade_count, 0);
        assert_eq!(
            active.points[2].aggressive_buy_notional + active.points[2].aggressive_sell_notional,
            0.
        );
        assert_eq!(active.points[2].source_age_ms, 2462);
    }
    #[test]
    fn third_quiet_second_is_supported_but_fourth_remains_rejected() {
        let (input, output, mut trades) = fixture();
        trades.retain(|t| !(1201000..=1205000).contains(&t.ts.timestamp_millis()));
        for (i, t) in trades.iter_mut().enumerate() {
            t.aggregate_trade_id = Some(i as u64 + 1);
        }
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=4 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        assert!(
            oos.active.is_some(),
            "RAW permits three seconds of last-price age"
        );
        let now = 1205100;
        oos.tick(&facts(&trades, now), now).unwrap();
        assert!(oos.active.is_none());
        assert!(oos.rejected.contains_key("SECOND_TRADE_STALE"));
        assert_eq!(oos.progress_snapshot(now)["next_attempt_ms"], 1801000);
        let diagnostic: Value = atomic_json::read(&output.join("last_stale_trade.json")).unwrap();
        assert_eq!(diagnostic["second_ms"], 1204000);
        assert_eq!(diagnostic["reference_age_ms"], 4000);
        assert!(diagnostic["reference_received_at_ms"].is_i64());
    }
    #[test]
    fn confirmed_quiet_interval_uses_prior_price_not_witness_price() {
        let (input, output, mut trades) = fixture();
        trades.retain(|t| !(1201000..1205000).contains(&t.ts.timestamp_millis()));
        for (i, t) in trades.iter_mut().enumerate() {
            t.aggregate_trade_id = Some(i as u64 + 1);
            t.first_trade_id = Some(i as u64 + 100);
            t.last_trade_id = t.first_trade_id;
        }
        let previous = trades
            .iter()
            .find(|t| t.ts.timestamp_millis() == 1200000)
            .unwrap()
            .price;
        let witness = trades
            .iter_mut()
            .find(|t| t.ts.timestamp_millis() == 1205000)
            .unwrap();
        witness.price = 200.;
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=5 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        let active = oos
            .active
            .as_ref()
            .expect("consecutive IDs confirm the quiet interval");
        let p = &active.points[4];
        assert_eq!(p.reference_price, previous);
        assert_eq!(p.trade_count, 0);
        assert_eq!(p.source_age_ms, 4000);
        assert_eq!(p.aggressive_buy_notional + p.aggressive_sell_notional, 0.);
    }
    #[test]
    fn drained_observed_stream_predicts_without_a_next_trade() {
        let (input, output, mut trades) = fixture();
        trades.retain(|t| t.ts.timestamp_millis() <= 1200000);
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=182 {
            let now = 1200000 + second * 1000 + 100;
            let mut f = facts(&trades, now);
            f.agg_trade_transport.as_mut().unwrap().ingestion =
                Some(trading_core::liquidity_service::AggTradeIngestionV1 {
                    schema_version: "agg_trade_ingestion.v1".into(),
                    observed_at_ms: now,
                    received_sequence: 42,
                    durable_sequence: 42,
                    consumed_sequence: 42,
                    runtime_queue_frames: 0,
                    applied_trade_id: trades.last().unwrap().aggregate_trade_id,
                    gap_count: 0,
                    parse_rejections: 0,
                    healthy: true,
                });
            oos.tick(&f, now).unwrap();
        }
        assert_eq!(
            oos.predictions.len(),
            1,
            "silence is not a reason to wait for a future trade"
        );
        assert!(oos.input_healthy);
        assert_eq!(oos.predictions[0].phases[1].features[19], 180000.);
        assert!(oos.predictions[0].phases[1].observed_ingestion.is_some());
        assert_eq!(
            JointOos::open(&input, &output, 1500000, "s".into(), "r2".into())
                .unwrap()
                .predictions
                .len(),
            1
        );
    }
    #[test]
    fn quiet_observation_does_not_mask_runtime_backlog_or_gap() {
        for failure in 0..3 {
            let (input, output, mut trades) = fixture();
            trades.retain(|t| t.ts.timestamp_millis() <= 1200000);
            let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
            for second in 1..=6 {
                let now = 1200000 + second * 1000 + 100;
                let mut f = facts(&trades, now);
                let mut e = trading_core::liquidity_service::AggTradeIngestionV1 {
                    schema_version: "agg_trade_ingestion.v1".into(),
                    observed_at_ms: now,
                    received_sequence: 42,
                    durable_sequence: 42,
                    consumed_sequence: 42,
                    runtime_queue_frames: 0,
                    applied_trade_id: trades.last().unwrap().aggregate_trade_id,
                    gap_count: 0,
                    parse_rejections: 0,
                    healthy: true,
                };
                if second >= 4 {
                    match failure {
                        0 => e.runtime_queue_frames = 1,
                        1 => e.consumed_sequence = 41,
                        _ => e.gap_count = 1,
                    }
                }
                f.agg_trade_transport.as_mut().unwrap().ingestion = Some(e);
                oos.tick(&f, now).unwrap();
            }
            assert!(oos.active.is_none());
            assert!(oos.predictions.is_empty());
        }
    }
    #[test]
    fn ingestion_evidence_cannot_appear_midwindow_and_skip_counter_baseline() {
        let (input, output, trades) = fixture();
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        let now = 1201100;
        oos.tick(&facts(&trades, now), now).unwrap();
        assert!(oos.active.is_some());
        let now = 1202100;
        let mut f = facts(&trades, now);
        f.agg_trade_transport.as_mut().unwrap().ingestion =
            Some(trading_core::liquidity_service::AggTradeIngestionV1 {
                schema_version: "agg_trade_ingestion.v1".into(),
                observed_at_ms: now,
                received_sequence: 42,
                durable_sequence: 42,
                consumed_sequence: 42,
                runtime_queue_frames: 0,
                applied_trade_id: f.recent_agg_trades.last().unwrap().aggregate_trade_id,
                gap_count: 1,
                parse_rejections: 0,
                healthy: true,
            });
        oos.tick(&f, now).unwrap();
        assert!(oos.active.is_none());
        assert!(oos
            .rejected
            .contains_key("AGGTRADE_INGESTION_EVIDENCE_CHANGED"));
    }
    #[test]
    fn quiet_witness_rejects_gaps_missing_ids_future_receipt_and_deadline() {
        let (_, _, trades) = fixture();
        let mut a = trades[0].clone();
        let mut b = trades[1].clone();
        a.first_trade_id = Some(10);
        a.last_trade_id = Some(10);
        b.first_trade_id = Some(11);
        b.last_trade_id = Some(11);
        let second = 599500;
        let now = 600100;
        assert!(confirmed_quiet_pair(&a, &b, second, now));
        let good = b.clone();
        b.first_trade_id = Some(12);
        assert!(!confirmed_quiet_pair(&a, &b, second, now));
        b = good.clone();
        b.aggregate_trade_id = Some(99);
        assert!(!confirmed_quiet_pair(&a, &b, second, now));
        b = good.clone();
        b.first_trade_id = None;
        assert!(!confirmed_quiet_pair(&a, &b, second, now));
        b = good.clone();
        b.local_received_at = chrono::DateTime::from_timestamp_millis(now + 1).unwrap();
        assert!(!confirmed_quiet_pair(&a, &b, second, now));
        assert!(!confirmed_quiet_pair(
            &a,
            &good,
            second,
            second + DEADLINE_MS + 1
        ));
    }
    #[test]
    fn phase_boundary_keeps_original_age_policy_even_with_witness() {
        let (input, output, mut trades) = fixture();
        trades.retain(|t| !(1317000..1321000).contains(&t.ts.timestamp_millis()));
        for (i, t) in trades.iter_mut().enumerate() {
            t.aggregate_trade_id = Some(i as u64 + 1);
            t.first_trade_id = Some(i as u64 + 100);
            t.last_trade_id = t.first_trade_id;
        }
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=121 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        assert!(oos.active.is_none());
        assert!(oos.rejected.contains_key("SECOND_TRADE_STALE"));
    }
    #[test]
    fn prospective_prediction_is_frozen_before_separate_settlement_and_recovers() {
        let (input, output, trades) = fixture();
        let mut oos =
            JointOos::open(&input, &output, 1199000, "session".into(), "run".into()).unwrap();
        for second in 1..=182 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        assert_eq!(oos.predictions.len(), 1);
        assert!(oos.settlements.is_empty());
        let p = oos.predictions[0].clone();
        assert_eq!(p.phases.len(), 2);
        assert!(!p.calibrated && !p.actionable);
        let serialized = serde_json::to_value(&p).unwrap();
        assert!(serialized.get("actual_up").is_none() && serialized.get("settled_up").is_none());
        assert!(p
            .phases
            .iter()
            .all(|s| s.available_at_ms >= s.feature_as_of_ms
                && s.maximum_received_at_ms <= s.available_at_ms));
        let now = 1801100;
        oos.tick(&facts(&trades, now), now).unwrap();
        assert_eq!(oos.settlements.len(), 1);
        assert_eq!(oos.settlements[0].settled_up, Some(true));
        let recovered =
            JointOos::open(&input, &output, 1801200, "session".into(), "run2".into()).unwrap();
        assert_eq!(recovered.predictions.len(), 1);
        assert_eq!(recovered.settlements.len(), 1);
        assert_eq!(
            read_ledger::<Prediction>(&output.join("predictions.csv")).unwrap()[0]
                .interactive_probability,
            p.interactive_probability
        );
    }
    #[test]
    fn wall_sidecar_records_before_settlement_recovers_and_preserves_missing_wall_fallback() {
        use crate::joint_microstructure_rebuild::{
            features::{project_wall_online, FEATURE_PROTOCOL_V2},
            live_wall::LiveWall,
            model::Model,
        };
        // No wall, active wall, missing phase120, stale snapshots.
        for scenario in 0..23 {
            let active = matches!(scenario, 1 | 4 | 5 | 18 | 21);
            let (input, output, trades) = fixture();
            let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
            let phases = json!([{"phase":120,"direction":[0.5],"path":vec![1.;6],"wall":vec![0.;30]},
                {"phase":180,"direction":[0.5,0.5],"path":vec![1.;9],"wall":vec![0.;30]}]);
            let (names, _) = project_wall_online(&phases).unwrap();
            let expert = Model::fit(&[vec![0.; 77]], &[0], 1, 0, 1).unwrap();
            let payload = json!({"schema_version":"joint_active_wall_frozen.v1","frozen_at_ms":1198000,"phase_ms":180000,"target":"T0+600000","actionable":false,
                "original":serde_json::from_slice::<Value>(&fs::read(&input).unwrap()).unwrap(),"original_file_sha256":oos.model_sha256,
                "expert":{"schema_version":"joint_microstructure_boost.v2","feature_protocol":FEATURE_PROTOCOL_V2,"variant":"wall","actionable":false,
                "frozen_joint_sha256":oos.model_sha256,"trained_through_ms":4,"selected_through_ms":5,"calibrated_through_ms":6,
                "feature_names":names,"prior":[0.5,0.25,0.25],"calibration_weight":1.,"model":expert}});
            let package = output.join("wall-model.json");
            atomic_json::write_pretty(&package,&json!({"sha256":format!("{:x}",Sha256::digest(serde_json::to_vec(&payload).unwrap())),"payload":payload})).unwrap();
            let paired_dir = output.join("wall_candidate");
            let mut sidecar = LiveWall::open(&package, &paired_dir, &oos).unwrap();
            for second in 1..=181 {
                let now = 1200000 + second * 1000 + 100;
                let f = facts(&trades, now);
                if scenario != 0 && !(scenario == 2 && second <= 122) {
                    let generated = now - if scenario == 3 { 5000 } else { 1100 };
                    let mut wall = crate::shock_candidate_oos::tests::wall_snapshot(generated);
                    wall.walls.push(crate::shock_candidate_oos::tests::wall(
                        generated,
                        trading_core::liquidity_domain::LiquiditySide::Below,
                        99.,
                        10.,
                        50.,
                        100.,
                        10.,
                        20.,
                        5.,
                    ));
                    if scenario == 11 {
                        wall.walls[0].state =
                            trading_core::liquidity_wall_v2::WallLifecycleStateV2::Forming;
                        wall.walls[0].disappeared_count = 1;
                        wall.walls[0].consecutive_updates = 1;
                    }
                    if scenario == 12 {
                        wall.walls.clear();
                    }
                    if scenario >= 14 {
                        wall.near_book = Some(serde_json::from_value(json!({
                            "schema_version":"near_book_evidence.v1",
                            "observed_at_ms":generated + if scenario == 15 { 2100 } else { 0 },
                            "depth_update_id":second,"reference_mid_price":100.,
                            "bid":{"observed_extent_bps":50.,"bands":[],"largest_levels":[{"price":99.99,"distance_bps":1.,"quantity":200.,"notional_usdt":19998.}]},
                            "ask":{"observed_extent_bps":50.,"bands":[],"largest_levels":[]}
                        })).unwrap());
                        if scenario >= 20 {
                            wall.run_id = "candidate-source-A".into();
                            wall.config_hash = "peer-policy-A".into();
                            use trading_core::liquidity_candidates_v3::{
                                detect_liquidity_candidates_v3, CandidateLevelV3,
                                CandidatePeerStatisticsV3, CandidatePolicyV3,
                                LiquidityCandidateEvidenceV3, CANDIDATE_POLICY_V3,
                            };
                            let policy = CandidatePolicyV3::default();
                            let bid = detect_liquidity_candidates_v3(
                                trading_core::liquidity_domain::LiquiditySide::Below,
                                100.,
                                200_000_000.,
                                &[CandidateLevelV3 {
                                    price: 99.99,
                                    quantity: 10000.,
                                    peer_median_notional: Some(1000.),
                                }],
                                &policy,
                            )
                            .unwrap();
                            wall.near_book.as_mut().unwrap().candidate_admission =
                                Some(LiquidityCandidateEvidenceV3 {
                                    schema_version: "liquidity_candidate_evidence.v3".into(),
                                    policy_version: if scenario == 22 {
                                        "unknown-future-policy"
                                    } else {
                                        CANDIDATE_POLICY_V3
                                    }
                                    .into(),
                                    policy,
                                    peer_statistics: CandidatePeerStatisticsV3 {
                                        method: "fixture_supplied_median.v1".into(),
                                        local_peer_levels: 50,
                                        minimum_peer_levels: 20,
                                    },
                                    bid: Some(bid),
                                    ask: Some(Default::default()),
                                    rejections: vec![],
                                });
                        }
                        if matches!(scenario, 14 | 15 | 20 | 22) {
                            wall.walls.clear();
                        }
                        if scenario == 16 {
                            wall.walls[0].attribution_pending = true;
                        }
                        if scenario == 17 {
                            wall.walls[0].book_presence =
                                Some(trading_core::liquidity_wall_v2::WallBookPresenceV1 {
                                    observed_at_ms: generated,
                                    depth_update_id: second as u64,
                                    visible: true,
                                    qualified_as_wall: false,
                                });
                        }
                        if scenario == 18 || scenario == 19 {
                            let mut residual = wall.walls[0].clone();
                            residual.wall_id = "pending-residual".into();
                            residual.attribution_pending = true;
                            residual.interpretation =
                                trading_core::liquidity_wall_v2::WallInterpretationV2::Unresolved;
                            residual.book_presence =
                                Some(trading_core::liquidity_wall_v2::WallBookPresenceV1 {
                                    observed_at_ms: generated,
                                    depth_update_id: second as u64,
                                    visible: true,
                                    qualified_as_wall: false,
                                });
                            if scenario == 19 {
                                wall.walls.clear();
                            }
                            wall.walls.push(residual);
                            // The shared shock/event policy must stay strict.
                            assert!(
                                !crate::shock_candidate_oos::wall_snapshot_is_training_grade(
                                    &wall, generated
                                )
                            );
                        }
                    }
                    if scenario == 13 {
                        let mut historical = wall.walls[0].clone();
                        historical.wall_id = "historical-ask".into();
                        historical.side = trading_core::liquidity_domain::LiquiditySide::Above;
                        historical.state =
                            trading_core::liquidity_wall_v2::WallLifecycleStateV2::Forming;
                        historical.disappeared_count = 1;
                        historical.consecutive_updates = 1;
                        wall.walls.push(historical);
                    }
                    if second == 150 && scenario == 4 {
                        wall.agg_trade_age_ms = Some(5000);
                    }
                    if second == 150 && scenario == 6 {
                        wall.depth_sequence_continuous = false;
                    }
                    if second >= 150 && scenario == 7 {
                        wall.run_id = "restarted-source".into();
                    }
                    sidecar.observe_wall(wall, now, now);
                    if second == 150 && scenario == 5 {
                        sidecar.source_unavailable("WALL_POLL_FAILED");
                    }
                    if second == 150 && scenario == 8 {
                        let mut gap = crate::shock_candidate_oos::tests::wall_snapshot(now);
                        gap.depth_sequence_continuous = false;
                        sidecar.ingest_batch(vec![(now, gap)], true, false, now);
                    }
                    if second == 150 && scenario == 9 {
                        sidecar.ingest_batch(vec![], false, true, now);
                    }
                    if second == 150 && scenario == 10 {
                        let received = now - 2100;
                        let mut gap = crate::shock_candidate_oos::tests::wall_snapshot(received);
                        gap.depth_sequence_continuous = false;
                        sidecar.ingest_batch(vec![(received, gap)], true, false, now);
                    }
                }
                sidecar.capture(&f, now).unwrap();
                oos.tick(&f, now).unwrap();
            }
            let p = &oos.predictions[0];
            if scenario == 20 {
                // A later source cannot relabel already frozen M2/M3 evidence.
                let mut later = crate::shock_candidate_oos::tests::wall_snapshot(1381150);
                later.run_id = "candidate-source-B".into();
                later.config_hash = "peer-policy-B".into();
                sidecar.observe_wall(later, 1381150, 1381150);
            }
            sidecar.record(p, &oos, || 1381200).unwrap();
            sidecar.record(p, &oos, || 1381300).unwrap();
            assert_eq!(sidecar.predictions.len(), 1);
            let row = &sidecar.predictions[0];
            assert_eq!(row["wall_input_audit"]["expert_used"], active);
            assert_eq!(row["wall_input_audit"]["near_book_used_by_expert"], false);
            assert_eq!(row["candidate_input_audit"]["used_by_frozen_expert"], false);
            for phase in 0..2 {
                if scenario >= 20 {
                    assert_eq!(
                        row["near_book_phases"][phase]["source_run_id"],
                        "candidate-source-A"
                    );
                    assert_eq!(
                        row["near_book_phases"][phase]["source_config_hash"],
                        "peer-policy-A"
                    );
                    assert_eq!(
                        row["near_book_phases"][phase]["evidence"]["candidate_admission"]["bid"]
                            ["total_single_levels"],
                        1
                    );
                    assert_eq!(
                        row["candidate_input_audit"]["phases"][phase]["status"],
                        if scenario == 22 {
                            "UNSUPPORTED_POLICY"
                        } else {
                            "OBSERVATION_ONLY"
                        }
                    );
                }
                if matches!(scenario, 14 | 16 | 17 | 18 | 19 | 20 | 21 | 22) {
                    assert_eq!(
                        row["near_book_phases"][phase]["evidence"]["bid"]["largest_levels"][0]
                            ["quantity"],
                        200.
                    );
                    assert!(
                        row["near_book_phases"][phase]["evidence"]["observed_at_ms"]
                            .as_i64()
                            .unwrap()
                            <= 1320000 + phase as i64 * 60000
                    );
                } else {
                    assert!(row["near_book_phases"][phase]["evidence"].is_null());
                }
            }
            assert!(row.get("outcome").is_none());
            for phase in 0..2 {
                let flow = &row["trade_phases"][phase];
                assert_eq!(flow["horizon_ms"], 5000);
                assert_eq!(flow["cutoff_ms"], 1320000 + phase as i64 * 60000);
                assert!(flow["observed_trade_count"].as_u64().unwrap_or(0) > 0);
            }
            assert!(
                crate::joint_microstructure_rebuild::live_wall_display::prediction_panel(row)
                    .contains("主动买入"),
                "scenario {scenario}: trades do not depend on wall availability"
            );
            if scenario == 13 {
                assert_eq!(row["route"], "ORIGINAL_EXPERT_INPUT_UNAVAILABLE");
                assert_eq!(row["input_rejection"], "WALL_SIDE_NOT_CURRENT:ask");
            }
            if matches!(scenario, 6 | 8 | 10) {
                assert!(
                    !row["wall_phases"][0].is_null(),
                    "retain frozen evidence even when invalidated"
                );
                assert_eq!(row["input_rejection"], "WALL_DEPTH_SEQUENCE_GAP");
            }
            if scenario == 9 {
                assert!(!row["wall_phases"][0].is_null());
                assert_eq!(row["input_rejection"], "WALL_POLL_QUEUE_OVERFLOW");
            }
            if scenario == 7 {
                assert!(!row["wall_phases"][0].is_null());
                assert_eq!(row["input_rejection"], "WALL_SOURCE_IDENTITY_CHANGED");
            }
            if active {
                assert_eq!(row["route"], "ACTIVE_WALL_EXPERT");
                assert_eq!(row["final"], json!([0.5, 0.25, 0.25]));
            } else {
                assert_eq!(row["final"], row["original"]);
            }
            assert_eq!(sidecar.report(&oos).unwrap()["pending"], 1);
            drop(sidecar);
            let recovered = LiveWall::open(&package, &paired_dir, &oos).unwrap();
            if scenario == 0 {
                let mut identity =
                    atomic_json::read::<Value>(&paired_dir.join("identity.json")).unwrap();
                identity
                    .as_object_mut()
                    .unwrap()
                    .remove("wall_evidence_policy");
                atomic_json::write_pretty(&paired_dir.join("identity.json"), &identity).unwrap();
                assert!(
                    LiveWall::open(&package, &paired_dir, &oos).is_err(),
                    "legacy evidence policy must not mix with repaired admission"
                );
            }
            oos.tick(&facts(&trades, 1801100), 1801100).unwrap();
            assert_eq!(recovered.report(&oos).unwrap()["scored"], 1);
            let late_dir = output.join("late_sidecar");
            let mut late = LiveWall::open(&package, &late_dir, &oos).unwrap();
            late.record(&oos.predictions[0], &oos, || 1801100).unwrap();
            assert!(late.predictions.is_empty());
            assert_eq!(late.rejected_late, 1);
        }
    }
    #[test]
    fn v3_sidecar_is_causal_paired_recoverable_and_falls_back_exactly() {
        use crate::joint_microstructure_rebuild::{
            candidate_v3::{feature_names, Enhancement},
            live_wall::LiveWall,
            model::Model,
        };
        use trading_core::liquidity_candidates_v3::*;
        for scenario in 0..8 {
            let (input, output, trades) = fixture();
            let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
            let names = feature_names().unwrap();
            let expert = Model::fit(&[vec![0.; names.len()]], &[0], 1, 0, 1).unwrap();
            let artifact_dir = output.join("v3_model");
            fs::create_dir(&artifact_dir).unwrap();
            let package = artifact_dir.join("wall_candidate.json");
            let payload = json!({"schema_version":"joint_v3_probability_enhancement.v1","feature_protocol":"joint_candidate_v3_features.v1",
                "variant":"wall","frozen_base_sha256":oos.model_sha256,"dataset_sha256":"b".repeat(64),"frozen_at_ms":1198000,
                "selection":{"trained_through_ms":4,"selected_through_ms":5,"calibrated_through_ms":6,"weight":0.5,"feature_count":156},
                "enhancement":Enhancement::new(names,expert,0.5).unwrap(),"actionable":false,"release_ready":false,"requires_prospective_validation":true});
            atomic_json::write_pretty(&package, &payload).unwrap();
            atomic_json::write_pretty(&artifact_dir.join("report.json"),&json!({"frozen_base_sha256":oos.model_sha256,"dataset_sha256":"b".repeat(64),
                "artifact_sha256":{"wall_candidate.json":crate::raw_joint_model::sha(&package).unwrap()}})).unwrap();
            let paired_dir = output.join("paired_v3");
            let mut sidecar = LiveWall::open(&package, &paired_dir, &oos).unwrap();
            for second in 1..=181 {
                let now = 1200000 + second * 1000 + 100;
                let f = facts(&trades, now);
                if scenario != 1 && (scenario != 5 || matches!(second, 121 | 181)) {
                    let generated = now - 1100;
                    let mut wall = crate::shock_candidate_oos::tests::wall_snapshot(generated);
                    wall.run_id = if scenario == 3 && second >= 150 {
                        "restart"
                    } else {
                        "source"
                    }
                    .into();
                    wall.config_hash = "config".into();
                    if scenario == 2 && second == 150 {
                        wall.depth_sequence_continuous = false;
                    }
                    let policy = CandidatePolicyV3::default();
                    let bid = detect_liquidity_candidates_v3(
                        trading_core::liquidity_domain::LiquiditySide::Below,
                        100.,
                        1_000_000.,
                        &[CandidateLevelV3 {
                            price: 99.99,
                            quantity: 2000.,
                            peer_median_notional: Some(1000.),
                        }],
                        &policy,
                    )
                    .unwrap();
                    let candidate = LiquidityCandidateEvidenceV3 {
                        schema_version: "liquidity_candidate_evidence.v3".into(),
                        policy_version: CANDIDATE_POLICY_V3.into(),
                        policy,
                        peer_statistics: CandidatePeerStatisticsV3 {
                            method: if scenario == 6 {
                                "wrong"
                            } else {
                                "nearest_price_excluding_self_linear_median.v1"
                            }
                            .into(),
                            local_peer_levels: 50,
                            minimum_peer_levels: 20,
                        },
                        bid: Some(if scenario == 7 {
                            Default::default()
                        } else {
                            bid
                        }),
                        ask: Some(Default::default()),
                        rejections: vec![],
                    };
                    wall.near_book = Some(serde_json::from_value(json!({"schema_version":"near_book_evidence.v1","candidate_admission":candidate,
                        "observed_at_ms":generated,"depth_update_id":second,"reference_mid_price":100.,
                        "bid":{"observed_extent_bps":50.,"bands":[],"largest_levels":[]},"ask":{"observed_extent_bps":50.,"bands":[],"largest_levels":[]}})).unwrap());
                    sidecar.observe_wall(wall, now, now);
                }
                if scenario == 4 && second == 150 {
                    sidecar.source_unavailable("WALL_POLL_FAILED");
                }
                sidecar.capture(&f, now).unwrap();
                oos.tick(&f, now).unwrap();
            }
            sidecar
                .record(&oos.predictions[0], &oos, || 1381200)
                .unwrap();
            sidecar
                .record(&oos.predictions[0], &oos, || 1381300)
                .unwrap();
            assert_eq!(sidecar.predictions.len(), 1);
            let row = &sidecar.predictions[0];
            let used = matches!(scenario, 0 | 4);
            assert_eq!(
                row["candidate_input_audit"]["used_by_frozen_expert"], used,
                "scenario {scenario}"
            );
            if used {
                assert_eq!(row["route"], "V3_WALL_ENHANCEMENT");
                assert_eq!(
                    row["candidate_input_audit"]["phases"][0]["status"],
                    "USED_BY_V3"
                );
                assert_eq!(
                    row["wall_capture_diagnostics"]["phases"][0]["captured"],
                    true
                );
                assert!(row["wall_capture_diagnostics"]["phases"][0]["reason"].is_null());
                assert_eq!(
                    row["v3_feature_vector"]["values"].as_array().unwrap().len(),
                    156
                );
                for phase in 0..2 {
                    assert!(
                        row["near_book_phases"][phase]["received_at_ms"]
                            .as_i64()
                            .unwrap()
                            <= 1320000 + phase as i64 * 60000
                    );
                }
                let card =
                    crate::joint_microstructure_rebuild::live_wall_display::compact_prediction_card(
                        &oos.predictions[0],
                        Some(row),
                        false,
                    );
                assert!(
                    card.contains("V3墙增强") && card.contains("已用于概率"),
                    "{card}"
                );
            } else {
                assert_eq!(row["original"], row["final"], "scenario {scenario}");
            }
            let saved = row.clone();
            drop(sidecar);
            let recovered = LiveWall::open(&package, &paired_dir, &oos).unwrap();
            assert_eq!(recovered.predictions[0], saved);
            oos.tick(&facts(&trades, 1801100), 1801100).unwrap();
            let report = recovered.report(&oos).unwrap();
            assert_eq!(report["scored"], 1);
            assert_eq!(report["wall_scored"], usize::from(used));
        }
    }
    #[test]
    fn late_new_trade_cannot_revise_a_frozen_second() {
        let (input, output, trades) = fixture();
        let mut oos =
            JointOos::open(&input, &output, 1199000, "session".into(), "run".into()).unwrap();
        let now = 1201100;
        let f = facts(&trades, now);
        oos.tick(&f, now).unwrap();
        assert!(oos.active.is_some());
        let mut late = f.recent_agg_trades.last().unwrap().clone();
        late.aggregate_trade_id = late.aggregate_trade_id.map(|i| i + 1);
        late.ts = chrono::DateTime::from_timestamp_millis(1200000).unwrap();
        late.local_received_at = chrono::DateTime::from_timestamp_millis(1201500).unwrap();
        let mut f = f;
        f.generated_at_ms = 1201500;
        f.recent_agg_trades.push(late);
        oos.tick(&f, 1201500).unwrap();
        assert!(oos.active.is_none());
        assert!(oos.rejected.contains_key("LATE_TRADE_AFTER_SECOND_FREEZE"));
        assert_eq!(oos.status, "DEGRADED:LATE_TRADE_AFTER_SECOND_FREEZE");
        let rows: Vec<Value> = read_ledger(&output.join("rejections.csv")).unwrap();
        let e = &rows.last().unwrap()["evidence"];
        assert_eq!(e["schema_version"], "late_trade_freeze_diagnostic.v1");
        assert_eq!(e["frozen_second_ms"], 1200000);
        assert_eq!(
            e["previous_max_trade_id"],
            f.recent_agg_trades[f.recent_agg_trades.len() - 2]
                .aggregate_trade_id
                .unwrap()
        );
        assert_eq!(
            e["offending_trade_id"],
            f.recent_agg_trades
                .last()
                .unwrap()
                .aggregate_trade_id
                .unwrap()
        );
        assert_eq!(e["trade_event_at_ms"], 1200000);
        assert_eq!(e["trade_received_at_ms"], 1201500);
        assert_eq!(e["source_generated_at_ms"], 1201500);
        assert_eq!(e["consumer_received_at_ms"], 1201500);
        assert_eq!(e["previous_input_received_at_ms"], 1201100);
        assert_eq!(e["received_before_previous_input"], false);
    }
    #[test]
    fn late_trade_diagnostic_distinguishes_received_early_but_published_later() {
        let (input, output, trades) = fixture();
        let mut oos =
            JointOos::open(&input, &output, 1199000, "session".into(), "run".into()).unwrap();
        let mut f = facts(&trades, 1201100);
        oos.tick(&f, 1201100).unwrap();
        let mut late = f.recent_agg_trades.last().unwrap().clone();
        late.aggregate_trade_id = late.aggregate_trade_id.map(|i| i + 1);
        late.ts = chrono::DateTime::from_timestamp_millis(1200000).unwrap();
        late.local_received_at = chrono::DateTime::from_timestamp_millis(1200900).unwrap();
        f.generated_at_ms = 1201500;
        f.recent_agg_trades.push(late);
        oos.tick(&f, 1201700).unwrap();
        let rows: Vec<Value> = read_ledger(&output.join("rejections.csv")).unwrap();
        let e = &rows.last().unwrap()["evidence"];
        assert_eq!(e["received_before_previous_input"], true);
        assert_eq!(e["trade_receive_to_publish_ms"], 600);
        assert_eq!(e["publish_to_consumer_ms"], 200);
        assert!(oos.active.is_none());
        assert!(oos.predictions.is_empty());
    }

    #[test]
    fn existing_complete_closed_minute_cache_avoids_ten_minute_preheat() {
        let (input, output, trades) = fixture();
        let mut oos =
            JointOos::open(&input, &output, 1199000, "session".into(), "run".into()).unwrap();
        let now = 1201100;
        let mut f = facts(&trades, now);
        f.recent_agg_trades
            .retain(|t| t.ts.timestamp_millis() > 1199000);
        f.closed_kline_health = trading_core::liquidity_service::ClosedKlineHealthV1 {
            closed_count_10m: 10,
            last_closed_age_ms: Some(1101),
            gap_count_10m: 0,
            ..Default::default()
        };
        f.ten_minute_pricing = Some(trading_core::ten_minute_context::TenMinuteBaseFeaturesV1 {
            generated_at_ms: now,
            window_start_ms: 1200000,
            realized_volatility_600s_bps: Some(10.),
            ..Default::default()
        });
        oos.tick(&f, now).unwrap();
        assert!(oos.active.is_some());
        assert!(
            (oos.active.as_ref().unwrap().volatility - 10. * (600000_f64 / 540000.).sqrt()).abs()
                < 1e-12
        );
    }
    #[test]
    fn late_restart_and_future_clocks_are_rejected() {
        assert!(admit_clock(600000, 601500, 599000, 599000, 0).is_ok());
        assert!(admit_clock(600000, 602001, 599000, 599000, 0).is_err());
        assert!(admit_clock(600000, 601500, 600001, 599000, 0).is_err());
        assert!(admit_clock(600000, 601500, 599000, 600000, 0).is_err());
        assert!(admit_clock(600000, 601500, 599000, 599000, 600000).is_err());
    }
    #[test]
    fn delayed_compute_cannot_be_backdated_to_input_receipt() {
        let (input, output, trades) = fixture();
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=120 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        oos.set_clock(|| 1400000);
        let now = 1321100;
        oos.tick(&facts(&trades, now), now).unwrap();
        assert!(oos.predictions.is_empty());
        assert!(oos.active.is_none());
        assert!(oos.rejected.contains_key("COMPUTE_DEADLINE_MISSED"));
    }
    #[test]
    fn recovery_rejects_tampered_prediction_and_frozen_artifact() {
        let (input, output, trades) = fixture();
        let mut oos = JointOos::open(&input, &output, 1199000, "s".into(), "r".into()).unwrap();
        for second in 1..=182 {
            let now = 1200000 + second * 1000 + 100;
            oos.tick(&facts(&trades, now), now).unwrap();
        }
        let mut p = oos.predictions[0].clone();
        p.prediction_time_ms = p.target_settlement_ms;
        let row = format!(
            "event_id,record_json\n{},{}\n",
            p.event_id,
            trading_infra::storage::csv::escape_field(&serde_json::to_string(&p).unwrap())
        );
        fs::write(output.join("predictions.csv"), row).unwrap();
        assert!(JointOos::open(&input, &output, 1400000, "s".into(), "r2".into()).is_err());
        let mut model: Value = atomic_json::read(&input).unwrap();
        model["models"][2]["coefficients"][0] = json!(9.);
        atomic_json::write_pretty(&input, &model).unwrap();
        assert!(JointOos::open(&input, &output, 1400000, "s".into(), "r3".into()).is_err());
    }
    #[test]
    fn duplicate_ids_are_allowed_but_gaps_and_future_receipts_are_not() {
        let t = |id, ts, received| trading_core::liquidity_service::AggTradeSnapshot {
            aggregate_trade_id: Some(id),
            first_trade_id: None,
            last_trade_id: None,
            ts: chrono::DateTime::from_timestamp_millis(ts).unwrap(),
            price: 100.,
            quantity: 1.,
            aggressive_buy: true,
            exchange_event_time: None,
            transaction_time: None,
            local_received_at: chrono::DateTime::from_timestamp_millis(received).unwrap(),
            committed_frame: None,
        };
        let mut buffer = std::collections::BTreeMap::new();
        merge_trades(&mut buffer, &[t(10, 10, 11), t(11, 11, 12)], 20).unwrap();
        merge_trades(&mut buffer, &[t(11, 11, 12), t(12, 12, 13)], 20).unwrap();
        assert!(merge_trades(&mut buffer, &[t(14, 14, 15)], 20).is_err());
        assert!(merge_trades(&mut buffer, &[t(13, 13, 21)], 20).is_err());
    }
}
