use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct FeedObservation {
    pub latency_ms: Option<u64>,
    pub disconnected: bool,
    pub dropped_events: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_assets: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_assets: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_count: Option<u64>,
}

pub fn load_feed_observations_jsonl(path: &Path) -> anyhow::Result<Vec<FeedObservation>> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read feed slo observations {}", path.display()))?;
    let mut observations = Vec::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        for observation in serde_json::Deserializer::from_str(line).into_iter::<FeedObservation>() {
            observations.push(
                observation.with_context(|| {
                    format!("failed to parse feed slo observation line: {line}")
                })?,
            );
        }
    }
    Ok(observations)
}

impl FeedObservation {
    pub fn ok(latency_ms: u64) -> Self {
        Self {
            latency_ms: Some(latency_ms),
            disconnected: false,
            dropped_events: 0,
            request_count: None,
            requested_assets: None,
            returned_assets: None,
            batch_size: None,
            retry_count: None,
        }
    }

    pub fn missing() -> Self {
        Self {
            latency_ms: None,
            disconnected: true,
            dropped_events: 0,
            request_count: None,
            requested_assets: None,
            returned_assets: None,
            batch_size: None,
            retry_count: None,
        }
    }

    pub fn dropped(count: u64) -> Self {
        Self {
            latency_ms: None,
            disconnected: true,
            dropped_events: count,
            request_count: None,
            requested_assets: None,
            returned_assets: None,
            batch_size: None,
            retry_count: None,
        }
    }

    pub fn batch_summary(
        latency_ms: u64,
        request_count: u64,
        requested_assets: u64,
        returned_assets: u64,
        batch_size: u64,
        retry_count: u64,
    ) -> Self {
        Self {
            latency_ms: Some(latency_ms),
            disconnected: retry_count > 0,
            dropped_events: retry_count,
            request_count: Some(request_count),
            requested_assets: Some(requested_assets),
            returned_assets: Some(returned_assets),
            batch_size: Some(batch_size),
            retry_count: Some(retry_count),
        }
    }
}

pub fn append_feed_observation_jsonl(
    artifacts_dir: &Path,
    feed: &str,
    observation: FeedObservation,
) -> anyhow::Result<()> {
    fs::create_dir_all(artifacts_dir)?;
    let path = artifacts_dir.join(format!("{feed}.jsonl"));
    trading_infra::storage::managed_csv::with_path_lock(&path, || {
        let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
        writeln!(file, "{}", serde_json::to_string(&observation)?)?;
        Ok(())
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FeedSloSummary {
    pub feed: String,
    pub total_observations: usize,
    pub available_observations: usize,
    pub availability: f64,
    pub p50_latency_ms: Option<u64>,
    pub p95_latency_ms: Option<u64>,
    pub p99_latency_ms: Option<u64>,
    pub max_latency_ms: Option<u64>,
    pub disconnects: u64,
    pub dropped_events: u64,
}

pub fn summarize_feed_slo(
    feed: impl Into<String>,
    observations: &[FeedObservation],
) -> FeedSloSummary {
    let mut latencies = observations
        .iter()
        .filter_map(|observation| observation.latency_ms)
        .collect::<Vec<_>>();
    latencies.sort_unstable();
    let available_observations = latencies.len();
    let total_observations = observations.len();

    FeedSloSummary {
        feed: feed.into(),
        total_observations,
        available_observations,
        availability: if total_observations == 0 {
            0.0
        } else {
            available_observations as f64 / total_observations as f64
        },
        p50_latency_ms: percentile_nearest_rank(&latencies, 0.50),
        p95_latency_ms: percentile_nearest_rank(&latencies, 0.95),
        p99_latency_ms: percentile_nearest_rank(&latencies, 0.99),
        max_latency_ms: latencies.last().copied(),
        disconnects: observations
            .iter()
            .filter(|observation| observation.disconnected)
            .count() as u64,
        dropped_events: observations
            .iter()
            .map(|observation| observation.dropped_events)
            .sum(),
    }
}

fn percentile_nearest_rank(sorted_values: &[u64], percentile: f64) -> Option<u64> {
    if sorted_values.is_empty() {
        return None;
    }
    let rank = (percentile * sorted_values.len() as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(sorted_values.len() - 1);
    Some(sorted_values[index])
}
