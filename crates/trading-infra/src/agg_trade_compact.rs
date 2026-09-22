use crate::liquidity_wall_storage::AggTradeEvidenceRowV1;
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub const AGG_TRADE_COMPACT_SCHEMA_V1: &str = "agg_trade_compact_second.v1";
pub const AGG_TRADE_EVIDENCE_HEADER_V1: &str = "schema_version,aggregate_trade_id,first_trade_id,last_trade_id,symbol,price,quantity,trade_time_ms,is_buyer_maker,exchange_event_time_ms,local_received_at_ms";

fn optional_u64(value: &str) -> Result<Option<u64>> {
    if value.is_empty() {
        Ok(None)
    } else {
        Ok(Some(value.parse()?))
    }
}

pub fn parse_agg_trade_evidence_csv_line(line: &str) -> Result<AggTradeEvidenceRowV1> {
    let fields = line.split(',').collect::<Vec<_>>();
    ensure!(fields.len() == 11, "invalid aggTrade evidence field count");
    ensure!(
        fields[0] == "agg_trade_evidence.v1",
        "unsupported aggTrade evidence schema"
    );
    Ok(AggTradeEvidenceRowV1 {
        schema_version: fields[0].into(),
        aggregate_trade_id: optional_u64(fields[1])?,
        first_trade_id: optional_u64(fields[2])?,
        last_trade_id: optional_u64(fields[3])?,
        symbol: fields[4].into(),
        price: fields[5].parse()?,
        quantity: fields[6].parse()?,
        trade_time_ms: fields[7].parse()?,
        is_buyer_maker: fields[8].parse()?,
        exchange_event_time_ms: fields[9].parse()?,
        local_received_at_ms: fields[10].parse()?,
    })
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AggTradeCompactSecondV1 {
    pub schema_version: String,
    pub symbol: String,
    pub bucket_start_ms: i64,
    pub bucket_end_ms: i64,
    pub first_exchange_event_time_ms: i64,
    pub last_exchange_event_time_ms: i64,
    pub last_received_time_ms: i64,
    pub first_aggregate_trade_id: Option<u64>,
    pub last_aggregate_trade_id: Option<u64>,
    pub aggregate_trade_id_continuous: bool,
    pub trade_count: u64,
    pub aggressive_buy_qty: f64,
    pub aggressive_sell_qty: f64,
    pub aggressive_buy_quote: f64,
    pub aggressive_sell_quote: f64,
    pub open_price: f64,
    pub high_price: f64,
    pub low_price: f64,
    pub close_price: f64,
    pub path_length_bps: f64,
    pub maximum_feed_latency_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AggTradeCompactHourManifestV1 {
    pub schema_version: String,
    pub record_schema_version: String,
    pub framing: String,
    pub compression: String,
    pub symbol: String,
    pub hour_start_ms: i64,
    pub hour_end_ms: i64,
    pub row_count: u64,
    pub first_bucket_start_ms: i64,
    pub last_bucket_start_ms: i64,
    pub first_aggregate_trade_id: Option<u64>,
    pub last_aggregate_trade_id: Option<u64>,
    pub aggregate_trade_id_continuous: bool,
    pub logical_sha256: String,
    pub gzip_sha256: String,
    pub created_at_ms: i64,
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn hour_partition_paths(
    root: &Path,
    symbol: &str,
    hour_start_ms: i64,
) -> Result<(PathBuf, PathBuf)> {
    ensure!(
        hour_start_ms.rem_euclid(3_600_000) == 0,
        "hour is not aligned"
    );
    let time = Utc
        .timestamp_millis_opt(hour_start_ms)
        .single()
        .context("invalid compact aggTrade hour")?;
    let directory = root
        .join(symbol)
        .join(format!("{:04}", time.year()))
        .join(format!("{:02}", time.month()))
        .join(format!("{:02}", time.day()));
    let hour = format!("{:02}", time.hour());
    Ok((
        directory.join(format!("{hour}.jsonl.gz")),
        directory.join(format!("{hour}.manifest.json")),
    ))
}

pub fn write_hour_partition(
    root: &Path,
    symbol: &str,
    hour_start_ms: i64,
    rows: &[AggTradeCompactSecondV1],
) -> Result<AggTradeCompactHourManifestV1> {
    ensure!(!rows.is_empty(), "empty compact aggTrade hour");
    ensure!(!symbol.trim().is_empty(), "empty compact aggTrade symbol");
    let hour_end_ms = hour_start_ms.saturating_add(3_600_000);
    for (index, row) in rows.iter().enumerate() {
        ensure!(
            row.schema_version == AGG_TRADE_COMPACT_SCHEMA_V1,
            "compact aggTrade schema mismatch"
        );
        ensure!(row.symbol == symbol, "compact aggTrade symbol mismatch");
        ensure!(
            row.bucket_start_ms >= hour_start_ms && row.bucket_end_ms <= hour_end_ms,
            "compact aggTrade row outside hour"
        );
        if index > 0 {
            ensure!(
                rows[index - 1].bucket_start_ms < row.bucket_start_ms,
                "compact aggTrade rows not ordered"
            );
        }
    }
    let mut logical = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut logical, row)?;
        logical.push(b'\n');
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&logical)?;
    let gzip = encoder.finish()?;
    let (data_path, manifest_path) = hour_partition_paths(root, symbol, hour_start_ms)?;
    ensure!(
        !data_path.exists() && !manifest_path.exists(),
        "immutable compact aggTrade partition exists"
    );
    let parent = data_path
        .parent()
        .context("compact aggTrade partition has no parent")?;
    fs::create_dir_all(parent)?;
    let nonce = Utc::now().timestamp_nanos_opt().unwrap_or_default();
    let data_temp = parent.join(format!(".agg-{nonce}.jsonl.gz.tmp"));
    let manifest_temp = parent.join(format!(".agg-{nonce}.manifest.tmp"));
    fs::write(&data_temp, &gzip)?;
    File::open(&data_temp)?.sync_all()?;
    let manifest = AggTradeCompactHourManifestV1 {
        schema_version: "agg_trade_compact_hour_manifest.v1".into(),
        record_schema_version: AGG_TRADE_COMPACT_SCHEMA_V1.into(),
        framing: "jsonl".into(),
        compression: "gzip".into(),
        symbol: symbol.into(),
        hour_start_ms,
        hour_end_ms,
        row_count: rows.len() as u64,
        first_bucket_start_ms: rows.first().expect("rows").bucket_start_ms,
        last_bucket_start_ms: rows.last().expect("rows").bucket_start_ms,
        first_aggregate_trade_id: rows.first().and_then(|row| row.first_aggregate_trade_id),
        last_aggregate_trade_id: rows.last().and_then(|row| row.last_aggregate_trade_id),
        aggregate_trade_id_continuous: rows.iter().all(|row| row.aggregate_trade_id_continuous)
            && rows.windows(2).all(|pair| {
                pair[0]
                    .last_aggregate_trade_id
                    .zip(pair[1].first_aggregate_trade_id)
                    .is_some_and(|(left, right)| left.checked_add(1) == Some(right))
            }),
        logical_sha256: sha256(&logical),
        gzip_sha256: sha256(&gzip),
        created_at_ms: Utc::now().timestamp_millis(),
    };
    fs::write(&manifest_temp, serde_json::to_vec_pretty(&manifest)?)?;
    File::open(&manifest_temp)?.sync_all()?;
    fs::rename(&data_temp, &data_path)?;
    fs::rename(&manifest_temp, &manifest_path)?;
    File::open(parent)?.sync_all()?;
    load_and_verify_hour_partition(root, symbol, hour_start_ms)?;
    Ok(manifest)
}

pub fn load_and_verify_hour_partition(
    root: &Path,
    symbol: &str,
    hour_start_ms: i64,
) -> Result<(AggTradeCompactHourManifestV1, Vec<AggTradeCompactSecondV1>)> {
    let (data_path, manifest_path) = hour_partition_paths(root, symbol, hour_start_ms)?;
    let manifest: AggTradeCompactHourManifestV1 =
        serde_json::from_slice(&fs::read(&manifest_path)?)?;
    ensure!(
        manifest.schema_version == "agg_trade_compact_hour_manifest.v1",
        "unsupported compact aggTrade manifest"
    );
    ensure!(
        manifest.record_schema_version == AGG_TRADE_COMPACT_SCHEMA_V1,
        "unsupported compact aggTrade records"
    );
    ensure!(
        manifest.symbol == symbol && manifest.hour_start_ms == hour_start_ms,
        "compact aggTrade manifest identity mismatch"
    );
    let gzip = fs::read(&data_path)?;
    ensure!(
        sha256(&gzip) == manifest.gzip_sha256,
        "compact aggTrade gzip hash mismatch"
    );
    let mut decoder = GzDecoder::new(gzip.as_slice());
    let mut logical = Vec::new();
    decoder.read_to_end(&mut logical)?;
    ensure!(
        sha256(&logical) == manifest.logical_sha256,
        "compact aggTrade logical hash mismatch"
    );
    let rows = logical
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice)
        .collect::<std::result::Result<Vec<AggTradeCompactSecondV1>, _>>()?;
    ensure!(
        rows.len() as u64 == manifest.row_count,
        "compact aggTrade row count mismatch"
    );
    ensure!(
        rows.first()
            .is_some_and(|row| row.bucket_start_ms == manifest.first_bucket_start_ms),
        "compact aggTrade first row mismatch"
    );
    ensure!(
        rows.last()
            .is_some_and(|row| row.bucket_start_ms == manifest.last_bucket_start_ms),
        "compact aggTrade last row mismatch"
    );
    Ok((manifest, rows))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct AggTradeCompactRangeV1 {
    pub rows: Vec<AggTradeCompactSecondV1>,
    pub manifests: Vec<AggTradeCompactHourManifestV1>,
    pub aggregate_trade_id_continuous: bool,
}

pub fn load_compact_range(
    root: &Path,
    symbol: &str,
    start_ms: i64,
    end_ms: i64,
) -> Result<AggTradeCompactRangeV1> {
    ensure!(start_ms < end_ms, "invalid compact aggTrade range");
    let hour_ms = 3_600_000_i64;
    let mut hour = start_ms.div_euclid(hour_ms) * hour_ms;
    let last_hour = end_ms.saturating_sub(1).div_euclid(hour_ms) * hour_ms;
    let mut manifests = Vec::new();
    let mut rows = Vec::new();
    loop {
        let (manifest, hour_rows) = load_and_verify_hour_partition(root, symbol, hour)?;
        rows.extend(
            hour_rows
                .into_iter()
                .filter(|row| row.bucket_end_ms > start_ms && row.bucket_start_ms < end_ms),
        );
        manifests.push(manifest);
        if hour == last_hour {
            break;
        }
        hour = hour
            .checked_add(hour_ms)
            .context("compact aggTrade range overflow")?;
    }
    let aggregate_trade_id_continuous = manifests
        .iter()
        .all(|manifest| manifest.aggregate_trade_id_continuous)
        && manifests.windows(2).all(|pair| {
            pair[0]
                .last_aggregate_trade_id
                .zip(pair[1].first_aggregate_trade_id)
                .is_some_and(|(left, right)| left.checked_add(1) == Some(right))
        });
    Ok(AggTradeCompactRangeV1 {
        rows,
        manifests,
        aggregate_trade_id_continuous,
    })
}

#[derive(Debug)]
pub struct AggTradeSecondAccumulator {
    symbol: String,
    bucket_start_ms: i64,
    rows: Vec<AggTradeEvidenceRowV1>,
}

impl AggTradeSecondAccumulator {
    pub fn new(symbol: impl Into<String>, bucket_start_ms: i64) -> Result<Self> {
        let symbol = symbol.into();
        ensure!(
            !symbol.trim().is_empty(),
            "aggTrade compact symbol is empty"
        );
        ensure!(
            bucket_start_ms.rem_euclid(1_000) == 0,
            "aggTrade compact bucket is not second aligned"
        );
        Ok(Self {
            symbol,
            bucket_start_ms,
            rows: Vec::new(),
        })
    }

    pub fn observe(&mut self, row: &AggTradeEvidenceRowV1) -> Result<()> {
        ensure!(
            row.schema_version == "agg_trade_evidence.v1",
            "aggTrade schema mismatch"
        );
        ensure!(row.symbol == self.symbol, "aggTrade symbol mismatch");
        ensure!(
            row.price.is_finite() && row.price > 0.0,
            "invalid aggTrade price"
        );
        ensure!(
            row.quantity.is_finite() && row.quantity > 0.0,
            "invalid aggTrade quantity"
        );
        ensure!(
            row.exchange_event_time_ms >= self.bucket_start_ms
                && row.exchange_event_time_ms < self.bucket_start_ms + 1_000,
            "aggTrade outside compact bucket"
        );
        ensure!(
            self.rows.last().is_none_or(|last| {
                (row.exchange_event_time_ms, row.aggregate_trade_id)
                    >= (last.exchange_event_time_ms, last.aggregate_trade_id)
            }),
            "aggTrade compact input moved backwards"
        );
        self.rows.push(row.clone());
        Ok(())
    }

    pub fn finish(self) -> Result<AggTradeCompactSecondV1> {
        ensure!(!self.rows.is_empty(), "empty aggTrade compact bucket");
        let first = self.rows.first().expect("non-empty");
        let last = self.rows.last().expect("non-empty");
        let mut aggressive_buy_qty = 0.0;
        let mut aggressive_sell_qty = 0.0;
        let mut aggressive_buy_quote = 0.0;
        let mut aggressive_sell_quote = 0.0;
        let mut high_price = first.price;
        let mut low_price = first.price;
        let mut path_length_bps = 0.0;
        let mut previous_price = None::<f64>;
        let aggregate_trade_id_continuous =
            self.rows.iter().all(|row| row.aggregate_trade_id.is_some())
                && self.rows.windows(2).all(|pair| {
                    pair[0]
                        .aggregate_trade_id
                        .zip(pair[1].aggregate_trade_id)
                        .is_some_and(|(left, right)| left.checked_add(1) == Some(right))
                });
        let mut maximum_feed_latency_ms = 0_i64;
        for row in &self.rows {
            let quote = row.price * row.quantity;
            if row.is_buyer_maker {
                aggressive_sell_qty += row.quantity;
                aggressive_sell_quote += quote;
            } else {
                aggressive_buy_qty += row.quantity;
                aggressive_buy_quote += quote;
            }
            high_price = high_price.max(row.price);
            low_price = low_price.min(row.price);
            if let Some(previous) = previous_price {
                path_length_bps += ((row.price / previous) - 1.0).abs() * 10_000.0;
            }
            previous_price = Some(row.price);
            maximum_feed_latency_ms = maximum_feed_latency_ms.max(
                row.local_received_at_ms
                    .saturating_sub(row.exchange_event_time_ms),
            );
        }
        Ok(AggTradeCompactSecondV1 {
            schema_version: AGG_TRADE_COMPACT_SCHEMA_V1.into(),
            symbol: self.symbol,
            bucket_start_ms: self.bucket_start_ms,
            bucket_end_ms: self.bucket_start_ms + 1_000,
            first_exchange_event_time_ms: first.exchange_event_time_ms,
            last_exchange_event_time_ms: last.exchange_event_time_ms,
            last_received_time_ms: last.local_received_at_ms,
            first_aggregate_trade_id: first.aggregate_trade_id,
            last_aggregate_trade_id: last.aggregate_trade_id,
            aggregate_trade_id_continuous,
            trade_count: self.rows.len() as u64,
            aggressive_buy_qty,
            aggressive_sell_qty,
            aggressive_buy_quote,
            aggressive_sell_quote,
            open_price: first.price,
            high_price,
            low_price,
            close_price: last.price,
            path_length_bps,
            maximum_feed_latency_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AGG_TRADE_COMPACT_SCHEMA_V1, AggTradeSecondAccumulator, load_and_verify_hour_partition,
        write_hour_partition,
    };
    use crate::liquidity_wall_storage::AggTradeEvidenceRowV1;

    fn trade(
        id: u64,
        time_ms: i64,
        price: f64,
        quantity: f64,
        is_buyer_maker: bool,
    ) -> AggTradeEvidenceRowV1 {
        AggTradeEvidenceRowV1 {
            schema_version: "agg_trade_evidence.v1".into(),
            aggregate_trade_id: Some(id),
            first_trade_id: Some(id * 10),
            last_trade_id: Some(id * 10),
            symbol: "BTCUSDT".into(),
            price,
            quantity,
            trade_time_ms: time_ms,
            is_buyer_maker,
            exchange_event_time_ms: time_ms + 10,
            local_received_at_ms: time_ms + 20,
        }
    }

    #[test]
    fn compacts_one_second_without_reversing_aggressor_side() {
        let mut accumulator = AggTradeSecondAccumulator::new("BTCUSDT", 1_000).unwrap();
        accumulator
            .observe(&trade(1, 1_100, 100.0, 2.0, false))
            .unwrap();
        accumulator
            .observe(&trade(2, 1_400, 102.0, 1.0, true))
            .unwrap();
        accumulator
            .observe(&trade(3, 1_800, 101.0, 3.0, false))
            .unwrap();
        let row = accumulator.finish().unwrap();
        assert_eq!(row.schema_version, AGG_TRADE_COMPACT_SCHEMA_V1);
        assert_eq!(row.trade_count, 3);
        assert_eq!(row.aggressive_buy_qty, 5.0);
        assert_eq!(row.aggressive_sell_qty, 1.0);
        assert_eq!(row.open_price, 100.0);
        assert_eq!(row.high_price, 102.0);
        assert_eq!(row.low_price, 100.0);
        assert_eq!(row.close_price, 101.0);
        assert!(row.path_length_bps > 0.0);
        assert_eq!(row.first_aggregate_trade_id, Some(1));
        assert_eq!(row.last_aggregate_trade_id, Some(3));
    }

    #[test]
    fn rejects_trade_outside_bucket() {
        let mut accumulator = AggTradeSecondAccumulator::new("BTCUSDT", 1_000).unwrap();
        assert!(
            accumulator
                .observe(&trade(1, 2_000, 100.0, 1.0, false))
                .is_err()
        );
    }

    #[test]
    fn parses_persisted_agg_trade_evidence() {
        let row = super::parse_agg_trade_evidence_csv_line(
            "agg_trade_evidence.v1,1,10,11,BTCUSDT,100.5,2.0,1000,true,1010,1020",
        )
        .unwrap();
        assert_eq!(row.aggregate_trade_id, Some(1));
        assert!(row.is_buyer_maker);
        assert_eq!(row.exchange_event_time_ms, 1010);
    }

    #[test]
    fn hourly_partition_round_trips_with_manifest_hashes() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("agg-trade-compact-{nonce}"));
        let mut first = AggTradeSecondAccumulator::new("BTCUSDT", 0).unwrap();
        first.observe(&trade(1, 100, 100.0, 1.0, false)).unwrap();
        let mut second = AggTradeSecondAccumulator::new("BTCUSDT", 1_000).unwrap();
        second.observe(&trade(2, 1_100, 101.0, 2.0, true)).unwrap();
        let manifest = write_hour_partition(
            &root,
            "BTCUSDT",
            0,
            &[first.finish().unwrap(), second.finish().unwrap()],
        )
        .unwrap();
        let (loaded_manifest, rows) = load_and_verify_hour_partition(&root, "BTCUSDT", 0).unwrap();
        assert_eq!(loaded_manifest, manifest);
        assert!(loaded_manifest.aggregate_trade_id_continuous);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].bucket_start_ms, 1_000);
        assert!(write_hour_partition(&root, "BTCUSDT", 0, &rows).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
