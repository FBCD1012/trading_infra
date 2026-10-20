//! Read-only snapshot footprint audit. Not replayed-frame availability or OOS.
use crate::{raw_joint_model::sha, wall_candidate_replay::archive_order_key};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};
use trading_core::market_ingress::{MarketFeedKind, MarketFrameSourceV1};
use trading_infra::{
    market_tape::{visit_archived_market_frames, MarketRawRecordKindV1, RawMarketPayload},
    orderbook::{DepthSnapshot, OrderBook},
    storage::atomic_json,
};

#[derive(Debug, Serialize)]
pub struct SnapshotFootprint {
    pub snapshot_update_id: u64,
    pub mid_price: f64,
    pub bid_levels: usize,
    pub ask_levels: usize,
    pub bid_floor_price: f64,
    pub ask_ceiling_price: f64,
    pub bid_extent_bps: f64,
    pub ask_extent_bps: f64,
    /// Upper bound for BOTH sides at ANY possible midpoint, even after deltas.
    /// A new snapshot certificate is required to expand this interval.
    pub max_joint_radius_bps: f64,
    pub bid_complete: [bool; 3],
    pub ask_complete: [bool; 3],
    pub both_complete: [bool; 3],
}

pub fn snapshot_footprint(snapshot: DepthSnapshot) -> Result<SnapshotFootprint> {
    // Validate before the infra map quantizes prices; the certificate checks
    // original finite, positive, ordered levels and an uncrossed inside market.
    let book = OrderBook::from_snapshot(snapshot.clone());
    let cert = book
        .snapshot_depth_coverage()
        .context("INVALID_SNAPSHOT_CERTIFICATE")?;
    let mid = snapshot.bids[0].price / 2.0 + snapshot.asks[0].price / 2.0;
    ensure!(mid.is_finite() && mid > 0.0, "INVALID_MIDPOINT");
    let bid_complete =
        [20, 100, 200].map(|r| cert.bid_floor_price <= mid * (1.0 - r as f64 / 10000.0));
    let ask_complete =
        [20, 100, 200].map(|r| cert.ask_ceiling_price >= mid * (1.0 + r as f64 / 10000.0));
    let center = cert.bid_floor_price / 2.0 + cert.ask_ceiling_price / 2.0;
    let radius = (cert.ask_ceiling_price / 2.0 - cert.bid_floor_price / 2.0) / center * 10000.0;
    ensure!(
        radius.is_finite() && radius > 0.0,
        "INVALID_COVERAGE_RADIUS"
    );
    Ok(SnapshotFootprint {
        snapshot_update_id: cert.snapshot_update_id,
        mid_price: mid,
        bid_levels: snapshot.bids.len(),
        ask_levels: snapshot.asks.len(),
        bid_floor_price: cert.bid_floor_price,
        ask_ceiling_price: cert.ask_ceiling_price,
        bid_extent_bps: (mid - cert.bid_floor_price) / mid * 10000.0,
        ask_extent_bps: (cert.ask_ceiling_price - mid) / mid * 10000.0,
        max_joint_radius_bps: radius,
        bid_complete,
        ask_complete,
        both_complete: std::array::from_fn(|i| bid_complete[i] && ask_complete[i]),
    })
}

fn distribution(mut values: Vec<f64>) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_by(f64::total_cmp);
    let q = |p: f64| values[((values.len() - 1) as f64 * p).floor() as usize];
    json!({"n":values.len(),"min":values[0],"p50":q(0.5),"p95":q(0.95),"max":values[values.len()-1],"method":"lower_order_statistic"})
}

/// Freeze a bounded list of immutable closed segments. Source data, active
/// files, checkpoints and runtime processes are never modified or opened.
pub fn audit_closed_snapshots(closed: &Path, output: &Path, max_segments: usize) -> Result<()> {
    ensure!(
        (1..=256).contains(&max_segments),
        "SEGMENT_LIMIT_MUST_BE_1_TO_256"
    );
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let mut candidates = Vec::new();
    for entry in fs::read_dir(closed)? {
        let path = entry?.path();
        let Some(stem) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".manifest.json"))
            .filter(|n| n.starts_with("segment-"))
        else {
            continue;
        };
        let gzip = path.with_file_name(format!("{stem}.market-tape-v1.gz"));
        candidates.push((archive_order_key(&gzip)?, gzip, path));
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    ensure!(!candidates.is_empty(), "NO_CLOSED_DEPTH_SEGMENTS");
    let selected_from_segments = candidates.len();
    let selected = candidates.split_off(candidates.len().saturating_sub(max_segments));
    let mut sources = Vec::new();
    for (key, gzip, path) in selected {
        let manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(
            manifest["schema_version"] == "market_tape_segment_manifest.v1"
                && manifest["feed"] == "depth"
                && manifest["symbol"] == "BTCUSDT",
            "MANIFEST_IDENTITY"
        );
        ensure!(
            manifest["last_sequence"].as_u64() == Some(key.0),
            "MANIFEST_ENDPOINT"
        );
        ensure!(gzip.is_file(), "MISSING_CLOSED_GZIP");
        sources.push((key, gzip, path.clone(), sha(&path)?, manifest));
    }
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("protocol.json"),
        &json!({
            "schema_version":"range_depth_snapshot_audit.v1", "state":"RUNNING",
            "started_at":chrono::Utc::now(),"binary_sha256":sha(&std::env::current_exe()?)?,
            "max_segments":max_segments,"selected_from_segments":selected_from_segments,
            "grain":"REST state-recovery snapshot receipts in selected closed segments",
            "bands_bps":[20,100,200],"reference_price":"best_bid_ask_midpoint",
            "not_evaluated":["continuous live coverage rate","historical archive numeric parity","model performance"],
            "sources":sources.iter().map(|(_,g,p,s,m)|json!({"path":g,"manifest_path":p,"manifest_sha256":s,"manifest":m})).collect::<Vec<_>>()
        }),
    )?;
    let mut rows = BufWriter::new(
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(output.join("snapshots.jsonl"))?,
    );
    let mut valid = Vec::new();
    let mut snapshot_receipts = 0u64;
    let mut invalid_snapshots = 0u64;
    let mut records = 0u64;
    let mut previous = None;
    let mut data_sequence_gaps = 0u64;
    let mut first_received = None;
    let mut last_received = None;
    let mut verified_sources = Vec::new();
    for (key, gzip, path, hash, manifest) in &sources {
        ensure!(sha(path)? == *hash, "MANIFEST_CHANGED");
        let count = visit_archived_market_frames(gzip, MarketFeedKind::Depth, "BTCUSDT", |f| {
            if let Some(id) = &f.identity {
                if let Some(prev) = previous {
                    ensure!(id.ingress_sequence > prev, "ARCHIVE_SEQUENCE_OVERLAP");
                    if id.ingress_sequence != prev + 1 {
                        data_sequence_gaps += 1;
                    }
                }
                previous = Some(id.ingress_sequence);
                let received = id.received_at.timestamp_millis();
                first_received = Some(first_received.map_or(received, |v: i64| v.min(received)));
                last_received = Some(last_received.map_or(received, |v: i64| v.max(received)));
            }
            if f.kind != MarketRawRecordKindV1::Data
                || f.source != Some(MarketFrameSourceV1::RestStateRecovery)
            {
                return Ok(());
            }
            let id = f.identity.context("SNAPSHOT_IDENTITY_MISSING")?;
            ensure!(
                id.feed == f.feed
                    && id.symbol == f.symbol
                    && id.connection_generation == f.connection_generation,
                "SNAPSHOT_IDENTITY_MISMATCH"
            );
            snapshot_receipts += 1;
            let footprint = (|| -> Result<SnapshotFootprint> {
                let bytes = match f.payload {
                    RawMarketPayload::Text(b) | RawMarketPayload::Binary(b) => b,
                    RawMarketPayload::None => anyhow::bail!("SNAPSHOT_PAYLOAD_MISSING"),
                };
                snapshot_footprint(serde_json::from_slice(&bytes)?)
            })();
            let row = match footprint {
                Ok(value) => {
                    let row = json!({"identity":id,"payload_sha256":f.payload_sha256,"footprint":value,"rejection":null});
                    valid.push(value);
                    row
                }
                Err(error) => {
                    invalid_snapshots += 1;
                    json!({"identity":id,"payload_sha256":f.payload_sha256,"footprint":null,"rejection":format!("{error:#}")})
                }
            };
            serde_json::to_writer(&mut rows, &row)?;
            rows.write_all(b"\n")?;
            Ok(())
        })?;
        ensure!(
            previous.is_none_or(|seq| seq == key.0),
            "ARCHIVE_ENDPOINT_MISMATCH"
        );
        previous = Some(key.0);
        ensure!(sha(path)? == *hash, "MANIFEST_CHANGED");
        records += count;
        verified_sources.push(json!({"path":gzip,"records":count,"manifest_sha256":hash,"closed_at":manifest["closed_at"]}));
        tracing::info!(event_code="research.range_depth.segment_verified", records=count, path=%gzip.display());
    }
    rows.flush()?;
    rows.get_ref().sync_all()?;
    let bands: Vec<_> = [20,100,200].iter().enumerate().map(|(i,r)| json!({
        "radius_bps":r,"valid_snapshot_denominator":valid.len(),
        "bid_complete":valid.iter().filter(|f| f.bid_complete[i]).count(),
        "ask_complete":valid.iter().filter(|f| f.ask_complete[i]).count(),
        "both_complete":valid.iter().filter(|f| f.both_complete[i]).count(),
        "certificate_too_narrow_for_any_midpoint":valid.iter().filter(|f| f.bid_floor_price/(1.0-*r as f64/10000.0)>f.ask_ceiling_price/(1.0+*r as f64/10000.0)).count()
    })).collect();
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":"range_depth_snapshot_audit.v1","state":"COMPLETE","finished_at":chrono::Utc::now(),
            "protocol_sha256":sha(&output.join("protocol.json"))?,"snapshot_rows_sha256":sha(&output.join("snapshots.jsonl"))?,
            "verified_records":records,"snapshot_receipts":snapshot_receipts,"valid_snapshots":valid.len(),"invalid_snapshots":invalid_snapshots,
            "first_data_received_ms":first_received,"last_data_received_ms":last_received,"data_sequence_gap_count":data_sequence_gaps,
            "bands":bands,"bid_extent_bps":distribution(valid.iter().map(|f|f.bid_extent_bps).collect()),
            "ask_extent_bps":distribution(valid.iter().map(|f|f.ask_extent_bps).collect()),
            "max_joint_radius_bps":distribution(valid.iter().map(|f|f.max_joint_radius_bps).collect()),
            "verified_sources":verified_sources,
        "limitations":["Snapshot receipts are not independent windows or time-weighted live-frame coverage.","Archived normalized REST snapshot payloads omit exchange timestamps; this audit makes no live-availability claim.","No comparison against Binance historical bookDepth rows was performed.","No model replacement, runtime restart, REST query or checkpoint mutation."]
        }),
    )?;
    Ok(())
}
