use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

use anyhow::Context;
use trading_core::event_contract::SETTLEMENT_HORIZON_SECS;
use trading_infra::storage::csv::parse_line as split_csv_line;

use super::{
    BLOCK_BOOTSTRAP_MS, MarkoutSchema, MicrostructureMarkoutRecord, WindowCoverageManifest,
    WindowedMarkoutLoad, parse_sample_time_ms,
};

pub fn load_microstructure_markouts_csv(
    path: impl AsRef<Path>,
) -> anyhow::Result<Vec<MicrostructureMarkoutRecord>> {
    let path = path.as_ref();
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut records = Vec::new();
    visit_microstructure_markout_reader(BufReader::new(file), path, |record| {
        records.push(record);
        Ok(())
    })?;
    Ok(records)
}

pub fn load_microstructure_markout_window(
    active_path: impl AsRef<Path>,
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<WindowedMarkoutLoad> {
    anyhow::ensure!(
        window_end_ms > window_start_ms,
        "markout window end must be after start"
    );
    let active_path = active_path.as_ref();
    let sources = discover_markout_sources(active_path)?;
    anyhow::ensure!(
        !sources.is_empty(),
        "no markout sources found for {}",
        active_path.display()
    );

    let mut records = Vec::new();
    let mut seen = HashSet::new();
    let mut earliest_source_sample_ms = None::<i64>;
    let mut latest_source_sample_ms = None::<i64>;
    for source in &sources {
        visit_microstructure_markout_source(source, |record| {
            let Some(sample_ms) = parse_sample_time_ms(&record.sample_time) else {
                return Ok(());
            };
            earliest_source_sample_ms =
                Some(earliest_source_sample_ms.map_or(sample_ms, |value| value.min(sample_ms)));
            latest_source_sample_ms =
                Some(latest_source_sample_ms.map_or(sample_ms, |value| value.max(sample_ms)));
            if sample_ms < window_start_ms || sample_ms >= window_end_ms {
                return Ok(());
            }
            let lineage = if record.observation_id.is_empty() {
                record.sample_id.as_str()
            } else {
                record.observation_id.as_str()
            };
            let dedup_key = format!("{lineage}|{}", record.horizon_sec);
            if seen.insert(dedup_key) {
                records.push(record);
            }
            Ok(())
        })?;
    }
    records.sort_by(|left, right| left.sample_time.cmp(&right.sample_time));

    const COVERAGE_END_TOLERANCE_MS: i64 = 60_000;
    let covers_start = earliest_source_sample_ms.is_some_and(|value| value <= window_start_ms);
    let covers_end = latest_source_sample_ms
        .is_some_and(|value| value >= window_end_ms.saturating_sub(COVERAGE_END_TOLERANCE_MS));
    let settlement_rows = records
        .iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .count();
    let distinct_10m_blocks = records
        .iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .filter_map(|record| parse_sample_time_ms(&record.sample_time))
        .map(|value| value / BLOCK_BOOTSTRAP_MS)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let complete = covers_start && covers_end && settlement_rows > 0;
    let coverage = WindowCoverageManifest {
        window_start_ms,
        window_end_ms,
        earliest_source_sample_ms,
        latest_source_sample_ms,
        source_files: sources
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        retained_rows: records.len(),
        settlement_rows,
        distinct_10m_blocks,
        covers_start,
        covers_end,
        complete,
    };
    Ok(WindowedMarkoutLoad { records, coverage })
}

fn discover_markout_sources(active_path: &Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let parent = active_path.parent().unwrap_or_else(|| Path::new("."));
    let active_name = active_path
        .file_name()
        .and_then(|value| value.to_str())
        .with_context(|| format!("invalid markout path {}", active_path.display()))?;
    let archive_prefix = format!("{active_name}.");
    let mut sources = std::fs::read_dir(parent)
        .with_context(|| format!("failed to scan markout directory {}", parent.display()))?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if name == active_name {
                return Some((0_usize, path));
            }
            let suffix = name.strip_prefix(&archive_prefix)?;
            let numeric = suffix.strip_suffix(".gz").unwrap_or(suffix);
            let index = numeric.parse::<usize>().ok()?;
            Some((index, path))
        })
        .collect::<Vec<_>>();
    sources.sort_by(|left, right| right.0.cmp(&left.0));
    Ok(sources.into_iter().map(|(_, path)| path).collect())
}

fn visit_microstructure_markout_source(
    path: &Path,
    visit: impl FnMut(MicrostructureMarkoutRecord) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if path.extension().is_some_and(|extension| extension == "gz") {
        let mut child = Command::new("gzip")
            .args(["-cd"])
            .arg(path)
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to open gzip archive {}", path.display()))?;
        let stdout = child
            .stdout
            .take()
            .with_context(|| format!("missing gzip output for {}", path.display()))?;
        visit_microstructure_markout_reader(BufReader::new(stdout), path, visit)?;
        let status = child
            .wait()
            .with_context(|| format!("failed to finish gzip archive {}", path.display()))?;
        anyhow::ensure!(status.success(), "gzip failed to read {}", path.display());
        return Ok(());
    }
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    visit_microstructure_markout_reader(BufReader::new(file), path, visit)
}

fn visit_microstructure_markout_reader<R: BufRead>(
    reader: R,
    path: &Path,
    mut visit: impl FnMut(MicrostructureMarkoutRecord) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut lines = reader.lines();
    let header = lines
        .next()
        .transpose()
        .with_context(|| format!("failed to read header {}", path.display()))?
        .ok_or_else(|| anyhow::anyhow!("empty csv {}", path.display()))?;
    let columns = split_csv_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, column)| (column.as_str(), index))
        .collect::<HashMap<_, _>>();

    for required in [
        "sample_time",
        "horizon_sec",
        "raw_markout_bps",
        "sample_type",
        "flow_state",
        "cvd_trend",
        "depth_pressure",
        "data_confidence",
        "execution_grade",
    ] {
        if !indexes.contains_key(required) {
            anyhow::bail!("missing required column `{required}` in {}", path.display());
        }
    }

    let is_v3 = [
        "schema_version",
        "feature_version",
        "run_id",
        "observation_id",
        "event_cluster_id",
    ]
    .iter()
    .all(|name| indexes.contains_key(name));
    let schema = if is_v3 {
        MarkoutSchema::V3
    } else if [
        "sample_id",
        "target_markout_time",
        "actual_markout_time",
        "markout_lag_ms",
        "vp_10m_poc",
        "vp_10m_position",
        "vp_10m_delta",
        "market_session",
        "volatility_60s_bps",
        "sample_latency_ms",
        "sample_orderbook_age_ms",
    ]
    .iter()
    .all(|name| indexes.contains_key(name))
    {
        MarkoutSchema::V2
    } else {
        MarkoutSchema::Legacy
    };
    for (line_index, line) in lines.enumerate() {
        let line = line.with_context(|| format!("failed to read csv line {}", line_index + 2))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv_line(&line);
        let record = parse_markout_record(&fields, &indexes, schema).with_context(|| {
            format!("failed to parse {} line {}", path.display(), line_index + 2)
        })?;
        visit(record)?;
    }
    Ok(())
}

fn parse_markout_record(
    fields: &[String],
    indexes: &HashMap<&str, usize>,
    schema: MarkoutSchema,
) -> anyhow::Result<MicrostructureMarkoutRecord> {
    let field = |name: &str| -> anyhow::Result<&str> {
        indexes
            .get(name)
            .and_then(|index| fields.get(*index))
            .map(String::as_str)
            .ok_or_else(|| anyhow::anyhow!("missing field `{name}`"))
    };
    let optional = |name: &str| -> Option<&str> {
        indexes
            .get(name)
            .and_then(|index| fields.get(*index))
            .map(String::as_str)
            .filter(|value| !value.trim().is_empty())
    };
    Ok(MicrostructureMarkoutRecord {
        schema,
        schema_version: optional("schema_version").unwrap_or_default().to_string(),
        feature_version: optional("feature_version").unwrap_or_default().to_string(),
        run_id: optional("run_id").unwrap_or_default().to_string(),
        observation_id: optional("observation_id").unwrap_or_default().to_string(),
        event_cluster_id: optional("event_cluster_id").unwrap_or_default().to_string(),
        sample_id: optional("sample_id").unwrap_or_default().to_string(),
        sample_time: field("sample_time")?.to_string(),
        target_markout_time: optional("target_markout_time")
            .or_else(|| optional("markout_time"))
            .unwrap_or_default()
            .to_string(),
        actual_markout_time: optional("actual_markout_time")
            .or_else(|| optional("markout_time"))
            .unwrap_or_default()
            .to_string(),
        markout_lag_ms: optional("markout_lag_ms").and_then(|value| value.parse().ok()),
        horizon_sec: field("horizon_sec")?.parse()?,
        raw_markout_bps: field("raw_markout_bps")?.parse()?,
        sample_type: field("sample_type")?.to_string(),
        flow_state: field("flow_state")?.to_string(),
        cvd_trend: field("cvd_trend")?.to_string(),
        depth_pressure: field("depth_pressure")?.to_string(),
        research_action: optional("research_action").unwrap_or("Unknown").to_string(),
        research_direction: optional("research_direction").unwrap_or("None").to_string(),
        research_reason: optional("research_reason").unwrap_or("Unknown").to_string(),
        data_confidence: field("data_confidence")?.to_string(),
        execution_grade: matches!(field("execution_grade")?, "true" | "TRUE" | "1"),
        vp_10m_poc: optional("vp_10m_poc").and_then(|value| value.parse().ok()),
        vp_10m_position: optional("vp_10m_position").unwrap_or("Unknown").to_string(),
        vp_10m_delta: optional("vp_10m_delta").and_then(|value| value.parse().ok()),
        market_session: optional("market_session").unwrap_or("Unknown").to_string(),
        volatility_60s_bps: optional("volatility_60s_bps").and_then(|value| value.parse().ok()),
        sample_latency_ms: optional("sample_latency_ms").and_then(|value| value.parse().ok()),
        sample_orderbook_age_ms: optional("sample_orderbook_age_ms")
            .and_then(|value| value.parse().ok()),
    })
}
