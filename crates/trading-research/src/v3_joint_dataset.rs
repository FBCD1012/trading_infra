//! Closed Raw Tape receipt-time reconstruction, never historical online OOS.
use crate::{
    fixed_joint_oos::FrozenJoint,
    joint_microstructure_rebuild::candidate_v3::{FeatureVector, JointInput},
    raw_joint_model::{fusion_predict, Window},
    raw_path_model::PhaseRow,
    vision_m0_replay::pre_t0_volatility,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use trading_core::market_ingress::{MarketFeedKind, MarketFrameSourceV1};
use trading_core::{
    event_contract::{up_contract_outcome, EventOutcome},
    path_structure_raw_v2::{
        PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    },
    raw_path_features::prefix_features,
};
use trading_infra::market_tape::{
    CommittedMarketRawFrame, MarketRawRecordKindV1, RawMarketPayload,
};

pub const DATASET_PROTOCOL: &str = "joint_v3_receipt_dataset.v1";

/// A single actual interactive joint and its matching frozen dependencies.
/// Historical single-model artifacts need not impersonate a three-variant bundle.
pub struct JointInference<'a> {
    pub m2: &'a crate::ten_minute_m2::FrozenM2ProbabilityModel,
    pub m3: &'a crate::ten_minute_m2::FrozenM2ProbabilityModel,
    pub path: &'a crate::fixed_joint_model::FrozenPath,
    pub joint: &'a trading_core::raw_joint_probability::LogisticModel,
    pub cutoff_ms: i64,
}
const RECENT_TRADE_IDENTITIES: usize = 16_384;
#[derive(PartialEq, Eq)]
struct TradeIdentity {
    time: i64,
    price: u64,
    quantity: u64,
    maker: bool,
    first: Option<u64>,
    last: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JointRow {
    pub input: JointInput,
    pub strike: f64,
    pub terminal_price: f64,
    pub outcome: usize,
    pub strike_trade_ms: i64,
    pub settlement_trade_ms: i64,
    /// Diagnostic only; the live-compatible target uses last-at/before.
    pub first_after_boundary_price: Option<f64>,
    pub phase_max_received_at_ms: [i64; 2],
    pub pre_t0_history_available_at_ms: i64,
    pub trade_features: [Vec<f64>; 2],
    pub wall: Option<FeatureVector>,
    pub wall_reason: Option<String>,
    pub wall_ingress: Option<[u64; 2]>,
}

#[derive(Default, Clone)]
struct Second {
    time: i64,
    price: f64,
    available: i64,
    buy: f64,
    sell: f64,
    count: usize,
    max_quote: f64,
}
#[derive(Default)]
pub struct TradeReplay {
    seconds: BTreeMap<i64, Second>,
    minutes: BTreeMap<i64, (f64, i64, i64)>,
    settlements: BTreeMap<i64, (f64, i64, i64)>,
    last: Option<(u64, i64, u64, f64, f64, bool)>,
    recent: BTreeMap<u64, TradeIdentity>,
    first_time: Option<i64>,
    sequence: Option<u64>,
    clock: Option<i64>,
    gaps: Vec<(i64, i64)>,
    open_gap: Option<i64>,
    pub duplicates: u64,
    pub historical_duplicates: u64,
    pub records: u64,
    pub recovery_records: u64,
    pub rejected_order: u64,
}
impl TradeReplay {
    fn gap(&mut self, at: i64) {
        let from = self.last.map_or(at, |x| x.1);
        self.gaps.push((from.min(at), from.max(at)));
    }
    pub fn continuous(&self, from: i64, through: i64) -> bool {
        self.gaps.iter().all(|&(a, b)| b < from || a > through)
            && self.open_gap.is_none_or(|a| a > through)
    }
    pub fn accept(&mut self, frame: CommittedMarketRawFrame) -> Result<()> {
        ensure!(
            frame.feed == MarketFeedKind::AggTrade && frame.symbol == "BTCUSDT",
            "TRADE_FRAME_IDENTITY"
        );
        let at = frame
            .identity
            .as_ref()
            .map_or(frame.durable_at.timestamp_millis(), |i| {
                i.received_at
                    .timestamp_millis()
                    .max(frame.durable_at.timestamp_millis())
            });
        if self.clock.is_some_and(|c| at < c) {
            self.gap(at);
        }
        self.clock = Some(at.max(self.clock.unwrap_or(at)));
        if frame.kind != MarketRawRecordKindV1::Data {
            if matches!(
                frame.kind,
                MarketRawRecordKindV1::ExternalGap
                    | MarketRawRecordKindV1::GenerationStarted
                    | MarketRawRecordKindV1::GenerationEnded
            ) {
                self.gap(at);
                self.open_gap = Some(self.open_gap.unwrap_or(self.last.map_or(at, |x| x.1)));
            }
            return Ok(());
        }
        let i = frame.identity.context("TRADE_DATA_IDENTITY")?;
        ensure!(
            i.feed == frame.feed
                && i.symbol == frame.symbol
                && i.connection_generation == frame.connection_generation,
            "TRADE_DATA_IDENTITY"
        );
        if let Some(previous) = self.sequence {
            ensure!(i.ingress_sequence > previous, "ARCHIVE_SEQUENCE_OVERLAP");
            if previous.checked_add(1) != Some(i.ingress_sequence) {
                self.gap(at);
            }
        }
        self.sequence = Some(i.ingress_sequence);
        let bytes = match frame.payload {
            RawMarketPayload::Text(b) | RawMarketPayload::Binary(b) => b,
            _ => anyhow::bail!("TRADE_PAYLOAD_MISSING"),
        };
        let wrapper: Value = serde_json::from_slice(&bytes)?;
        let v = wrapper.get("data").unwrap_or(&wrapper);
        ensure!(
            v["s"] == "BTCUSDT"
                && (v["e"] == "aggTrade"
                    || v.get("e").is_none()
                        && frame.source == Some(MarketFrameSourceV1::RestRecovery))
                && matches!(
                    frame.source,
                    Some(MarketFrameSourceV1::WebSocket | MarketFrameSourceV1::RestRecovery)
                ),
            "TRADE_PAYLOAD_PROTOCOL"
        );
        let id = v["a"].as_u64().context("AGG_ID")?;
        let t = v["T"].as_i64().context("TRADE_TIME")?;
        let p: f64 = v["p"].as_str().context("PRICE")?.parse()?;
        let q: f64 = v["q"].as_str().context("QUANTITY")?.parse()?;
        let maker = v["m"].as_bool().context("MAKER")?;
        let trade_id = |key: &str| -> Result<Option<u64>> {
            v.get(key)
                .map(|value| value.as_u64().context("UNDERLYING_TRADE_ID"))
                .transpose()
        };
        let identity = TradeIdentity {
            time: t,
            price: p.to_bits(),
            quantity: q.to_bits(),
            maker,
            first: trade_id("f")?,
            last: trade_id("l")?,
        };
        ensure!(
            identity.first.is_some() == identity.last.is_some()
                && identity
                    .first
                    .zip(identity.last)
                    .is_none_or(|(f, l)| f <= l),
            "UNDERLYING_TRADE_RANGE"
        );
        ensure!(
            t > 0 && p.is_finite() && p > 0. && q.is_finite() && q >= 0. && (p * q).is_finite(),
            "TRADE_VALUES"
        );
        if let Some((old, old_t, generation, ..)) = self.last {
            if generation != frame.connection_generation {
                self.gap(t.max(at));
            }
            // Receipt/local sequence/generation checks above must still run on replayed data.
            // An old ID alone is not proof: all canonical trade facts must match.
            if self.recent.get(&id) == Some(&identity) {
                self.duplicates += 1;
                self.historical_duplicates += u64::from(id != old);
                return Ok(());
            }
            if id <= old || t < old_t {
                self.gap(t.min(old_t));
                self.gap(at.max(old_t));
                self.rejected_order += 1;
                return Ok(());
            }
            if old.checked_add(1) != Some(id) {
                self.gap(t.max(at));
            }
        }
        if let Some(from) = self.open_gap.take() {
            self.gaps.push((from.min(t), at.max(t).max(from)));
        }
        self.first_time.get_or_insert(t);
        self.recent.insert(id, identity);
        if self.recent.len() > RECENT_TRADE_IDENTITIES {
            self.recent.pop_first();
        }
        self.last = Some((id, t, frame.connection_generation, p, q, maker));
        self.records += 1;
        self.recovery_records += u64::from(frame.source == Some(MarketFrameSourceV1::RestRecovery));
        let end = (t - 1).div_euclid(1000) * 1000 + 1000;
        let s = self.seconds.entry(end).or_default();
        s.time = t;
        s.price = p;
        s.available = s.available.max(at);
        s.count += 1;
        s.max_quote = s.max_quote.max(p * q);
        if maker {
            s.sell += p * q
        } else {
            s.buy += p * q
        };
        self.minutes
            .insert(t.div_euclid(60000) * 60000 + 59999, (p, at, t));
        let boundary = t.div_euclid(600000) * 600000;
        if t - boundary <= 2000 {
            self.settlements.entry(boundary).or_insert((p, t, at));
        }
        Ok(())
    }
    pub fn window_starts(&self) -> Vec<i64> {
        let (Some(first), Some((_, last, ..))) = (self.first_time, self.last) else {
            return vec![];
        };
        let first = (first + 599999).div_euclid(600000) * 600000;
        (first..=last - 600000).step_by(600000).collect()
    }
    pub fn price_at(&self, second: i64, deadline: i64, max_age: i64) -> Result<(f64, i64)> {
        let s = self
            .seconds
            .range(..=second)
            .next_back()
            .context("PRICE_MISSING")?
            .1;
        ensure!(second - s.time <= max_age, "TRADE_STALE");
        ensure!(s.available <= deadline, "TRADE_NOT_AVAILABLE");
        ensure!(
            self.seconds
                .get(&second)
                .is_none_or(|b| b.available <= second + 2000),
            "LATE_SECOND_INPUT"
        );
        Ok((s.price, s.time))
    }
    pub fn settlement_at(&self, target: i64) -> Result<(f64, i64)> {
        let &(p, t, a) = self
            .settlements
            .get(&target)
            .context("SETTLEMENT_MISSING")?;
        ensure!(
            (target..=target + 2000).contains(&t) && a <= target + 2000,
            "SETTLEMENT_LATE"
        );
        Ok((p, t))
    }
    pub fn infer_window(&self, start: i64, frozen: &FrozenJoint, build: &str) -> Result<JointRow> {
        self.infer_components(
            start,
            &JointInference {
                m2: &frozen.m2,
                m3: &frozen.m3,
                path: &frozen.path,
                joint: &frozen.models[2],
                cutoff_ms: frozen.cutoff(),
            },
            build,
        )
    }
    pub fn close_archive(&mut self, last_sequence: u64) -> Result<()> {
        ensure!(
            self.sequence.is_none_or(|s| s == last_sequence),
            "ARCHIVE_ENDPOINT_MISMATCH"
        );
        self.sequence = Some(last_sequence);
        Ok(())
    }
    pub fn infer_components(
        &self,
        start: i64,
        frozen: &JointInference<'_>,
        build: &str,
    ) -> Result<JointRow> {
        ensure!(
            frozen.cutoff_ms >= frozen.m2.trained_through_ms
                && frozen.cutoff_ms >= frozen.m3.trained_through_ms
                && frozen.cutoff_ms >= frozen.path.selected_through_ms,
            "JOINT_COMPONENT_CUTOFF"
        );
        ensure!(
            frozen.joint.feature_names
                == trading_core::raw_joint_probability::fusion_feature_names(true),
            "JOINT_COMPONENT_FEATURES"
        );
        ensure!(
            start > frozen.cutoff_ms && start % 600000 == 0,
            "FUTURE_BASE_OR_WINDOW_CLOCK"
        );
        ensure!(
            self.continuous(start - 600000, start + 602000),
            "RAW_TAPE_DISCONTINUITY"
        );
        let (strike, strike_trade_ms) = self.price_at(start, start + 2000, 2000)?;
        let o = Observation {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: format!("v3-joint:BTCUSDT:{start}"),
            symbol: "BTCUSDT".into(),
            window_start_ms: start,
            target_settlement_ms: start + 600000,
            observation_time_ms: start,
            strike_price: strike,
            source_as_of_ms: strike_trade_ms,
            source_age_ms: start - strike_trade_ms,
            source_sequence_continuous: true,
            config_hash: DATASET_PROTOCOL.into(),
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: build.into(),
            actionable: false,
        };
        let mut history_available = 0;
        let candles = self
            .minutes
            .range(start - 600000..start)
            .map(|(&t, &(p, a, trade_time))| {
                ensure!(
                    (0..=2000).contains(&(t - trade_time)),
                    "M0_MINUTE_CLOSE_STALE"
                );
                ensure!(a <= start + 2000, "M0_NOT_AVAILABLE");
                history_available = history_available.max(a);
                Ok((t, p))
            })
            .collect::<Result<Vec<_>>>()?;
        let volatility = pre_t0_volatility(&candles, start)?;
        let mut rows = vec![];
        let mut trade_features = vec![];
        let mut availability = [0; 2];
        for (i, phase) in [120, 180].into_iter().enumerate() {
            let deadline = start + phase * 1000 + 2000;
            let points = (0..=phase)
                .map(|second| {
                    let second = start + second * 1000;
                    let (price, t) = self.price_at(second, deadline, 3000)?;
                    let latest = self.seconds.range(..=second).next_back().unwrap().1;
                    availability[i] = availability[i].max(latest.available);
                    let bucket = self.seconds.get(&second);
                    Ok(Point {
                        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                        event_id: o.event_id.clone(),
                        window_start_ms: start,
                        target_settlement_ms: start + 600000,
                        second_ms: second,
                        as_of_ms: t,
                        reference_price: price,
                        signed_distance_to_strike_bps: (price / strike - 1.) * 10000.,
                        aggressive_buy_notional: bucket.map_or(0., |s| s.buy),
                        aggressive_sell_notional: bucket.map_or(0., |s| s.sell),
                        trade_count: bucket.map_or(0, |s| s.count),
                        max_trade_notional: bucket.map_or(0., |s| s.max_quote),
                        source_age_ms: second - t,
                        sequence_continuous: true,
                        valid: true,
                        collector_protocol: o.collector_protocol.clone(),
                        collector_build_sha: build.into(),
                        actionable: false,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let mut features = vec![];
            for seconds in [5, 15, 30] {
                let tail = &points[points.len() - seconds - 1..];
                let buckets = &tail[1..];
                let buy = buckets
                    .iter()
                    .map(|p| p.aggressive_buy_notional)
                    .sum::<f64>();
                let sell = buckets
                    .iter()
                    .map(|p| p.aggressive_sell_notional)
                    .sum::<f64>();
                let displacement =
                    (tail.last().unwrap().reference_price / tail[0].reference_price - 1.) * 10000.;
                let path = tail
                    .windows(2)
                    .map(|w| (w[1].reference_price / w[0].reference_price - 1.).abs() * 10000.)
                    .sum::<f64>();
                features.extend([
                    buy.ln_1p(),
                    sell.ln_1p(),
                    (buckets.iter().map(|p| p.trade_count).sum::<usize>() as f64).ln_1p(),
                    buckets
                        .iter()
                        .map(|p| p.max_trade_notional)
                        .fold(0., f64::max)
                        .ln_1p(),
                    if buy + sell > 0. {
                        (buy - sell) / (buy + sell)
                    } else {
                        0.
                    },
                    displacement,
                    path,
                    f64::from(path > 0.),
                    if path > 0. { displacement / path } else { 0. },
                ]);
            }
            trade_features.push(features);
            rows.push(PhaseRow {
                event_id: o.event_id.clone(),
                window_start_ms: start,
                target_settlement_ms: start + 600000,
                elapsed_seconds: phase,
                collector_protocol: o.collector_protocol.clone(),
                collector_build_sha: build.into(),
                features: prefix_features(&o, &points, phase)?,
                up_bps: 0.,
                down_bps: 0.,
                actionable: false,
            });
        }
        let w = Window {
            event_id: o.event_id.clone(),
            m2: rows.remove(0),
            m3: rows.remove(0),
            actual_up: false,
        };
        let evidence = frozen
            .path
            .evidence(&frozen.m2, &frozen.m3, &w, volatility)?;
        let probability = fusion_predict(frozen.joint, std::slice::from_ref(&evidence), true)?[0];
        let mut path120 = vec![];
        for side in ["up", "down"] {
            let h = frozen
                .path
                .heads
                .iter()
                .find(|h| h.phase == 120 && h.side == side)
                .context("PATH_HEAD")?;
            let q = if h.models.is_empty() {
                h.constants
            } else {
                [
                    h.models[0].predict(&w.m2.features)?,
                    h.models[1].predict(&w.m2.features)?,
                    h.models[2].predict(&w.m2.features)?,
                ]
            };
            path120.extend(
                crate::ten_minute_path_risk_v2::project_non_crossing_quantiles(
                    q.map(|x| x.max(0.)),
                ),
            );
        }
        let (terminal_price, settlement_trade_ms) =
            self.price_at(start + 600000, start + 602000, 2000)?;
        let first_after_boundary_price = self.settlement_at(start + 600000).ok().map(|(p, _)| p);
        let outcome = match up_contract_outcome(strike, terminal_price) {
            EventOutcome::Win => 0,
            EventOutcome::Loss => 1,
            EventOutcome::Flat => 2,
        };
        Ok(JointRow {
            input: JointInput {
                window_start_ms: start,
                target_ms: start + 600000,
                original_probability: probability,
                p2: evidence.p2,
                p3: evidence.p3,
                path_phase120: path120.try_into().unwrap(),
                path: evidence.path.try_into().unwrap(),
            },
            strike,
            terminal_price,
            outcome,
            strike_trade_ms,
            settlement_trade_ms,
            first_after_boundary_price,
            phase_max_received_at_ms: availability,
            pre_t0_history_available_at_ms: history_available,
            trade_features: trade_features.try_into().unwrap(),
            wall: None,
            wall_reason: Some("NOT_JOINED".into()),
            wall_ingress: None,
        })
    }
}

pub fn build(
    closed: &std::path::Path,
    wall_dir: &std::path::Path,
    frozen_path: &std::path::Path,
    output: &std::path::Path,
) -> Result<()> {
    use crate::{
        joint_microstructure_rebuild::candidate_v3::project,
        raw_joint_model::sha,
        wall_candidate_replay::{archive_order_key, CandidatePhaseResult, REPLAY_PROTOCOL},
    };
    use serde_json::json;
    use std::{
        fs,
        io::{BufRead, BufReader},
    };
    use trading_infra::{market_tape::visit_archived_market_frames, storage::atomic_json};
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let wall_report: Value = serde_json::from_slice(&fs::read(wall_dir.join("report.json"))?)?;
    ensure!(
        wall_report["schema_version"] == REPLAY_PROTOCOL
            && wall_report["status"] == "COMPLETE_RECONSTRUCTION_ONLY"
            && wall_report["phases_sha256"] == sha(&wall_dir.join("phases.jsonl"))?
            && wall_report["sources_sha256"] == sha(&wall_dir.join("sources.json"))?,
        "WALL_SOURCE_IDENTITY"
    );
    let wall_report_sha = sha(&wall_dir.join("report.json"))?;
    let mut phases = BTreeMap::new();
    for line in BufReader::new(fs::File::open(wall_dir.join("phases.jsonl"))?).lines() {
        let p: CandidatePhaseResult = serde_json::from_str(&line?)?;
        ensure!(
            p.window_start_ms % 600000 == 0
                && [120, 180].contains(&p.phase_seconds)
                && p.cutoff_ms == p.window_start_ms + p.phase_seconds * 1000
                && p.evidence.is_some() != p.rejection.is_some(),
            "WALL_PHASE_IDENTITY"
        );
        ensure!(
            phases
                .insert((p.window_start_ms, p.phase_seconds), p)
                .is_none(),
            "DUPLICATE_WALL_PHASE"
        );
    }
    let frozen_bytes = fs::read(frozen_path)?;
    let frozen: FrozenJoint = serde_json::from_slice(&frozen_bytes)?;
    frozen.validate()?;
    let mut sources = vec![];
    for e in fs::read_dir(closed)? {
        let manifest_path = e?.path();
        let Some(name) = manifest_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| s.starts_with("segment-") && s.ends_with(".manifest.json"))
        else {
            continue;
        };
        let m: Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
        ensure!(
            m["schema_version"] == "market_tape_segment_manifest.v1"
                && m["feed"] == "agg_trade"
                && m["symbol"] == "BTCUSDT",
            "MANIFEST_IDENTITY"
        );
        let gzip = manifest_path.with_file_name(format!(
            "{}.market-tape-v1.gz",
            name.trim_end_matches(".manifest.json")
        ));
        let key = archive_order_key(&gzip)?;
        ensure!(
            m["last_sequence"].as_u64() == Some(key.0),
            "MANIFEST_SEQUENCE"
        );
        sources.push((key, gzip, manifest_path.clone(), sha(&manifest_path)?, m));
    }
    ensure!(!sources.is_empty(), "NO_TRADE_ARCHIVES");
    sources.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    let mut replay = TradeReplay::default();
    let mut manifests = vec![];
    for (key, path, manifest_path, hash, manifest) in &sources {
        ensure!(sha(manifest_path)? == *hash, "MANIFEST_CHANGED");
        let records =
            visit_archived_market_frames(path, MarketFeedKind::AggTrade, "BTCUSDT", |f| {
                replay.accept(f)
            })?;
        ensure!(
            replay.sequence.is_none_or(|s| s == key.0),
            "ARCHIVE_ENDPOINT_MISMATCH"
        );
        replay.sequence = Some(key.0);
        ensure!(sha(manifest_path)? == *hash, "MANIFEST_CHANGED");
        manifests.push(json!({"path":path,"manifest_path":manifest_path,"manifest_sha256":hash,"manifest":manifest,"verified_records":records}));
        tracing::info!(
            module = "v3-joint-research",
            event_code = "research.v3_joint.archive_replayed",
            partitions = manifests.len(),
            total = sources.len(),
            trades = replay.records,
            "V3 joint trade reconstruction"
        );
    }
    let builder = sha(&std::env::current_exe()?)?;
    let mut rows = vec![];
    let mut rejected = vec![];
    let mut counts = BTreeMap::<String, usize>::new();
    let mut wall_counts = BTreeMap::<String, usize>::new();
    let mut daily = BTreeMap::<String, [usize; 3]>::new();
    let starts = replay.window_starts();
    for start in &starts {
        let date = chrono::DateTime::from_timestamp_millis(*start)
            .context("START")?
            .format("%Y-%m-%d")
            .to_string();
        daily.entry(date.clone()).or_default()[0] += 1;
        let result = replay.infer_window(*start, &frozen, &builder);
        match result {
            Err(e) => {
                let reason = e.to_string();
                *counts.entry(reason.clone()).or_default() += 1;
                rejected.push(json!({"window_start_ms":start,"reason":reason}));
            }
            Ok(mut row) => {
                let pair = phases.get(&(*start, 120)).zip(phases.get(&(*start, 180)));
                let evidence = pair.and_then(|(a, b)| a.evidence.as_ref().zip(b.evidence.as_ref()));
                row.wall_reason = Some(pair.map_or("MISSING_PHASE".to_string(), |(a, b)| {
                    a.rejection
                        .clone()
                        .or(b.rejection.clone())
                        .unwrap_or("NO_CURRENT_CANDIDATE".into())
                }));
                if let Some((a, b)) = evidence {
                    match project(&row.input, Some([a, b])) {
                        Ok(Some(x)) => {
                            row.wall = Some(x);
                            row.wall_reason = None;
                            row.wall_ingress = Some([a.ingress_sequence, b.ingress_sequence]);
                        }
                        Ok(None) => {}
                        Err(e) => row.wall_reason = Some(format!("V3_REJECTED:{e}")),
                    }
                }
                *wall_counts
                    .entry(row.wall_reason.clone().unwrap_or("ELIGIBLE".into()))
                    .or_default() += 1;
                let d = daily.get_mut(&date).unwrap();
                d[1] += 1;
                d[2] += usize::from(row.wall.is_some());
                rows.push(row);
            }
        }
    }
    ensure!(
        wall_report_sha == sha(&wall_dir.join("report.json"))?
            && wall_report["phases_sha256"] == sha(&wall_dir.join("phases.jsonl"))?,
        "WALL_SOURCE_CHANGED"
    );
    let base_output = output.join("frozen_base.json");
    fs::write(&base_output, &frozen_bytes)?;
    fs::File::open(&base_output)?.sync_all()?;
    atomic_json::write_pretty_durable_new(&output.join("dataset.json"), &rows)?;
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &manifests)?;
    atomic_json::write_pretty_durable_new(&output.join("rejections.json"), &rejected)?;
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({"schema_version":DATASET_PROTOCOL,"status":"COMPLETE_RECONSTRUCTION_ONLY","actionable":false,"future_oos":false,"online_availability_verified":false,
        "attempted_windows":starts.len(),"original_joint_windows":rows.len(),"v3_eligible_windows":rows.iter().filter(|r|r.wall.is_some()).count(),"flat_windows":rows.iter().filter(|r|r.outcome==2).count(),"rejections":counts,"wall_coverage":wall_counts,"daily_utc":daily,"daily_columns":["attempted","original_joint","v3_eligible"],
        "trade_records":replay.records,"rest_recovery_records":replay.recovery_records,"duplicate_records":replay.duplicates,"proven_historical_duplicate_records":replay.historical_duplicates,"out_of_order_records":replay.rejected_order,"gap_records":replay.gaps.len(),"gap_records_meaning":"overlapping rejection intervals, not independent network outages","dedup_policy":"bounded canonical aggregate identity; checks time, price, quantity, maker and underlying trade range; never suppresses local sequence or generation gaps, never refreshes price/freshness","dedup_cache_limit":RECENT_TRADE_IDENTITIES,"partitions":sources.len(),
        "dataset_sha256":sha(&output.join("dataset.json"))?,"sources_sha256":sha(&output.join("sources.json"))?,"rejections_sha256":sha(&output.join("rejections.json"))?,"frozen_base_sha256":sha(&base_output)?,"frozen_base_cutoff_ms":frozen.cutoff(),"builder_binary_sha256":builder,"wall_directory":wall_dir,"wall_report_sha256":wall_report_sha,"wall_phases_sha256":wall_report["phases_sha256"],
        "target":"fixed T0+600s; strike and terminal use last-at/before boundary within 2s, receipt by boundary+2s; first-after is audit only","boundary_label_disagreements":rows.iter().filter(|r|r.first_after_boundary_price.is_some_and(|p|up_contract_outcome(r.strike,p)!=up_contract_outcome(r.strike,r.terminal_price))).count(),"source_tier":"CLOSED_RAW_TAPE_RECEIPT_TIME_RECONSTRUCTION","phase_deadline_ms":2000,"wall_cutoff_policy":"all depth prerequisites received and metadata-stamped by phase cut","trade_policy":"right-closed seconds; maximum carried trade age 3s; M0 minute close age <=2s; no missing-stream health invented; full pre-T0/label interval must be gap-free","limitations":["durable_at is metadata stamp, not actual sync/consumer completion","not actual historical online availability","static V3 candidates do not prove cancellation, execution or refill","retained single/band summaries may overlap and are not summed"]}),
    )?;
    Ok(())
}
