use super::{
    data::{validate_dataset_row, validate_snapshot},
    inventory::parse_snapshot,
};
use crate::{
    fixed_joint_oos::FrozenJoint,
    raw_joint_model::{Window, sha},
    raw_path_model::PhaseRow,
    ten_minute_path_risk_v2::project_non_crossing_quantiles,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

fn number(v: &Value, k: &str) -> Result<f64> {
    v[k].as_f64()
        .filter(|x| x.is_finite())
        .with_context(|| format!("MISSING_FEATURE:{k}"))
}
fn measurements(v: &Value) -> Result<(Vec<f64>, Vec<f64>)> {
    let mut trade = vec![];
    let windows = v["frozen_features"]["windows"]
        .as_array()
        .context("TRADE_WINDOWS")?;
    for h in [5000, 15000, 30000] {
        let selected = windows
            .iter()
            .filter(|x| x["horizon_ms"] == h)
            .collect::<Vec<_>>();
        ensure!(selected.len() == 1, "DUPLICATE_OR_MISSING_TRADE_WINDOW");
        let a = selected[0];
        for k in [
            "aggressive_buy_quote",
            "aggressive_sell_quote",
            "arrivals",
            "max_quote",
        ] {
            let x = number(a, k)?;
            ensure!(x >= 0., "NEGATIVE_TRADE");
            trade.push(x.ln_1p());
        }
        let pressure = number(a, "net_pressure_share")?;
        ensure!(pressure.abs() <= 1.000001, "PRESSURE_RANGE");
        let displacement = number(a, "displacement_bps")?;
        let length = number(a, "path_length_bps")?;
        ensure!(length >= 0., "NEGATIVE_PATH_LENGTH");
        trade.extend([
            pressure,
            displacement,
            length,
            f64::from(length > 0.),
            if length > 0. {
                displacement / length
            } else {
                0.
            },
        ]);
    }
    Ok((trade, wall_measurements(&v["dynamic_wall"])?))
}
pub(super) fn wall_measurements(w: &Value) -> Result<Vec<f64>> {
    let mut wall = vec![];
    for side in ["bid", "ask"] {
        let a = w.get(side).context("WALL_SIDE_MISSING")?;
        ensure!(a.is_object() || a.is_null(), "WALL_SIDE_INVALID");
        wall.push(f64::from(a.is_object()));
        for k in [
            "current_distance_bps",
            "peak_notional_usdt",
            "cancellation_ratio",
            "execution_ratio",
            "refill_ratio",
            "quantity_change_ratio",
            "approach_bps",
            "relative_distance_change_bps",
            "confirmed_wall_count",
            "absorbing_wall_count",
        ] {
            wall.push(if a.is_null() { 0. } else { number(a, k)? });
        }
        wall.push(f64::from(
            a.is_object() && number(a, "current_distance_bps")? <= 1.,
        ));
        let latency = &a["refill_latency_upper_bound_ms"];
        ensure!(
            latency.is_null() || latency.as_f64().is_some_and(|x| x.is_finite() && x >= 0.),
            "INVALID_REFILL_LATENCY"
        );
        wall.push(f64::from(!latency.is_null()));
        wall.push(latency.as_f64().unwrap_or(0.));
    }
    let both = w["bid"].is_object() && w["ask"].is_object();
    wall.push(f64::from(both));
    wall.push(if both {
        let a = number(&w["bid"], "peak_notional_usdt")?;
        let b = number(&w["ask"], "peak_notional_usdt")?;
        ensure!(a >= 0. && b >= 0., "NEGATIVE_WALL");
        a.ln_1p() - b.ln_1p()
    } else {
        0.
    });
    Ok(wall)
}

fn assemble(h: &Value, o: [&Value; 2], frozen: &FrozenJoint) -> Result<Value> {
    let e = &h["evidence"];
    let start = e["window_start_ms"].as_i64().context("WINDOW_MISSING")?;
    ensure!(start > frozen.cutoff(), "BASE_NOT_TIME_OUT_OF_SAMPLE");
    ensure!(
        h["schema_version"] == "historical_joint_prediction.v1"
            && h["actionable"] == false
            && h["online_availability_verified"] == false,
        "HISTORICAL_SCHEMA"
    );
    ensure!(
        e["target_settlement_ms"].as_i64() == Some(start + 600000),
        "WRONG_TARGET"
    );
    for (field, boundary) in [
        ("strike_event_time_ms", start),
        ("settlement_event_time_ms", start + 600000),
    ] {
        let t = h[field].as_i64().context("PRICE_TIME_MISSING")?;
        ensure!(
            (boundary - 2000..=boundary).contains(&t),
            "HISTORICAL_PRICE_CLOCK"
        );
    }
    let strike = number(h, "strike")?;
    let terminal = number(h, "settlement")?;
    ensure!(strike > 0. && terminal > 0., "BAD_PRICE");
    let raw = ["m2_features", "m3_features"]
        .map(|k| serde_json::from_value::<Vec<f64>>(h[k].clone()))
        .into_iter()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let phase_row = |i: usize| PhaseRow {
        event_id: format!("joint-rebuild:{start}"),
        window_start_ms: start,
        target_settlement_ms: start + 600000,
        elapsed_seconds: if i == 0 { 120 } else { 180 },
        collector_protocol: "historical_joint_prediction.v1".into(),
        collector_build_sha: "historical_replay".into(),
        features: raw[i].clone(),
        up_bps: 0.,
        down_bps: 0.,
        actionable: false,
    };
    let window = Window {
        event_id: format!("joint-rebuild:{start}"),
        m2: phase_row(0),
        m3: phase_row(1),
        actual_up: false,
    };
    let evidence = frozen.path.evidence(
        &frozen.m2,
        &frozen.m3,
        &window,
        number(h, "m0_volatility_bps")?,
    )?;
    ensure!(
        (evidence.p2 - number(e, "p2")?).abs() < 1e-10
            && (evidence.p3 - number(e, "p3")?).abs() < 1e-10,
        "BASE_REPLAY_MISMATCH"
    );
    let recorded: Vec<f64> = serde_json::from_value(e["path"].clone())?;
    ensure!(
        recorded.len() == evidence.path.len()
            && recorded
                .iter()
                .zip(&evidence.path)
                .all(|(a, b)| (a - b).abs() < 1e-10),
        "PATH_REPLAY_MISMATCH"
    );
    let mut p120 = vec![];
    for side in ["up", "down"] {
        let head = frozen
            .path
            .heads
            .iter()
            .find(|head| head.phase == 120 && head.side == side)
            .context("PATH_HEAD_MISSING")?;
        let q = if head.models.is_empty() {
            head.constants
        } else {
            [
                head.models[0].predict(&raw[0])?,
                head.models[1].predict(&raw[0])?,
                head.models[2].predict(&raw[0])?,
            ]
        };
        p120.extend(project_non_crossing_quantiles(q.map(|v| v.max(0.))));
    }
    let mut phases = vec![];
    for i in 0..2 {
        validate_snapshot(o[i], frozen.cutoff())?;
        ensure!(
            o[i]["window_start_ms"].as_i64() == Some(start)
                && o[i]["phase_ms"].as_i64() == Some(if i == 0 { 120000 } else { 180000 }),
            "SNAPSHOT_JOIN_MISMATCH"
        );
        let expected = strike * (1. + raw[i][0] / 10000.);
        ensure!(
            trading_core::event_contract::same_contract_price(
                expected,
                number(o[i], "entry_price")?
            ),
            "ONLINE_REPLAY_PRICE_MISMATCH"
        );
        let (trade, wall) = measurements(o[i])?;
        phases.push(json!({"phase":if i==0{120}else{180},"available_at_ms":o[i]["observed_at_ms"],
          "direction":if i==0{vec![evidence.p2]}else{vec![evidence.p2,evidence.p3]},"path":if i==0{p120.clone()}else{evidence.path.clone()},"trade":trade,"wall":wall}));
    }
    let outcome = if trading_core::event_contract::same_contract_price(strike, terminal) {
        2
    } else if terminal > strike {
        0
    } else {
        1
    };
    let p0 = frozen.models[2].predict(&trading_core::raw_joint_probability::fusion_features(
        evidence.p2,
        evidence.p3,
        &evidence.path,
        true,
    )?)?;
    ensure!(
        (p0 - number(&h["probabilities"], "interactive_path")?).abs() < 1e-10,
        "JOINT_REPLAY_MISMATCH"
    );
    let row = json!({"window_start_ms":start,"target_ms":start+600000,"strike":strike,"terminal_price":terminal,"outcome":outcome,"phases":phases,"frozen_joint_probability":p0,
      "source_tier":"PUBLIC_REPLAY_BASES_WITH_RECORDED_LOCAL_MICROSTRUCTURE","label_basis":"LAST_EVENT_AT_OR_BEFORE_BOUNDARY_MAX_2S","online_availability_verified":false});
    validate_dataset_row(&row, frozen.cutoff())?;
    Ok(row)
}

fn invalidates_snapshot(rejection: &Value, observation: &Value) -> bool {
    let later = rejection["recorded_at_ms"]
        .as_i64()
        .zip(observation["observed_at_ms"].as_i64())
        .is_some_and(|(r, o)| r > o);
    let future_failure = matches!(
        rejection["reason"].as_str(),
        Some(
            "SETTLEMENT_DEADLINE_MISSED"
                | "AGGTRADE_TRANSPORT_DISCONTINUITY"
                | "SUPERVISOR_QUALITY_INTERRUPTED"
        )
    );
    !(later && future_failure)
}

pub fn build(
    observation_path: &Path,
    rejection_path: &Path,
    replays: &[PathBuf],
    frozen_path: &Path,
    output: &Path,
) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let frozen = FrozenJoint::load(frozen_path)?;
    let obs_bytes = fs::read(observation_path)?;
    let (obs, tail) = parse_snapshot(&obs_bytes)?;
    ensure!(tail == 0, "PARTIAL_OBSERVATION_TAIL_RETRY");
    let rejection_bytes = fs::read(rejection_path)?;
    let (rejects, tail) = parse_snapshot(&rejection_bytes)?;
    ensure!(tail == 0, "PARTIAL_REJECTION_TAIL_RETRY");
    let mut by_key = BTreeMap::new();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut eligible_starts = BTreeSet::new();
    for o in &obs {
        let id = o["event_id"].as_str().context("OBS_ID_MISSING")?;
        if rejects
            .iter()
            .any(|r| r["event_id"].as_str() == Some(id) && invalidates_snapshot(r, o))
        {
            *reasons.entry("OBSERVATION_REJECTED".into()).or_default() += 1;
            continue;
        }
        if let Err(e) = validate_snapshot(o, frozen.cutoff()) {
            *reasons.entry(format!("snapshot:{e}")).or_default() += 1;
            continue;
        }
        let key = (
            o["window_start_ms"].as_i64().unwrap(),
            o["phase_ms"].as_i64().unwrap(),
        );
        if let Some(old) = by_key.insert(key, o) {
            ensure!(old == o, "CONFLICTING_SNAPSHOT");
        }
        eligible_starts.insert(key.0);
    }
    let mut history = BTreeMap::new();
    let mut sources = vec![];
    let frozen_sha = sha(frozen_path)?;
    for dir in replays {
        let report: Value = serde_json::from_slice(&fs::read(dir.join("report.json"))?)?;
        let path = dir.join("predictions.jsonl");
        let bytes = fs::read(&path)?;
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(&bytes));
        ensure!(
            report["artifact_sha256"] == frozen_sha && report["prediction_sha256"] == hash,
            "REPLAY_IDENTITY_OR_HASH"
        );
        let (rows, tail) = parse_snapshot(&bytes)?;
        ensure!(tail == 0, "REPLAY_PARTIAL_TAIL");
        for h in rows {
            let start = h["evidence"]["window_start_ms"]
                .as_i64()
                .context("HISTORICAL_WINDOW")?;
            if let Some(old) = history.insert(start, h.clone()) {
                ensure!(old == h, "CONFLICTING_REPLAY_WINDOW");
            }
        }
        sources.push(json!({"path":path,"sha256":hash}));
    }
    let mut rows = vec![];
    let mut window_rejections = BTreeMap::<String, usize>::new();
    for start in eligible_starts {
        let result = (|| {
            let a = by_key.get(&(start, 120000)).context("MISSING_PHASE120")?;
            let b = by_key.get(&(start, 180000)).context("MISSING_PHASE180")?;
            let h = history
                .get(&start)
                .context("HISTORICAL_WINDOW_UNAVAILABLE")?;
            assemble(h, [a, b], &frozen)
        })();
        match result {
            Ok(mut r) => {
                r["recorder_rejections"] = json!(
                    rejects
                        .iter()
                        .filter(|r| {
                            [120000, 180000].iter().any(|phase| {
                                r["event_id"].as_str()
                                    == Some(&format!("shock-oos:BTCUSDT:{start}:{phase}"))
                            })
                        })
                        .collect::<Vec<_>>()
                );
                rows.push(r);
            }
            Err(e) => *window_rejections.entry(e.to_string()).or_default() += 1,
        };
    }
    use sha2::{Digest, Sha256};
    let hash = |b: &[u8]| format!("{:x}", Sha256::digest(b));
    fs::create_dir_all(output)?;
    trading_infra::storage::atomic_json::write_pretty(&output.join("dataset.json"), &rows)?;
    trading_infra::storage::atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"joint_microstructure_hybrid.v1","rows":rows.len(),"observation_rows":obs.len(),"snapshot_rejections":reasons,"window_rejections":window_rejections,"frozen_joint_sha256":frozen_sha,
      "dataset_sha256":sha(&output.join("dataset.json"))?,"observation_sha256":hash(&obs_bytes),"observation_bytes":obs_bytes.len(),"rejection_sha256":hash(&rejection_bytes),"rejection_bytes":rejection_bytes.len(),"sources":sources,
      "source_tier":"PUBLIC_REPLAY_BASES_WITH_RECORDED_LOCAL_MICROSTRUCTURE","future_oos":false,"actionable":false,
      "limitations":["Base inputs use archive event time, not verified local receive time","Labels match historical replay last-before-boundary contract, not local first-after trade proxy; replay excludes ties","Known recorder failures after observed_at do not exclude snapshots; retained as provenance, unknown/as-of failures excluded","Inspected development dates, not fresh OOS","V6 event checkpoints and rolling labels not mixed into fixed-window population"]}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn future_recorder_failure_does_not_select_population() {
        let o = json!({"observed_at_ms":100});
        assert!(!invalidates_snapshot(
            &json!({"recorded_at_ms":101,"reason":"SETTLEMENT_DEADLINE_MISSED"}),
            &o
        ));
        assert!(invalidates_snapshot(
            &json!({"recorded_at_ms":99,"reason":"AGGTRADE_TRANSPORT_DISCONTINUITY"}),
            &o
        ));
        assert!(invalidates_snapshot(
            &json!({"recorded_at_ms":101,"reason":"UNKNOWN"}),
            &o
        ));
    }
    fn input() -> Value {
        json!({"frozen_features":{"windows":([5000,15000,30000].map(|h|json!({"horizon_ms":h,
        "aggressive_buy_quote":200.,"aggressive_sell_quote":100.,"arrivals":20.,"max_quote":50.,
        "net_pressure_share":1./3.,"displacement_bps":2.,"path_length_bps":4.})))},
        "dynamic_wall":{"bid":null,"ask":null}})
    }
    #[test]
    fn absent_active_wall_is_explicit_and_trade_uses_stable_ratio() {
        let (t, w) = measurements(&input()).unwrap();
        assert_eq!(t.len(), 27);
        assert_eq!(w.len(), 30);
        assert_eq!(w[0], 0.);
        assert_eq!(w[14], 0.);
        assert_eq!(t[8], 0.5);
    }
    #[test]
    fn missing_measurements_are_not_filled_with_zero() {
        let mut v = input();
        v["frozen_features"]["windows"][0]["arrivals"] = Value::Null;
        assert!(measurements(&v).is_err());
        let mut v = input();
        v["dynamic_wall"]["bid"] = json!({"peak_notional_usdt":500.});
        assert!(measurements(&v).is_err());
    }
}
