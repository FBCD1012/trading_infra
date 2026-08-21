use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::Context;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use trading_core::event_contract::{
    SETTLEMENT_HORIZON_SECS, SETTLEMENT_PRICE_PROTOCOL, STANDARD_WIN_R,
};

const FORMAL_SCHEMA: &str = "alpha_context_markout.v4";
const SETTLEMENT_PRICE_SOURCE: &str = "AggTradeLast";

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AlphaContextEdgeConfig {
    pub min_samples: usize,
    pub selected_only: bool,
    pub execution_allowed_only: bool,
    pub cluster_gap_sec: u64,
    pub max_markout_lag_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlphaContextMarkoutRecord {
    pub sample_time: String,
    pub markout_lag_ms: Option<i64>,
    pub horizon_sec: u64,
    pub alpha_rule_id: String,
    pub alpha_label: String,
    pub alpha_stage: String,
    pub alpha_direction: String,
    pub alpha_selected: bool,
    pub alpha_execution_allowed: bool,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub vp_10m_position: String,
    pub research_action: String,
    pub pre_strategy_state: String,
    pub pre_strategy_reason: String,
    pub event_result_r: f64,
    pub win: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AlphaContextEdgeGroup {
    pub alpha_rule_id: String,
    pub alpha_label: String,
    pub alpha_stage: String,
    pub alpha_direction: String,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub vp_10m_position: String,
    pub research_action: String,
    pub pre_strategy_state: String,
    pub pre_strategy_reason: String,
    pub samples: usize,
    pub wins: usize,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub cumulative_r: f64,
    pub selected_samples: usize,
    pub execution_allowed_samples: usize,
    pub raw_rows: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AlphaContextEdgeReport {
    pub config: AlphaContextEdgeConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<AlphaContextWindowFinalization>,
    pub input_rows: usize,
    pub evaluated_rows: usize,
    pub excluded_late_markout_rows: usize,
    pub groups: Vec<AlphaContextEdgeGroup>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AlphaContextWindowFinalization {
    pub generation_id: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub finalized_at_ms: i64,
}

pub fn load_alpha_context_markouts_csv(
    path: impl AsRef<Path>,
) -> anyhow::Result<Vec<AlphaContextMarkoutRecord>> {
    let path = path.as_ref();
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(Vec::new());
    };
    let columns = split_csv_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, column)| (column.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for required in [
        "schema_version",
        "settlement_price_source",
        "settlement_price_protocol",
        "timely",
        "sample_time",
        "horizon_sec",
        "alpha_rule_id",
        "alpha_label",
        "alpha_stage",
        "alpha_direction",
        "alpha_selected",
        "alpha_execution_allowed",
        "flow_state",
        "cvd_trend",
        "depth_pressure",
        "vp_10m_position",
        "research_action",
        "pre_strategy_state",
        "pre_strategy_reason",
        "event_result_r",
        "win",
    ] {
        if !indexes.contains_key(required) {
            anyhow::bail!("missing required column `{required}` in {}", path.display());
        }
    }

    let mut records = Vec::new();
    for (line_index, line) in lines.enumerate() {
        let line = line.with_context(|| format!("failed to read line {}", line_index + 2))?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv_line(&line);
        let get = |name: &str| -> anyhow::Result<&str> {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
                .ok_or_else(|| anyhow::anyhow!("missing `{name}` at line {}", line_index + 2))
        };
        if get("schema_version")? != FORMAL_SCHEMA
            || get("settlement_price_source")? != SETTLEMENT_PRICE_SOURCE
            || get("settlement_price_protocol")? != SETTLEMENT_PRICE_PROTOCOL
            || !parse_bool(get("timely")?)
        {
            continue;
        }
        let event_result_r = get("event_result_r")?;
        let win = get("win")?;
        if event_result_r.trim().is_empty() || win.trim().is_empty() {
            continue;
        }
        records.push(AlphaContextMarkoutRecord {
            sample_time: get("sample_time")?.to_string(),
            markout_lag_ms: indexes
                .get("markout_lag_ms")
                .and_then(|index| fields.get(*index))
                .filter(|value| !value.trim().is_empty())
                .and_then(|value| value.parse().ok()),
            horizon_sec: get("horizon_sec")?.parse()?,
            alpha_rule_id: get("alpha_rule_id")?.to_string(),
            alpha_label: get("alpha_label")?.to_string(),
            alpha_stage: get("alpha_stage")?.to_string(),
            alpha_direction: get("alpha_direction")?.to_string(),
            alpha_selected: parse_bool(get("alpha_selected")?),
            alpha_execution_allowed: parse_bool(get("alpha_execution_allowed")?),
            flow_state: get("flow_state")?.to_string(),
            cvd_trend: get("cvd_trend")?.to_string(),
            depth_pressure: get("depth_pressure")?.to_string(),
            vp_10m_position: get("vp_10m_position")?.to_string(),
            research_action: get("research_action")?.to_string(),
            pre_strategy_state: get("pre_strategy_state")?.to_string(),
            pre_strategy_reason: get("pre_strategy_reason")?.to_string(),
            event_result_r: event_result_r.parse()?,
            win: parse_bool(win),
        });
    }
    Ok(records)
}

pub fn filter_recent_alpha_context_records(
    records: &[AlphaContextMarkoutRecord],
    recent_hours: u64,
) -> Vec<AlphaContextMarkoutRecord> {
    let Some(latest) = records
        .iter()
        .filter_map(|record| parse_time(&record.sample_time))
        .max()
    else {
        return Vec::new();
    };
    let cutoff = latest - Duration::hours(recent_hours as i64);
    records
        .iter()
        .filter(|record| parse_time(&record.sample_time).is_some_and(|time| time >= cutoff))
        .cloned()
        .collect()
}

pub fn filter_alpha_context_records_by_window(
    records: &[AlphaContextMarkoutRecord],
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<Vec<AlphaContextMarkoutRecord>> {
    anyhow::ensure!(
        window_end_ms > window_start_ms,
        "alpha context window end must be greater than start"
    );
    Ok(records
        .iter()
        .filter(|record| {
            parse_time(&record.sample_time).is_some_and(|time| {
                let sample_time_ms = time.timestamp_millis();
                sample_time_ms >= window_start_ms && sample_time_ms < window_end_ms
            })
        })
        .cloned()
        .collect())
}

pub fn build_alpha_context_edge_report(
    records: &[AlphaContextMarkoutRecord],
    config: AlphaContextEdgeConfig,
) -> AlphaContextEdgeReport {
    let excluded_late_markout_rows = records
        .iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .filter(|record| !alpha_markout_is_timely(record, config))
        .count();
    let eligible = records
        .iter()
        .filter(|record| {
            record.horizon_sec == SETTLEMENT_HORIZON_SECS
                && record.event_result_r.is_finite()
                && alpha_markout_is_timely(record, config)
                && (!config.selected_only || record.alpha_selected)
                && (!config.execution_allowed_only || record.alpha_execution_allowed)
        })
        .collect::<Vec<_>>();
    let mut rule_streams = BTreeMap::<(String, String, String, String), Vec<_>>::new();
    for &record in &eligible {
        rule_streams
            .entry((
                record.alpha_rule_id.clone(),
                record.alpha_label.clone(),
                record.alpha_stage.clone(),
                record.alpha_direction.clone(),
            ))
            .or_default()
            .push(record);
    }
    let event_clusters = rule_streams
        .into_values()
        .flat_map(|rows| compress_event_clusters(&rows, config.cluster_gap_sec))
        .collect::<Vec<_>>();
    let mut context_groups = BTreeMap::<
        (
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
        ),
        Vec<EventCluster<'_>>,
    >::new();
    for cluster in event_clusters {
        let record = cluster.representative;
        context_groups
            .entry((
                record.alpha_rule_id.clone(),
                record.alpha_label.clone(),
                record.alpha_stage.clone(),
                record.alpha_direction.clone(),
                record.flow_state.clone(),
                record.cvd_trend.clone(),
                record.depth_pressure.clone(),
                record.vp_10m_position.clone(),
                record.research_action.clone(),
                record.pre_strategy_state.clone(),
            ))
            .or_default()
            .push(cluster);
    }
    let mut output = context_groups
        .into_iter()
        .filter_map(
            |(
                (rule_id, label, stage, direction, flow, cvd, depth, vp, research, pre_strategy),
                clusters,
            )| {
                let samples = clusters.len();
                if samples < config.min_samples {
                    return None;
                }
                let raw_rows = clusters.iter().map(|cluster| cluster.raw_rows).sum();
                let wins = clusters.iter().filter(|cluster| cluster.win).count();
                let cumulative_r = clusters
                    .iter()
                    .map(|cluster| cluster.event_result_r)
                    .sum::<f64>();
                let selected_samples = clusters
                    .iter()
                    .filter(|cluster| cluster.alpha_selected)
                    .count();
                let execution_allowed_samples = clusters
                    .iter()
                    .filter(|cluster| cluster.alpha_execution_allowed)
                    .count();
                Some(AlphaContextEdgeGroup {
                    alpha_rule_id: rule_id,
                    alpha_label: label,
                    alpha_stage: stage,
                    alpha_direction: direction,
                    flow_state: flow,
                    cvd_trend: cvd,
                    depth_pressure: depth,
                    vp_10m_position: vp,
                    research_action: research,
                    pre_strategy_state: pre_strategy,
                    pre_strategy_reason: clusters[0].representative.pre_strategy_reason.clone(),
                    samples,
                    wins,
                    win_rate: wins as f64 / samples as f64,
                    expectancy_r: cumulative_r / samples as f64,
                    cumulative_r,
                    selected_samples,
                    execution_allowed_samples,
                    raw_rows,
                })
            },
        )
        .collect::<Vec<_>>();
    output.sort_by(|left, right| {
        right
            .expectancy_r
            .total_cmp(&left.expectancy_r)
            .then_with(|| right.samples.cmp(&left.samples))
    });
    AlphaContextEdgeReport {
        config,
        window: None,
        input_rows: records.len(),
        evaluated_rows: eligible.len(),
        excluded_late_markout_rows,
        groups: output,
    }
}

pub fn alpha_context_edge_output_required(
    report: &AlphaContextEdgeReport,
    skip_empty_output: bool,
) -> bool {
    !skip_empty_output || !report.groups.is_empty()
}

fn alpha_markout_is_timely(
    record: &AlphaContextMarkoutRecord,
    config: AlphaContextEdgeConfig,
) -> bool {
    record
        .markout_lag_ms
        .is_some_and(|lag_ms| lag_ms >= 0 && lag_ms <= config.max_markout_lag_ms)
}

#[derive(Debug, Clone, Copy)]
struct EventCluster<'a> {
    representative: &'a AlphaContextMarkoutRecord,
    raw_rows: usize,
    event_result_r: f64,
    win: bool,
    alpha_selected: bool,
    alpha_execution_allowed: bool,
}

fn compress_event_clusters<'a>(
    rows: &[&'a AlphaContextMarkoutRecord],
    gap_sec: u64,
) -> Vec<EventCluster<'a>> {
    let mut ordered = rows.to_vec();
    ordered.sort_by(|left, right| {
        parse_time(&left.sample_time)
            .cmp(&parse_time(&right.sample_time))
            .then_with(|| left.sample_time.cmp(&right.sample_time))
    });

    let mut clusters: Vec<Vec<&AlphaContextMarkoutRecord>> = Vec::new();
    for record in ordered {
        let joins_previous = clusters.last().is_some_and(|cluster| {
            let Some(previous) = cluster.last() else {
                return false;
            };
            match (
                parse_time(&previous.sample_time),
                parse_time(&record.sample_time),
            ) {
                (Some(previous), Some(current)) => {
                    current.signed_duration_since(previous).num_seconds() <= gap_sec as i64
                }
                _ => previous.sample_time == record.sample_time,
            }
        });
        if joins_previous {
            clusters.last_mut().expect("cluster exists").push(record);
        } else {
            clusters.push(vec![record]);
        }
    }

    clusters
        .into_iter()
        .map(|cluster| {
            let representative = cluster[0];
            let raw_rows = cluster.len();
            let win = cluster.iter().all(|record| record.win);
            let has_loss = cluster
                .iter()
                .any(|record| record.event_result_r < 0.0 || !record.win);
            let event_result_r = if has_loss {
                -1.0
            } else if win {
                STANDARD_WIN_R
            } else {
                0.0
            };
            EventCluster {
                representative,
                raw_rows,
                event_result_r,
                win,
                alpha_selected: cluster.iter().all(|record| record.alpha_selected),
                alpha_execution_allowed: cluster
                    .iter()
                    .all(|record| record.alpha_execution_allowed),
            }
        })
        .collect()
}

pub fn format_alpha_context_edge_report(report: &AlphaContextEdgeReport, top: usize) -> String {
    let mut output = format!(
        "Alpha上下文 Edge | horizon={}s | cluster_gap={}s | 输入={} | 评估={} | groups={} | min_clusters={}\n",
        SETTLEMENT_HORIZON_SECS,
        report.config.cluster_gap_sec,
        report.input_rows,
        report.evaluated_rows,
        report.groups.len(),
        report.config.min_samples
    );
    if report.groups.is_empty() {
        output.push_str("没有满足样本门槛的 Alpha×盘口组合。\n");
        return output;
    }
    for group in report.groups.iter().take(top) {
        output.push_str(&format!(
            "{} | stage={} | {} | pre={} | flow={} cvd={} depth={} VP={} research={} | clusters={} raw_rows={} selected={} allowed={} | win={:.1}% | EV={:+.3}R | cum={:+.2}R\n",
            group.alpha_rule_id,
            group.alpha_stage,
            group.alpha_direction,
            group.pre_strategy_state,
            group.flow_state,
            group.cvd_trend,
            group.depth_pressure,
            group.vp_10m_position,
            group.research_action,
            group.samples,
            group.raw_rows,
            group.selected_samples,
            group.execution_allowed_samples,
            group.win_rate * 100.0,
            group.expectancy_r,
            group.cumulative_r,
        ));
    }
    output
}

fn parse_bool(value: &str) -> bool {
    matches!(value, "true" | "TRUE" | "1")
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current);
                current = String::new();
            }
            _ => current.push(ch),
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn record(
        rule: &str,
        flow: &str,
        result: f64,
        win: bool,
        sample_time: &str,
    ) -> AlphaContextMarkoutRecord {
        AlphaContextMarkoutRecord {
            sample_time: sample_time.to_string(),
            markout_lag_ms: Some(0),
            horizon_sec: 600,
            alpha_rule_id: rule.to_string(),
            alpha_label: rule.to_string(),
            alpha_stage: "Live".to_string(),
            alpha_direction: "偏空".to_string(),
            alpha_selected: true,
            alpha_execution_allowed: false,
            flow_state: flow.to_string(),
            cvd_trend: "Down".to_string(),
            depth_pressure: "Mixed".to_string(),
            vp_10m_position: "InsideValueArea".to_string(),
            research_action: "NO_TRADE".to_string(),
            pre_strategy_state: "Absorption".to_string(),
            pre_strategy_reason: "test".to_string(),
            event_result_r: result,
            win,
        }
    }

    #[test]
    fn loader_keeps_only_timely_strict_protocol_rows() {
        let path = std::env::temp_dir().join(format!(
            "alpha-context-loader-{}-{}.csv",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let header = "schema_version,settlement_price_source,settlement_price_protocol,timely,sample_time,horizon_sec,alpha_rule_id,alpha_label,alpha_stage,alpha_direction,alpha_selected,alpha_execution_allowed,flow_state,cvd_trend,depth_pressure,vp_10m_position,research_action,pre_strategy_state,pre_strategy_reason,event_result_r,win";
        fs::write(
            &path,
            format!(
                "{header}\n\
                 alpha_context_markout.v4,AggTradeLast,first-post-boundary-agg-trade.v1,true,2026-07-13T00:00:00Z,600,R2S-HQ,R2S-HQ,Live,偏空,true,false,AbsorbedFlow,Down,Mixed,InsideValueArea,NO_TRADE,Absorption,test,0.8,true\n\
                 alpha_context_markout.v4,AggTradeLast,first-post-boundary-agg-trade.v1,false,2026-07-13T00:10:00Z,600,R2S-HQ,R2S-HQ,Live,偏空,true,false,AbsorbedFlow,Down,Mixed,InsideValueArea,NO_TRADE,Absorption,test,,\n\
                 alpha_context_markout.v3,SnapshotLast,,true,2026-07-13T00:20:00Z,600,R2S-HQ,R2S-HQ,Live,偏空,true,false,AbsorbedFlow,Down,Mixed,InsideValueArea,NO_TRADE,Absorption,test,0.8,true\n"
            ),
        )
        .expect("write fixture");

        let loaded = load_alpha_context_markouts_csv(&path).expect("load strict rows");
        let _ = fs::remove_file(path);

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].event_result_r, 0.8);
    }

    #[test]
    fn filters_alpha_context_records_to_half_open_window() {
        let rows = vec![
            record(
                "R2S-HQ",
                "AbsorbedFlow",
                0.8,
                true,
                "2026-07-13T00:09:59.999Z",
            ),
            record(
                "R2S-HQ",
                "AbsorbedFlow",
                0.8,
                true,
                "2026-07-13T00:10:00.000Z",
            ),
            record(
                "R2S-HQ",
                "AbsorbedFlow",
                -1.0,
                false,
                "2026-07-13T02:09:59.999Z",
            ),
            record(
                "R2S-HQ",
                "AbsorbedFlow",
                -1.0,
                false,
                "2026-07-13T02:10:00.000Z",
            ),
        ];
        let start = parse_time("2026-07-13T00:10:00.000Z")
            .unwrap()
            .timestamp_millis();
        let end = parse_time("2026-07-13T02:10:00.000Z")
            .unwrap()
            .timestamp_millis();

        let filtered =
            filter_alpha_context_records_by_window(&rows, start, end).expect("valid window");

        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].sample_time, "2026-07-13T00:10:00.000Z");
        assert_eq!(filtered[1].sample_time, "2026-07-13T02:09:59.999Z");
    }

    #[test]
    fn serializes_window_provenance() {
        let mut report = build_alpha_context_edge_report(
            &[record(
                "R2S-HQ",
                "AbsorbedFlow",
                0.8,
                true,
                "2026-07-13T00:10:00.000Z",
            )],
            AlphaContextEdgeConfig {
                min_samples: 1,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 600,
                max_markout_lag_ms: 5_000,
            },
        );
        report.window = Some(AlphaContextWindowFinalization {
            generation_id: "generation-7".to_string(),
            window_start_ms: 1_784_092_200_000,
            window_end_ms: 1_784_099_400_000,
            finalized_at_ms: 1_784_100_000_000,
        });

        let json = serde_json::to_value(report).expect("serialize report");

        assert_eq!(json["window"]["generation_id"], "generation-7");
        assert_eq!(json["window"]["window_start_ms"], 1_784_092_200_000_i64);
        assert_eq!(json["window"]["window_end_ms"], 1_784_099_400_000_i64);
        assert_eq!(json["window"]["finalized_at_ms"], 1_784_100_000_000_i64);
    }

    #[test]
    fn empty_alpha_window_does_not_require_an_edge_artifact() {
        let report = build_alpha_context_edge_report(
            &[],
            AlphaContextEdgeConfig {
                min_samples: 5,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 600,
                max_markout_lag_ms: 5_000,
            },
        );

        assert!(!alpha_context_edge_output_required(&report, true));
        assert!(alpha_context_edge_output_required(&report, false));
    }

    #[test]
    fn groups_alpha_and_flow_context_with_event_payoff() {
        let rows = vec![
            record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:00Z"),
            record(
                "R2S-HQ",
                "AbsorbedFlow",
                -1.0,
                false,
                "2026-07-13T00:01:00Z",
            ),
        ];
        let report = build_alpha_context_edge_report(
            &rows,
            AlphaContextEdgeConfig {
                min_samples: 1,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 5,
                max_markout_lag_ms: 5_000,
            },
        );
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].samples, 2);
        assert!((report.groups[0].expectancy_r + 0.1).abs() < 1e-9);
    }

    #[test]
    fn compresses_overlapping_rows_into_one_conservative_event_cluster() {
        let rows = vec![
            record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:00Z"),
            record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:02Z"),
            record(
                "R2S-HQ",
                "AbsorbedFlow",
                -1.0,
                false,
                "2026-07-13T00:00:04Z",
            ),
        ];
        let report = build_alpha_context_edge_report(
            &rows,
            AlphaContextEdgeConfig {
                min_samples: 1,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 5,
                max_markout_lag_ms: 5_000,
            },
        );
        assert_eq!(report.groups[0].samples, 1);
        assert_eq!(report.groups[0].raw_rows, 3);
        assert_eq!(report.groups[0].wins, 0);
        assert_eq!(report.groups[0].expectancy_r, -1.0);
    }

    #[test]
    fn clusters_rule_events_before_splitting_context_groups() {
        let first = record(
            "MSR-REV-LONG",
            "EffectiveImpulse",
            0.8,
            true,
            "2026-07-13T00:00:00Z",
        );
        let mut second = record(
            "MSR-REV-LONG",
            "EffectiveImpulse",
            -1.0,
            false,
            "2026-07-13T00:00:02Z",
        );
        second.pre_strategy_state = "Vacuum".to_string();
        second.pre_strategy_reason = "later context".to_string();

        let report = build_alpha_context_edge_report(
            &[first, second],
            AlphaContextEdgeConfig {
                min_samples: 1,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 600,
                max_markout_lag_ms: 5_000,
            },
        );

        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].samples, 1);
        assert_eq!(report.groups[0].raw_rows, 2);
        assert_eq!(report.groups[0].pre_strategy_state, "Absorption");
        assert_eq!(report.groups[0].wins, 0);
        assert_eq!(report.groups[0].expectancy_r, -1.0);
    }

    #[test]
    fn applies_min_samples_to_independent_clusters_not_raw_rows() {
        let rows = vec![
            record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:00Z"),
            record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:02Z"),
            record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:04Z"),
        ];
        let report = build_alpha_context_edge_report(
            &rows,
            AlphaContextEdgeConfig {
                min_samples: 2,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 5,
                max_markout_lag_ms: 5_000,
            },
        );
        assert!(report.groups.is_empty());
    }

    #[test]
    fn late_alpha_context_markout_is_excluded_from_expectancy() {
        let mut on_time = record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:00:00Z");
        on_time.markout_lag_ms = Some(5_000);
        let mut late = record("R2S-HQ", "AbsorbedFlow", 0.8, true, "2026-07-13T00:10:00Z");
        late.markout_lag_ms = Some(5_001);

        let report = build_alpha_context_edge_report(
            &[on_time, late],
            AlphaContextEdgeConfig {
                min_samples: 1,
                selected_only: false,
                execution_allowed_only: false,
                cluster_gap_sec: 5,
                max_markout_lag_ms: 5_000,
            },
        );

        assert_eq!(report.evaluated_rows, 1);
        assert_eq!(report.excluded_late_markout_rows, 1);
    }
}
