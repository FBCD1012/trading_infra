//! Read-only, phase-aligned local Raw Tape reconstruction for direction stacking.
use crate::{
    fixed_joint_model::replay_direction,
    fixed_joint_oos::FrozenJoint,
    raw_joint_model::{sha, Window},
    raw_path_model::PhaseRow,
    ten_minute_path_risk_v2::project_non_crossing_quantiles,
    vision_m0_replay::pre_t0_volatility,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
use trading_core::{
    event_contract::{same_contract_price, up_contract_outcome, EventOutcome},
    market_ingress::{MarketFeedKind, MarketFrameSourceV1},
    path_structure_raw_v2::{
        PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    },
    raw_path_features::prefix_features,
};
use trading_infra::{
    market_tape::{
        visit_archived_market_frames, CommittedMarketRawFrame, MarketRawRecordKindV1,
        RawMarketPayload,
    },
    storage::atomic_json,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PhaseInput {
    pub phase: i64,
    pub available_at_ms: i64,
    pub direction: Vec<f64>,
    pub path: Vec<f64>,
    pub trade: Vec<f64>,
    pub wall: Vec<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JointSample {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub strike: f64,
    pub terminal_price: f64,
    /// UP=0, DOWN=1, FLAT=2, matching the directional payoff contract.
    pub outcome: usize,
    pub phases: [PhaseInput; 2],
}
#[derive(Clone, Default)]
struct Second {
    last_t: i64,
    close: f64,
    buy: f64,
    sell: f64,
    count: usize,
    max_quote: f64,
    available: i64,
}
#[derive(Default)]
struct Replay {
    seconds: BTreeMap<i64, Second>,
    minutes: BTreeMap<i64, (f64, i64)>,
    settlements: BTreeMap<i64, (i64, u64, f64, i64)>,
    gaps: Vec<(i64, i64)>,
    last: Option<(u64, i64, u64, f64, f64)>,
    records: u64,
    duplicates: u64,
    rejected_order_by_source: BTreeMap<String, u64>,
}
impl Replay {
    fn accept(&mut self, frame: CommittedMarketRawFrame) -> Result<()> {
        if frame.kind != MarketRawRecordKindV1::Data {
            if let Some((_, t, _, _, _)) = self.last {
                if matches!(
                    frame.kind,
                    MarketRawRecordKindV1::ExternalGap
                        | MarketRawRecordKindV1::GenerationStarted
                        | MarketRawRecordKindV1::GenerationEnded
                ) {
                    self.gaps
                        .push((t, frame.durable_at.timestamp_millis().max(t)));
                }
            }
            return Ok(());
        }
        let identity = frame.identity.context("raw identity missing")?;
        let bytes = match frame.payload {
            RawMarketPayload::Text(v) | RawMarketPayload::Binary(v) => v,
            _ => anyhow::bail!("data has no payload"),
        };
        let wrapper: Value = serde_json::from_slice(&bytes)?;
        let v = wrapper.get("data").unwrap_or(&wrapper);
        ensure!(
            is_agg_trade_payload(v, frame.source),
            "unexpected archived aggTrade payload"
        );
        let id = v["a"].as_u64().context("aggTrade ID missing")?;
        let t = v["T"].as_i64().context("aggTrade time missing")?;
        let price: f64 = v["p"].as_str().context("price missing")?.parse()?;
        let quantity: f64 = v["q"].as_str().context("quantity missing")?.parse()?;
        let maker = v["m"].as_bool().context("maker missing")?;
        ensure!(
            t > 0 && price.is_finite() && price > 0. && quantity.is_finite() && quantity >= 0.,
            "invalid archived trade"
        );
        let available = identity
            .received_at
            .timestamp_millis()
            .max(frame.durable_at.timestamp_millis());
        if let Some((old, old_t, generation, p, q)) = self.last {
            if id == old
                && t == old_t
                && price.to_bits() == p.to_bits()
                && quantity.to_bits() == q.to_bits()
            {
                self.duplicates += 1;
                return Ok(());
            }
            if id <= old || t < old_t {
                *self
                    .rejected_order_by_source
                    .entry(format!("{:?}", frame.source))
                    .or_default() += 1;
                self.gaps.push((t.min(old_t), available.max(old_t)));
                return Ok(());
            }
            if id != old + 1 || generation != frame.connection_generation {
                self.gaps.push((old_t, t));
            }
        }
        self.last = Some((id, t, frame.connection_generation, price, quantity));
        self.records += 1;
        // Original RAW feature intervals are (second-1000, second].
        let end = (t - 1).div_euclid(1000) * 1000 + 1000;
        let s = self.seconds.entry(end).or_default();
        s.last_t = t;
        s.close = price;
        s.available = s.available.max(available);
        s.count += 1;
        let quote = price * quantity;
        if maker {
            s.sell += quote;
        } else {
            s.buy += quote;
        }
        s.max_quote = s.max_quote.max(quote);
        self.minutes
            .insert(t.div_euclid(60000) * 60000 + 59999, (price, available));
        let boundary = t.div_euclid(600000) * 600000;
        if t - boundary <= 2000 {
            self.settlements
                .entry(boundary)
                .or_insert((t, id, price, available));
        }
        Ok(())
    }
    fn point(&self, o: &Observation, second: i64, deadline: i64, build: &str) -> Result<Point> {
        let (_, latest) = self
            .seconds
            .range(..=second)
            .next_back()
            .context("PRICE_MISSING")?;
        ensure!(second - latest.last_t <= 3000, "TRADE_STALE");
        ensure!(
            latest.available <= deadline,
            "TRADE_NOT_AVAILABLE_AT_DECISION"
        );
        let bucket = self.seconds.get(&second);
        ensure!(
            bucket.is_none_or(|s| s.available <= second + 2000),
            "LATE_SECOND_INPUT"
        );
        Ok(Point {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: o.event_id.clone(),
            window_start_ms: o.window_start_ms,
            target_settlement_ms: o.target_settlement_ms,
            second_ms: second,
            as_of_ms: latest.last_t,
            reference_price: latest.close,
            signed_distance_to_strike_bps: (latest.close / o.strike_price - 1.) * 10000.,
            aggressive_buy_notional: bucket.map_or(0., |s| s.buy),
            aggressive_sell_notional: bucket.map_or(0., |s| s.sell),
            trade_count: bucket.map_or(0, |s| s.count),
            max_trade_notional: bucket.map_or(0., |s| s.max_quote),
            source_age_ms: second - latest.last_t,
            sequence_continuous: true,
            valid: true,
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: build.into(),
            actionable: false,
        })
    }
}
fn merge_gap_intervals(gaps: &mut Vec<(i64, i64)>) {
    gaps.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for &(start, end) in gaps.iter() {
        if let Some(last) = merged.last_mut().filter(|last| start <= last.1) {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    *gaps = merged;
}
fn is_agg_trade_payload(v: &Value, source: Option<MarketFrameSourceV1>) -> bool {
    v["s"] == "BTCUSDT"
        && (v["e"] == "aggTrade"
            || (v.get("e").is_none() && source == Some(MarketFrameSourceV1::RestRecovery)))
}
fn integer(v: &Value, k: &str) -> Result<i64> {
    v[k].as_i64().with_context(|| format!("missing {k}"))
}
fn finite(v: &Value, k: &str) -> Result<f64> {
    v[k].as_f64()
        .filter(|n| n.is_finite())
        .with_context(|| format!("missing/nonfinite {k}"))
}

fn micro_features(v: &Value, phase: i64, start: i64) -> Result<(Vec<f64>, Vec<f64>)> {
    let cutoff = start + phase * 1000;
    ensure!(
        v["schema_version"] == "shock_candidate_future_oos.v3" && v["actionable"] == false,
        "OBSERVATION_SCHEMA"
    );
    ensure!(
        integer(v, "cutoff_ms")? == cutoff && integer(v, "phase_ms")? == phase * 1000,
        "PHASE_MISMATCH"
    );
    ensure!(
        (cutoff..=cutoff + 2000).contains(&integer(v, "observed_at_ms")?),
        "OBSERVATION_DEADLINE"
    );
    let w = &v["dynamic_wall"];
    ensure!(
        w["schema_version"] == "dynamic_wall_frame.v1" && integer(w, "cutoff_ms")? == cutoff,
        "WALL_MISSING_OR_CLOCK"
    );
    ensure!(
        (cutoff - 2000..=cutoff).contains(&integer(w, "latest_snapshot_ms")?)
            && w["quality_reasons"].as_array().is_some_and(Vec::is_empty),
        "WALL_QUALITY"
    );
    // fixed bid/ask orientation; never choose orientation from the outcome.
    let (wall, _) = crate::special_signal_models::wall_signals(w, true)?;
    let f = &v["frozen_features"];
    ensure!(integer(f, "cutoff_ms")? == cutoff, "TRADE_FEATURE_CLOCK");
    let windows = f["windows"].as_array().context("TRADE_WINDOWS_MISSING")?;
    let mut trade = Vec::new();
    for horizon in [5000, 15000, 30000] {
        let selected = windows
            .iter()
            .filter(|w| w["horizon_ms"].as_i64() == Some(horizon))
            .collect::<Vec<_>>();
        ensure!(selected.len() == 1, "TRADE_WINDOW_DUPLICATE_OR_MISSING");
        let a = selected[0];
        for k in [
            "aggressive_buy_quote",
            "aggressive_sell_quote",
            "arrivals",
            "max_quote",
        ] {
            let n = finite(a, k)?;
            ensure!(n >= 0., "NEGATIVE_TRADE_VALUE");
            trade.push(n.ln_1p());
        }
        let pressure = finite(a, "net_pressure_share")?;
        ensure!(pressure.abs() <= 1.000001, "PRESSURE_RANGE");
        let displacement = finite(a, "displacement_bps")?;
        let path = finite(a, "path_length_bps")?;
        ensure!(path >= 0., "NEGATIVE_PATH");
        trade.extend([
            pressure,
            displacement,
            path,
            f64::from(path > 0.),
            if path > 0. { displacement / path } else { 0. },
        ]);
    }
    Ok((trade, wall))
}

fn make_window(
    start: i64,
    observations: &BTreeMap<(i64, i64), Value>,
    replay: &Replay,
    frozen: &FrozenJoint,
    build: &str,
) -> Result<JointSample> {
    ensure!(start % 600000 == 0, "WINDOW_NOT_ALIGNED");
    ensure!(
        replay
            .gaps
            .iter()
            .all(|&(a, b)| b < start - 600000 || a > start + 602000),
        "RAW_TAPE_DISCONTINUITY"
    );
    let (_, latest) = replay
        .seconds
        .range(..=start)
        .next_back()
        .context("T0_MISSING")?;
    ensure!(
        start - latest.last_t <= 2000 && latest.available <= start + 2000,
        "T0_STALE_OR_LATE"
    );
    let o = Observation {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: format!("joint-micro:BTCUSDT:{start}"),
        symbol: "BTCUSDT".into(),
        window_start_ms: start,
        target_settlement_ms: start + 600000,
        observation_time_ms: start,
        strike_price: latest.close,
        source_as_of_ms: latest.last_t,
        source_age_ms: start - latest.last_t,
        source_sequence_continuous: true,
        config_hash: "joint-micro-reconstruction.v1".into(),
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: build.into(),
        actionable: false,
    };
    let candles = replay
        .minutes
        .range(start - 600000..start)
        .map(|(&t, &(p, a))| {
            ensure!(a <= start + 2000, "M0_NOT_AVAILABLE");
            Ok((t, p))
        })
        .collect::<Result<Vec<_>>>()?;
    let volatility = pre_t0_volatility(&candles, start)?;
    let mut phase_rows = Vec::new();
    let mut micro = Vec::new();
    for phase in [120, 180] {
        let v = observations
            .get(&(start, phase))
            .context("MISSING_PHASE_OBSERVATION")?;
        let features = micro_features(v, phase, start)?;
        let decision_time = integer(v, "observed_at_ms")?;
        let points = (0..=phase)
            .map(|i| replay.point(&o, start + i * 1000, decision_time, build))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            same_contract_price(
                points.last().unwrap().reference_price,
                finite(v, "entry_price")?
            ),
            "ONLINE_REPLAY_PRICE_MISMATCH"
        );
        phase_rows.push(PhaseRow {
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
        micro.push(features);
    }
    let w = Window {
        event_id: o.event_id.clone(),
        m2: phase_rows[0].clone(),
        m3: phase_rows[1].clone(),
        actual_up: false,
    };
    let evidence = frozen
        .path
        .evidence(&frozen.m2, &frozen.m3, &w, volatility)?;
    let p2 = replay_direction(&frozen.m2, &w, volatility)?;
    let mut phases = Vec::new();
    for (i, phase) in [120, 180].into_iter().enumerate() {
        let path = if phase == 120 {
            let mut q = Vec::new();
            for side in ["up", "down"] {
                let head = frozen
                    .path
                    .heads
                    .iter()
                    .find(|h| h.phase == 120 && h.side == side)
                    .context("PATH_HEAD_MISSING")?;
                let v = if head.models.is_empty() {
                    head.constants
                } else {
                    [
                        head.models[0].predict(&w.m2.features)?,
                        head.models[1].predict(&w.m2.features)?,
                        head.models[2].predict(&w.m2.features)?,
                    ]
                };
                q.extend(project_non_crossing_quantiles(v.map(|v| v.max(0.))));
            }
            q
        } else {
            evidence.path.clone()
        };
        let (trade, wall) = micro[i].clone();
        phases.push(PhaseInput {
            phase,
            available_at_ms: integer(&observations[&(start, phase)], "observed_at_ms")?,
            direction: if phase == 120 {
                vec![p2]
            } else {
                vec![p2, evidence.p3]
            },
            path,
            trade,
            wall,
        });
    }
    let &(time, _, terminal, available) = replay
        .settlements
        .get(&(start + 600000))
        .context("SETTLEMENT_MISSING")?;
    ensure!(
        (start + 600000..=start + 602000).contains(&time) && available <= start + 602000,
        "SETTLEMENT_LATE"
    );
    let outcome = match up_contract_outcome(o.strike_price, terminal) {
        EventOutcome::Win => 0,
        EventOutcome::Loss => 1,
        EventOutcome::Flat => 2,
    };
    Ok(JointSample {
        window_start_ms: start,
        target_ms: start + 600000,
        strike: o.strike_price,
        terminal_price: terminal,
        outcome,
        phases: phases.try_into().unwrap(),
    })
}

pub fn build(
    observations_file: &Path,
    tape_directory: &Path,
    frozen_file: &Path,
    output: &Path,
) -> Result<()> {
    ensure!(!output.exists(), "immutable dataset output exists");
    fs::create_dir_all(output)?;
    let bytes = fs::read(observations_file)?;
    let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    fs::write(output.join("observations.jsonl"), &bytes[..complete])?;
    fs::copy(frozen_file, output.join("frozen_base.json"))?;
    let frozen = FrozenJoint::load(&output.join("frozen_base.json"))?;
    let build = sha(&std::env::current_exe()?)?;
    let mut observations = BTreeMap::new();
    for line in bytes[..complete]
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
    {
        let v: Value = serde_json::from_slice(line)?;
        let key = (
            integer(&v, "window_start_ms")?,
            integer(&v, "phase_ms")? / 1000,
        );
        ensure!(
            observations.insert(key, v).is_none(),
            "duplicate phase observation"
        );
    }
    let mut paths = fs::read_dir(tape_directory)?
        .map(|e| Ok(e?.path()))
        .collect::<Result<Vec<_>>>()?;
    paths.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".market-tape-v1.gz"))
    });
    let mut source = Vec::new();
    for path in paths {
        let stem = path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .trim_end_matches(".market-tape-v1.gz");
        let manifest = path.with_file_name(format!("{stem}.manifest.json"));
        let m: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
        let sequence = m["last_sequence"]
            .as_u64()
            .context("archive last sequence missing")?;
        source.push((sequence, path, manifest, m));
    }
    source.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut replay = Replay::default();
    let mut manifests = Vec::new();
    for (_, path, manifest, m) in source {
        visit_archived_market_frames(&path, MarketFeedKind::AggTrade, "BTCUSDT", |f| {
            replay.accept(f)
        })?;
        manifests.push(json!({"path":path,"manifest_path":manifest,"manifest":m}));
        tracing::info!(
            event_code = "research.archive_replayed",
            partitions = manifests.len(),
            trades = replay.records,
            "joint dataset archive replay"
        );
    }
    let raw_gap_records = replay.gaps.len();
    merge_gap_intervals(&mut replay.gaps);
    let starts = observations
        .keys()
        .map(|&(s, _)| s)
        .collect::<std::collections::BTreeSet<_>>();
    let mut rows = Vec::new();
    let mut rejects = BTreeMap::<String, usize>::new();
    for start in &starts {
        match make_window(*start, &observations, &replay, &frozen, &build) {
            Ok(r) => rows.push(r),
            Err(e) => *rejects.entry(e.to_string()).or_default() += 1,
        }
    }
    atomic_json::write_pretty(&output.join("dataset.json"), &rows)?;
    atomic_json::write_pretty(&output.join("sources.json"), &manifests)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"microstructure_joint_dataset.v1","status":"COMPLETE_RESEARCH_ONLY","actionable":false,
        "observed_windows":starts.len(),"matched_windows":rows.len(),"rejections":rejects,"raw_trades":replay.records,"raw_duplicates":replay.duplicates,"gap_intervals":replay.gaps.len(),
        "raw_gap_records":raw_gap_records,"rejected_order_by_source":replay.rejected_order_by_source,
        "replay_policy":"conservative: reject windows intersecting late/out-of-order replay intervals; overlapping intervals merged, not independent outages",
        "source_tier":"LOCAL_RAW_TAPE_RECONSTRUCTION_WITH_RECORDED_WALL_PHASES","online_availability_verified":false,"future_oos":false,
        "dataset_sha256":sha(&output.join("dataset.json"))?,"observations_sha256":sha(&output.join("observations.jsonl"))?,"frozen_base_sha256":sha(&output.join("frozen_base.json"))?,
        "sources_sha256":sha(&output.join("sources.json"))?,"builder_binary_sha256":build,
        "target":"fixed T0+600 vs strike P(T0); UP/DOWN/FLAT; first post-boundary trade","decision_phases_seconds":[120,180],"max_observation_delay_ms":2000}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merging_gap_intervals_preserves_excluded_timestamps() {
        let original = vec![(10, 20), (1, 4), (3, 8), (20, 30), (50, 50), (11, 12)];
        let mut merged = original.clone();
        merge_gap_intervals(&mut merged);
        assert_eq!(merged, vec![(1, 8), (10, 30), (50, 50)]);
        for t in 0..60 {
            assert_eq!(
                original.iter().any(|&(a, b)| a <= t && t <= b),
                merged.iter().any(|&(a, b)| a <= t && t <= b)
            );
        }
    }
    #[test]
    fn rest_recovery_may_omit_websocket_event_type_but_websocket_may_not() {
        let v = json!({"s":"BTCUSDT"});
        assert!(is_agg_trade_payload(
            &v,
            Some(MarketFrameSourceV1::RestRecovery)
        ));
        assert!(!is_agg_trade_payload(
            &v,
            Some(MarketFrameSourceV1::WebSocket)
        ));
        assert!(!is_agg_trade_payload(
            &json!({"s":"BTCUSDT","e":"bookTicker"}),
            Some(MarketFrameSourceV1::RestRecovery)
        ));
    }
    #[test]
    fn phase_features_reject_future_observation_before_model_input() {
        let v = json!({"schema_version":"shock_candidate_future_oos.v3","actionable":false,"cutoff_ms":120000,"phase_ms":120000,"observed_at_ms":122001});
        assert_eq!(
            micro_features(&v, 120, 0).unwrap_err().to_string(),
            "OBSERVATION_DEADLINE"
        );
    }
    #[test]
    fn feature_bucket_uses_original_right_closed_interval() {
        let end = |t: i64| (t - 1).div_euclid(1000) * 1000 + 1000;
        assert_eq!(end(120000), 120000);
        assert_eq!(end(120001), 121000);
    }
}
