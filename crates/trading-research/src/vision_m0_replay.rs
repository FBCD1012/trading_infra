//! Pre-T0 replay anchors, explicitly not original live observations.
use crate::raw_joint_model::{load_windows, sha};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use trading_core::path_structure_raw_v2::PathStructureRawObservationV2;
use trading_infra::{
    archive::read_verified_csv_zip,
    storage::{atomic_json, csv::parse_line},
};
pub fn pre_t0_volatility(candles: &[(i64, f64)], start: i64) -> Result<f64> {
    ensure!(start % 600000 == 0, "window clock mismatch");
    let selected = candles
        .iter()
        .filter(|(t, _)| *t >= start - 600000 && *t <= start)
        .collect::<Vec<_>>();
    ensure!(
        selected.len() == 10
            && selected[0].0 == start - 540001
            && selected[9].0 == start - 1
            && selected.windows(2).all(|p| p[1].0 - p[0].0 == 60000)
            && selected.iter().all(|p| p.1.is_finite() && p.1 > 0.),
        "complete closed ten-minute history required"
    );
    let variance = selected
        .windows(2)
        .map(|p| (10000. * (p[1].1 / p[0].1).ln()).powi(2))
        .sum::<f64>();
    Ok((variance.sqrt() * (600000_f64 / 540000.).sqrt()).max(0.01))
}
pub fn build(input: &Path, output: &Path, archives: &[PathBuf]) -> Result<()> {
    ensure!(
        !output.exists() && !archives.is_empty(),
        "immutable output exists or no archives"
    );
    let windows = load_windows(input)?;
    let manifest: Value = atomic_json::read(&input.join("manifest.json"))?;
    let observations = input.join("sources/path_structure_raw_observations_v2.csv");
    ensure!(
        manifest["source_hashes"]["path_structure_raw_observations_v2.csv"]["sha256"].as_str()
            == Some(sha(&observations)?.as_str()),
        "observation hash mismatch"
    );
    let mut strikes = BTreeMap::new();
    for (i, line) in BufReader::new(File::open(&observations)?)
        .lines()
        .enumerate()
    {
        if i == 0 {
            continue;
        }
        let fields = parse_line(&line?);
        ensure!(fields.len() == 2, "invalid observation CSV");
        let o: PathStructureRawObservationV2 = serde_json::from_str(&fields[1])?;
        o.validate()?;
        ensure!(
            strikes.insert(o.event_id, o.strike_price).is_none(),
            "duplicate strike identity"
        );
    }
    let mut candles = BTreeMap::<i64, f64>::new();
    let mut sources = Vec::new();
    for file in archives {
        let (csv, checksum) = read_verified_csv_zip(file)?;
        for line in csv.lines() {
            let f = parse_line(line);
            if f.first().is_some_and(|v| v == "open_time") {
                continue;
            }
            ensure!(f.len() >= 7, "invalid kline width");
            let open: i64 = f[0].parse()?;
            let close_time: i64 = f[6].parse()?;
            let close: f64 = f[4].parse()?;
            ensure!(
                open % 60000 == 0 && close_time == open + 59999 && close.is_finite() && close > 0.,
                "wrong interval/timestamp unit or close"
            );
            if let Some(prior) = candles.insert(close_time, close) {
                ensure!(prior.to_bits() == close.to_bits(), "conflicting candles");
            }
        }
        sources.push(json!({"file":file,"sha256":checksum,"official_checksum_verified":true}));
    }
    let candles = candles.into_iter().collect::<Vec<_>>();
    fs::create_dir_all(output)?;
    let mut out = File::create(output.join("anchors.csv"))?;
    writeln!(
        out,
        "schema_version,sample_time,window_start_time,target_settlement_time,strike_price,remaining_volatility_bps"
    )?;
    let mut count = 0;
    let mut rejected = 0;
    for w in &windows {
        match pre_t0_volatility(&candles, w.m2.window_start_ms) {
            Ok(v) => {
                let start = chrono::DateTime::from_timestamp_millis(w.m2.window_start_ms)
                    .context("invalid start")?
                    .to_rfc3339();
                let end = chrono::DateTime::from_timestamp_millis(w.m2.target_settlement_ms)
                    .context("invalid end")?
                    .to_rfc3339();
                writeln!(
                    out,
                    "vision_m0_anchor_replay.v1,{start},{start},{end},{},{}",
                    strikes.get(&w.event_id).context("missing strike")?,
                    v
                )?;
                count += 1;
            }
            Err(_) => rejected += 1,
        }
    }
    out.sync_all()?;
    atomic_json::write_pretty_durable(
        &output.join("manifest.json"),
        &json!({"status":"COMPLETE","schema_version":"vision_m0_anchor_replay.v1","source_tier":"vision_pre_t0_closed_1m_reconstructed","exact_live_anchor":false,"accepted":count,"missing_closed_history":rejected,"archives":sources,"local_dataset_sha256":sha(&input.join("dataset.jsonl"))?,"anchors_sha256":sha(&output.join("anchors.csv"))?,"formula":"sqrt(sum(log_close_returns_bps^2))*sqrt(600000/540000), floor .01","as_of":"T0; no post-T0 candle","actionable":false}),
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_minutes_only_match_existing_replay_formula() {
        let mut c = (0..10)
            .map(|i| (i * 60000 + 59999, (i as f64 * 0.0001).exp()))
            .collect::<Vec<_>>();
        assert!((pre_t0_volatility(&c, 600000).unwrap() - 10_f64.sqrt()).abs() < 1e-9);
        c.push((659999, 1000.));
        assert!((pre_t0_volatility(&c, 600000).unwrap() - 10_f64.sqrt()).abs() < 1e-9);
        c.remove(4);
        assert!(pre_t0_volatility(&c, 600000).is_err());
    }
}
