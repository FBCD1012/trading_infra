#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use trading_system::types::MarketDirection;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MicrostructureSourceCoverage {
    pub cvd: bool,
    pub open_interest: bool,
    pub liquidation: bool,
    pub orderbook_depth: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoricalMicrostructureMinute {
    pub ts: i64,
    pub taker_buy_base: f64,
    pub taker_sell_base: f64,
    pub cvd_delta_base: f64,
    pub open_interest: Option<f64>,
    pub open_interest_change: Option<f64>,
    pub long_liquidation_10m_usdt: Option<f64>,
    pub short_liquidation_10m_usdt: Option<f64>,
    pub liquidation_events_10m: Option<u32>,
    pub bid_depth_notional: Option<f64>,
    pub ask_depth_notional: Option<f64>,
    pub depth_imbalance: Option<f64>,
    pub depth_samples: Option<u32>,
    pub coverage: MicrostructureSourceCoverage,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DirectionalMicrostructureFactors {
    pub cvd_aligned: Option<bool>,
    pub oi_expanding: Option<bool>,
    pub oi_contracting: Option<bool>,
    pub depth_aligned: Option<bool>,
    pub liquidation_aligned: Option<bool>,
    pub directional_cvd_imbalance: Option<f64>,
    pub oi_change_bps: Option<f64>,
    pub directional_depth_imbalance: Option<f64>,
    pub directional_liquidation_net_usdt: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MicrostructureWindowFeatures {
    pub last_observation_ts: Option<i64>,
    pub cvd_delta_3m: Option<f64>,
    pub cvd_delta_5m: Option<f64>,
    pub cvd_acceleration: Option<f64>,
    pub oi_change_bps_5m: Option<f64>,
    pub depth_imbalance: Option<f64>,
    pub depth_change_3m: Option<f64>,
    pub depth_flipped: Option<bool>,
    pub long_liquidation_10m_usdt: Option<f64>,
    pub short_liquidation_10m_usdt: Option<f64>,
    pub liquidation_events_10m: Option<u32>,
}

pub fn directional_factors(
    record: &HistoricalMicrostructureMinute,
    direction: MarketDirection,
) -> DirectionalMicrostructureFactors {
    if direction == MarketDirection::Range {
        return DirectionalMicrostructureFactors::default();
    }
    let direction_sign = match direction {
        MarketDirection::Long => 1.0,
        MarketDirection::Short => -1.0,
        MarketDirection::Range => 0.0,
    };
    let aligned = |value: f64| value * direction_sign > 0.0;
    let total_aggressive_volume = record.taker_buy_base + record.taker_sell_base;
    let directional_cvd_imbalance = (record.coverage.cvd && total_aggressive_volume > 0.0)
        .then(|| record.cvd_delta_base / total_aggressive_volume * direction_sign);
    let cvd_aligned = record.coverage.cvd.then(|| aligned(record.cvd_delta_base));
    let oi_change = record
        .coverage
        .open_interest
        .then_some(record.open_interest_change)
        .flatten();
    let depth_aligned = record
        .coverage
        .orderbook_depth
        .then_some(record.depth_imbalance)
        .flatten()
        .map(aligned);
    let directional_depth_imbalance = record
        .coverage
        .orderbook_depth
        .then_some(record.depth_imbalance)
        .flatten()
        .map(|imbalance| imbalance * direction_sign);
    let liquidation_aligned = if record.coverage.liquidation {
        record
            .long_liquidation_10m_usdt
            .zip(record.short_liquidation_10m_usdt)
            .map(|(long_liquidation, short_liquidation)| match direction {
                MarketDirection::Long => short_liquidation > long_liquidation,
                MarketDirection::Short => long_liquidation > short_liquidation,
                MarketDirection::Range => false,
            })
    } else {
        None
    };
    let directional_liquidation_net_usdt = if record.coverage.liquidation {
        record
            .long_liquidation_10m_usdt
            .zip(record.short_liquidation_10m_usdt)
            .map(|(long_liquidation, short_liquidation)| {
                (short_liquidation - long_liquidation) * direction_sign
            })
    } else {
        None
    };
    DirectionalMicrostructureFactors {
        cvd_aligned,
        oi_expanding: oi_change.map(|change| change > 0.0),
        oi_contracting: oi_change.map(|change| change < 0.0),
        depth_aligned,
        liquidation_aligned,
        directional_cvd_imbalance,
        oi_change_bps: oi_change
            .zip(record.open_interest)
            .and_then(|(change, level)| (level > 0.0).then_some(change / level * 10_000.0)),
        directional_depth_imbalance,
        directional_liquidation_net_usdt,
    }
}

#[derive(Debug, Clone, Default)]
pub struct HistoricalMicrostructureCache {
    records: Vec<HistoricalMicrostructureMinute>,
}

impl HistoricalMicrostructureCache {
    pub fn load_jsonl(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let file = File::open(path)
            .with_context(|| format!("failed to open microstructure cache {path:?}"))?;
        let mut records = Vec::new();
        for (index, line) in BufReader::new(file).lines().enumerate() {
            let line = line.with_context(|| {
                format!("failed to read microstructure cache line {}", index + 1)
            })?;
            if line.trim().is_empty() {
                continue;
            }
            records.push(serde_json::from_str(&line).with_context(|| {
                format!("failed to parse microstructure cache line {}", index + 1)
            })?);
        }
        Ok(Self::from_records(records))
    }

    pub fn from_records(records: Vec<HistoricalMicrostructureMinute>) -> Self {
        let mut by_timestamp = BTreeMap::new();
        for record in records {
            by_timestamp.insert(record.ts, record);
        }
        Self {
            records: by_timestamp.into_values().collect(),
        }
    }

    pub fn records(&self) -> &[HistoricalMicrostructureMinute] {
        &self.records
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn asof(&self, ts: i64, max_age_ms: i64) -> Option<&HistoricalMicrostructureMinute> {
        if max_age_ms < 0 {
            return None;
        }
        let index = self.records.partition_point(|record| record.ts <= ts);
        let record = index
            .checked_sub(1)
            .and_then(|index| self.records.get(index))?;
        (ts - record.ts <= max_age_ms).then_some(record)
    }

    pub fn window_features(&self, end_ts: i64) -> MicrostructureWindowFeatures {
        let end_index = self.records.partition_point(|record| record.ts <= end_ts);
        let start_index =
            self.records[..end_index].partition_point(|record| record.ts < end_ts - 4 * 60_000);
        let window = &self.records[start_index..end_index];
        if window.is_empty() {
            return MicrostructureWindowFeatures::default();
        }
        let recent = |minutes: i64| {
            window
                .iter()
                .filter(move |record| record.ts >= end_ts - (minutes - 1) * 60_000)
        };
        let cvd_sum = |minutes| {
            let rows = recent(minutes)
                .filter(|record| record.coverage.cvd)
                .collect::<Vec<_>>();
            (!rows.is_empty()).then(|| rows.iter().map(|record| record.cvd_delta_base).sum())
        };
        let earliest_oi = window
            .iter()
            .find(|record| record.coverage.open_interest)
            .and_then(|record| record.open_interest);
        let latest_oi = window
            .iter()
            .rev()
            .find(|record| record.coverage.open_interest)
            .and_then(|record| record.open_interest);
        let depth_rows = recent(3)
            .filter(|record| record.coverage.orderbook_depth)
            .filter_map(|record| record.depth_imbalance)
            .collect::<Vec<_>>();
        let latest_liquidation = window
            .iter()
            .rev()
            .find(|record| record.coverage.liquidation);
        let last_two = recent(2)
            .filter(|record| record.coverage.cvd)
            .map(|record| record.cvd_delta_base)
            .collect::<Vec<_>>();
        let previous_two = window
            .iter()
            .filter(|record| {
                record.coverage.cvd
                    && record.ts >= end_ts - 3 * 60_000
                    && record.ts < end_ts - 60_000
            })
            .map(|record| record.cvd_delta_base)
            .collect::<Vec<_>>();
        MicrostructureWindowFeatures {
            last_observation_ts: window.last().map(|record| record.ts),
            cvd_delta_3m: cvd_sum(3),
            cvd_delta_5m: cvd_sum(5),
            cvd_acceleration: (!last_two.is_empty() && !previous_two.is_empty())
                .then(|| last_two.iter().sum::<f64>() - previous_two.iter().sum::<f64>()),
            oi_change_bps_5m: earliest_oi.zip(latest_oi).and_then(|(first, last)| {
                (first > 0.0).then_some((last - first) / first * 10_000.0)
            }),
            depth_imbalance: depth_rows.last().copied(),
            depth_change_3m: depth_rows
                .first()
                .zip(depth_rows.last())
                .map(|(first, last)| last - first),
            depth_flipped: depth_rows
                .first()
                .zip(depth_rows.last())
                .map(|(first, last)| first.signum() != last.signum()),
            long_liquidation_10m_usdt: latest_liquidation
                .and_then(|record| record.long_liquidation_10m_usdt),
            short_liquidation_10m_usdt: latest_liquidation
                .and_then(|record| record.short_liquidation_10m_usdt),
            liquidation_events_10m: latest_liquidation
                .and_then(|record| record.liquidation_events_10m),
        }
    }
}
