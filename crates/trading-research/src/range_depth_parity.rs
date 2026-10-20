//! Diagnostic receipt-as-of comparison, NOT an exchange-time equality proof.
//! Uses the existing closed Tape reader and continuous reconstruction engine.
use crate::{
    historical_dynamic_enhancement::{parse_depth_audited, DepthPoint},
    raw_joint_model::sha,
    wall_candidate_replay::{archive_order_key, DepthCandidateReplay, ReplayedRangeEvidence},
};
use anyhow::{ensure, Context, Result};
use chrono::{NaiveDate, NaiveDateTime};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufWriter, Write},
    path::Path,
};
use trading_core::market_ingress::MarketFeedKind;
use trading_infra::{
    archive::read_verified_csv_zip,
    market_tape::visit_archived_market_frames,
    storage::{atomic_json, csv::parse_line},
};

pub const PROTOCOL: &str = "range_depth_receipt_comparison.v1";
const KEYS: [i64; 6] = [-20, -100, -200, 20, 100, 200];

#[derive(Debug, Serialize)]
pub struct ReferencePoint {
    pub notional: DepthPoint,
    pub bid_quantity: [f64; 3],
    pub ask_quantity: [f64; 3],
}

pub fn parse_reference(csv: &str) -> Result<(Vec<ReferencePoint>, Vec<i64>)> {
    let (points, bad) = parse_depth_audited(csv)?;
    let mut bad: BTreeSet<_> = bad.into_iter().collect();
    let mut quantities: BTreeMap<i64, BTreeMap<i64, f64>> = BTreeMap::new();
    for line in csv.lines().skip(1).filter(|l| !l.is_empty()) {
        let f = parse_line(line);
        let t = NaiveDateTime::parse_from_str(&f[0], "%Y-%m-%d %H:%M:%S")?
            .and_utc()
            .timestamp_millis();
        let (Ok(band), Ok(q)) = (f[1].parse::<f64>(), f[2].parse::<f64>()) else {
            bad.insert(t);
            continue;
        };
        let key = (band * 100.).round() as i64;
        if KEYS.contains(&key) {
            if (band * 100. - key as f64).abs() > 1e-9 || !q.is_finite() || q < 0. {
                bad.insert(t);
                continue;
            }
            if quantities
                .entry(t)
                .or_default()
                .insert(key, q)
                .is_some_and(|old| old.to_bits() != q.to_bits())
            {
                bad.insert(t);
            }
        }
    }
    let mut output = Vec::new();
    for p in points {
        let q = quantities.get(&p.time_ms);
        if bad.contains(&p.time_ms) || !q.is_some_and(|q| KEYS.iter().all(|k| q.contains_key(k))) {
            bad.insert(p.time_ms);
            continue;
        }
        let q = q.unwrap();
        let bid = [-20, -100, -200].map(|k| q[&k]);
        let ask = [20, 100, 200].map(|k| q[&k]);
        if !bid.windows(2).chain(ask.windows(2)).all(|p| p[0] <= p[1]) {
            bad.insert(p.time_ms);
            continue;
        }
        output.push(ReferencePoint {
            notional: p,
            bid_quantity: bid,
            ask_quantity: ask,
        });
    }
    Ok((output, bad.into_iter().collect()))
}

#[derive(Debug, Serialize)]
pub struct BandComparison {
    pub radius_bps: u16,
    pub both_certified: bool,
    pub bid_notional_relative_error: Option<f64>,
    pub ask_notional_relative_error: Option<f64>,
    pub bid_quantity_relative_error: Option<f64>,
    pub ask_quantity_relative_error: Option<f64>,
    pub imbalance_error: Option<f64>,
}
pub fn compare_point(
    local: &ReplayedRangeEvidence,
    reference: &ReferencePoint,
) -> Result<Vec<BandComparison>> {
    ensure!(
        local.cutoff_ms == reference.notional.time_ms,
        "COMPARISON_CUTOFF_MISMATCH"
    );
    let relative = |a: f64, b: f64| (b > 0.).then(|| (a - b) / b);
    local
        .depth
        .bands
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let total = b.bid.notional_usdt + b.ask.notional_usdt;
            let rt = reference.notional.bid[i] + reference.notional.ask[i];
            ensure!(
                total.is_finite() && total >= 0. && rt.is_finite() && rt > 0.,
                "COMPARISON_INVALID_BAND"
            );
            Ok(BandComparison {
                radius_bps: b.radius_bps,
                both_certified: b.bid.coverage_complete && b.ask.coverage_complete,
                bid_notional_relative_error: relative(
                    b.bid.notional_usdt,
                    reference.notional.bid[i],
                ),
                ask_notional_relative_error: relative(
                    b.ask.notional_usdt,
                    reference.notional.ask[i],
                ),
                bid_quantity_relative_error: relative(b.bid.quantity, reference.bid_quantity[i]),
                ask_quantity_relative_error: relative(b.ask.quantity, reference.ask_quantity[i]),
                imbalance_error: (total > 0.).then(|| {
                    (b.bid.notional_usdt - b.ask.notional_usdt) / total
                        - (reference.notional.bid[i] - reference.notional.ask[i]) / rt
                }),
            })
        })
        .collect()
}
fn distribution(mut values: Vec<f64>) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_by(f64::total_cmp);
    let at = |p: f64| values[((values.len() - 1) as f64 * p).floor() as usize];
    json!({"n":values.len(),"min":values[0],"p50":at(0.5),"p95":at(0.95),"max":values[values.len()-1],"method":"lower_order_statistic"})
}

/// `end` is exclusive. Never opens active files, writes a checkpoint, or fetches.
pub fn audit(
    closed: &Path,
    reference_dir: &Path,
    output: &Path,
    start: NaiveDate,
    end: NaiveDate,
    max_segments: usize,
) -> Result<()> {
    ensure!(
        start < end && (end - start).num_days() <= 7,
        "COMPARISON_DATE_RANGE_1_TO_7_DAYS"
    );
    ensure!(
        (1..=256).contains(&max_segments),
        "COMPARISON_SEGMENT_BOUND"
    );
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let mut sources = Vec::new();
    for entry in fs::read_dir(closed)? {
        let path = entry?.path();
        let Some(stem) = path
            .file_name()
            .and_then(|x| x.to_str())
            .and_then(|x| x.strip_suffix(".manifest.json"))
            .filter(|x| x.starts_with("segment-"))
        else {
            continue;
        };
        let gzip = path.with_file_name(format!("{stem}.market-tape-v1.gz"));
        sources.push((archive_order_key(&gzip)?, gzip, path));
    }
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    ensure!(!sources.is_empty(), "NO_CLOSED_DEPTH_SEGMENTS");
    ensure!(
        sources.windows(2).all(|p| p[0].0 .1 <= p[1].0 .1),
        "ARCHIVE_CLOSE_CLOCK_ORDER"
    );
    let from = sources
        .partition_point(|s| s.0 .1 < format!("{}T000000.000Z", start.format("%Y%m%d")))
        .saturating_sub(1);
    let to =
        (sources.partition_point(|s| s.0 .1 < format!("{}T000000.000Z", end.format("%Y%m%d"))) + 1)
            .min(sources.len());
    ensure!(
        from < to && to - from <= max_segments,
        "SELECTED_SEGMENT_BOUND"
    );
    let sources = &sources[from..to];
    let mut provenance = Vec::new();
    for (key, gzip, manifest_path) in sources {
        let manifest: Value = serde_json::from_slice(&fs::read(manifest_path)?)?;
        ensure!(
            manifest["schema_version"] == "market_tape_segment_manifest.v1"
                && manifest["feed"] == "depth"
                && manifest["symbol"] == "BTCUSDT"
                && manifest["last_sequence"].as_u64() == Some(key.0),
            "MANIFEST_IDENTITY"
        );
        ensure!(gzip.is_file(), "CLOSED_SEGMENT_MISSING");
        provenance.push(json!({"path":gzip,"manifest_path":manifest_path,"manifest_sha256":sha(manifest_path)?,"manifest":manifest}));
    }
    let mut points = Vec::new();
    let mut bad_times = Vec::new();
    let mut reference_sources = Vec::new();
    let mut day = start;
    while day < end {
        let path = reference_dir.join(format!("BTCUSDT-bookDepth-{day}.zip"));
        let (csv, checksum) = read_verified_csv_zip(&path)?;
        let (mut p, mut bad) = parse_reference(&csv)?;
        ensure!(
            p.iter().all(
                |p| chrono::DateTime::from_timestamp_millis(p.notional.time_ms)
                    .is_some_and(|t| t.date_naive() == day)
            ) && bad
                .iter()
                .all(|t| chrono::DateTime::from_timestamp_millis(*t)
                    .is_some_and(|t| t.date_naive() == day)),
            "REFERENCE_DATE_IDENTITY"
        );
        reference_sources.push(json!({"path":path,"sha256":checksum,"date_utc":day,"valid_points":p.len(),"rejected_points":bad.len()}));
        points.append(&mut p);
        bad_times.append(&mut bad);
        day = day.succ_opt().context("DATE_OVERFLOW")?;
    }
    ensure!(
        !points.is_empty()
            && points
                .windows(2)
                .all(|p| p[0].notional.time_ms < p[1].notional.time_ms),
        "REFERENCE_ORDER"
    );
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("protocol.json"),
        &json!({
            "schema_version":PROTOCOL,"state":"RUNNING","start_utc":start,"end_utc_exclusive":end,"created_at":chrono::Utc::now(),
            "binary_sha256":sha(&std::env::current_exe()?)?,"sources":provenance,"references":reference_sources,
            "selection":"closed segments intersecting date range plus one preceding warmup and one terminal segment; never active tape",
        "alignment":"last receipt AND tape metadata at or before exact archive timestamp; max exchange-event age 2000ms; no best-fit shift",
        "error_definition":"signed (local-reference)/reference; null if reference is zero. Imbalance error is null for an empty local band, never zero-filled.",
            "bands_bps":[20,100,200],"market":"Binance USD-M BTCUSDT perpetual","reference":"BBO midpoint",
            "model_promotion":false,"future_oos":false
        }),
    )?;
    let mut replay =
        DepthCandidateReplay::for_range_cuts(points.iter().map(|p| p.notional.time_ms).collect())?;
    let mut record_count = 0u64;
    for (i, (key, gzip, manifest_path)) in sources.iter().enumerate() {
        let expected = provenance[i]["manifest_sha256"].as_str().unwrap();
        ensure!(sha(manifest_path)? == expected, "MANIFEST_CHANGED");
        let n = visit_archived_market_frames(gzip, MarketFeedKind::Depth, "BTCUSDT", |f| {
            replay.accept(f)
        })?;
        replay.close_archive(key.0)?;
        ensure!(sha(manifest_path)? == expected, "MANIFEST_CHANGED");
        record_count += n;
        provenance[i]["verified_records"] = json!(n);
        tracing::info!(
            event_code = "research.range_depth.archive_replayed",
            module = "compare-range-depth",
            partitions = i + 1,
            total_partitions = sources.len(),
            records = record_count,
            "Range-depth comparison replay"
        );
    }
    let mut rows = BufWriter::new(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output.join("comparisons.jsonl"))?,
    );
    let phases: BTreeMap<_, _> = replay
        .range_phases
        .iter()
        .map(|p| (p.cutoff_ms, p))
        .collect();
    let mut rejected = BTreeMap::<String, usize>::new();
    let mut daily = BTreeMap::<String, [usize; 3]>::new();
    let mut values = BTreeMap::<String, Vec<f64>>::new();
    let mut certified = [0usize; 3];
    let mut matched = 0usize;
    for p in &points {
        let t = p.notional.time_ms;
        let date = chrono::DateTime::from_timestamp_millis(t)
            .unwrap()
            .format("%Y-%m-%d")
            .to_string();
        let counts = daily.entry(date).or_default();
        counts[0] += 1;
        let phase = phases.get(&t);
        let evidence = phase.and_then(|r| r.evidence.as_ref());
        let comparison = evidence.map(|e| compare_point(e, p)).transpose()?;
        let rejection = if evidence.is_some() {
            None
        } else {
            Some(
                phase
                    .and_then(|r| r.rejection.as_deref())
                    .unwrap_or("TAPE_ENDED_BEFORE_CUTOFF"),
            )
        };
        if let Some(reason) = rejection {
            *rejected.entry(reason.into()).or_default() += 1;
        }
        if let (Some(e), Some(c)) = (evidence, &comparison) {
            matched += 1;
            counts[1] += 1;
            if c.iter().all(|b| b.both_certified) {
                counts[2] += 1;
            }
            values
                .entry("event_to_cutoff_ms".into())
                .or_default()
                .push((t - e.depth.exchange_event_at_ms) as f64);
            values
                .entry("bid_observed_extent_bps".into())
                .or_default()
                .push(e.bid_observed_extent_bps);
            values
                .entry("ask_observed_extent_bps".into())
                .or_default()
                .push(e.ask_observed_extent_bps);
            for (i, b) in c.iter().enumerate() {
                certified[i] += usize::from(b.both_certified);
                for (name, v) in [
                    ("bid_notional_relative_error", b.bid_notional_relative_error),
                    ("ask_notional_relative_error", b.ask_notional_relative_error),
                    ("bid_quantity_relative_error", b.bid_quantity_relative_error),
                    ("ask_quantity_relative_error", b.ask_quantity_relative_error),
                    ("imbalance_error", b.imbalance_error),
                ] {
                    if let Some(v) = v {
                        ensure!(v.is_finite(), "COMPARISON_NONFINITE");
                        values
                            .entry(format!("{}_{}", b.radius_bps, name))
                            .or_default()
                            .push(v);
                    }
                }
            }
        }
        serde_json::to_writer(
            &mut rows,
            &json!({"reference":p,"local":evidence,"comparison":comparison,"rejection":rejection}),
        )?;
        rows.write_all(b"\n")?;
    }
    rows.flush()?;
    rows.get_ref().sync_all()?;
    atomic_json::write_pretty_durable_new(
        &output.join("recovery_diagnostics.json"),
        &replay.diagnostics,
    )?;
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &provenance)?;
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":PROTOCOL,"status":"COMPLETE_DIAGNOSTIC_ONLY","future_oos":false,"model_promotion":false,"source_parity_accepted":false,
            "partitions":sources.len(),"verified_records":record_count,"reference_valid_points":points.len(),"reference_rejected_times":bad_times,
            "matched_receipt_points":matched,"unmatched_receipt_points":points.len()-matched,"rejections":rejected,"both_certified_by_band":certified,
            "daily_columns":["reference_points","matched_points","all_bands_certified"],"daily_utc":daily,
            "distributions":values.into_iter().map(|(k,v)|(k,distribution(v))).collect::<BTreeMap<_,_>>(),"replay_counters":replay.counters,
            "limitations":["Numerical agreement cannot certify unseen unchanged levels.","Archive timestamps have second precision; snapshot sampling and reference-price semantics are not proven identical.","Receipt-as-of differs from exact exchange-time alignment; differences include time skew, definition and incomplete coverage.","Tape metadata is stamped before sync; actual consumer availability is not reconstructed.","Range capacity is not same-wall absorption/cancellation/refill lifecycle."],
            "comparisons_sha256":sha(&output.join("comparisons.jsonl"))?,"sources_sha256":sha(&output.join("sources.json"))?,"protocol_sha256":sha(&output.join("protocol.json"))?
            ,"recovery_diagnostics_sha256":sha(&output.join("recovery_diagnostics.json"))?
        }),
    )?;
    Ok(())
}
