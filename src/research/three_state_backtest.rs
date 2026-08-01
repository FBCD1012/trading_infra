use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::{
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_SECS, STANDARD_WIN_R},
    liquidity::domain::types::{
        CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition,
    },
    research::{
        microstructure_edge::MicrostructureMarkoutRecord,
        three_state::{ResearchDirection, ThreeStateAction, ThreeStateInput, classify_three_state},
    },
};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ThreeStateBacktestConfig {
    pub train_fraction: f64,
}

impl Default for ThreeStateBacktestConfig {
    fn default() -> Self {
        Self {
            train_fraction: 0.7,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreeStatePerformanceReport {
    pub input_samples: usize,
    pub clustered_samples: usize,
    pub action_reports: Vec<ThreeStateActionReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreeStateActionReport {
    pub action: ThreeStateAction,
    pub direction: ResearchDirection,
    pub samples: usize,
    pub wins: usize,
    pub win_rate: f64,
    pub expectancy_r: f64,
    pub cumulative_r: f64,
    pub max_drawdown_r: f64,
    pub max_losing_streak: usize,
    pub two_hour_windows: usize,
    pub positive_windows: usize,
    pub positive_window_ratio: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreeStateBacktestReport {
    pub config: ThreeStateBacktestConfig,
    pub state_rows: usize,
    pub markout_rows: usize,
    pub joined_rows: usize,
    pub no_trade_rows: usize,
    pub eligible_rows: usize,
    pub clustered_rows: usize,
    pub train: ThreeStatePerformanceReport,
    pub evaluation: ThreeStatePerformanceReport,
}

#[derive(Debug, Clone)]
struct StateSample {
    sample_time: String,
    sample_ts_ms: i64,
    input: ThreeStateInput,
}

#[derive(Debug, Clone)]
struct Outcome {
    sample_ts_ms: i64,
    action: ThreeStateAction,
    direction: ResearchDirection,
    result_r: f64,
}

pub fn discover_history_paths(active: impl AsRef<Path>, include_legacy: bool) -> Vec<PathBuf> {
    let active = active.as_ref().to_path_buf();
    if !include_legacy {
        return vec![active];
    }
    let mut paths = vec![active.clone()];
    let Some(parent) = active.parent() else {
        return paths;
    };
    let prefix = format!("{}.legacy", active.display());
    let Ok(entries) = fs::read_dir(parent) else {
        return paths;
    };
    let mut legacy = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let text = path.to_string_lossy();
            text == prefix || text.starts_with(&format!("{prefix}."))
        })
        .collect::<Vec<_>>();
    legacy.sort();
    paths.extend(legacy);
    paths
}

pub fn build_three_state_backtest_from_paths(
    state_paths: &[PathBuf],
    markout_paths: &[PathBuf],
    config: ThreeStateBacktestConfig,
) -> anyhow::Result<ThreeStateBacktestReport> {
    ensure!(
        (0.0..1.0).contains(&config.train_fraction),
        "train_fraction must be between 0 and 1"
    );
    let states = load_state_samples(state_paths)?;
    let markouts = load_markouts(markout_paths)?;
    build_three_state_backtest(&states, &markouts, config)
}

pub fn format_three_state_backtest_report(report: &ThreeStateBacktestReport) -> String {
    let mut output = format!(
        "三态历史回放 | horizon={}s | payout={:.2}R | state={} markout={} joined={} eligible={} clusters={} | train={:.1}%\n",
        SETTLEMENT_HORIZON_SECS,
        STANDARD_WIN_R,
        report.state_rows,
        report.markout_rows,
        report.joined_rows,
        report.eligible_rows,
        report.clustered_rows,
        report.config.train_fraction * 100.0,
    );
    output.push_str(&format_performance("训练段", &report.train));
    output.push_str(&format_performance("样本外", &report.evaluation));
    output
}

pub fn write_compressed_json(
    report: &ThreeStateBacktestReport,
    output: impl AsRef<Path>,
) -> anyhow::Result<PathBuf> {
    let output = output.as_ref();
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = PathBuf::from(format!("{}.tmp", output.display()));
    fs::write(&temporary, serde_json::to_vec_pretty(report)?)?;
    let status = Command::new("gzip")
        .args(["-1", "-f"])
        .arg(&temporary)
        .status()
        .with_context(|| format!("failed to start gzip for {}", temporary.display()))?;
    ensure!(status.success(), "gzip failed for {}", temporary.display());
    let compressed = PathBuf::from(format!("{}.gz", temporary.display()));
    fs::rename(&compressed, output)?;
    Ok(output.to_path_buf())
}

fn build_three_state_backtest(
    states: &HashMap<String, StateSample>,
    markouts: &[MicrostructureMarkoutRecord],
    config: ThreeStateBacktestConfig,
) -> anyhow::Result<ThreeStateBacktestReport> {
    let mut joined_rows = 0;
    let mut no_trade_rows = 0;
    let mut eligible = Vec::new();
    let mut states_by_sample_time = HashMap::new();
    for state in states.values() {
        states_by_sample_time
            .entry(state.sample_time.clone())
            .or_insert(state);
    }
    let mut seen_markouts = HashSet::new();

    for markout in markouts {
        if markout.horizon_sec != SETTLEMENT_HORIZON_SECS {
            continue;
        }
        let key = (
            if markout.sample_id.is_empty() {
                format!("time:{}", markout.sample_time)
            } else {
                format!("id:{}", markout.sample_id)
            },
            markout.target_markout_time.clone(),
            markout.horizon_sec,
        );
        if !seen_markouts.insert(key) {
            continue;
        }
        let state = states
            .get(&markout.sample_id)
            .or_else(|| states_by_sample_time.get(&markout.sample_time).copied());
        let Some(state) = state else {
            continue;
        };
        joined_rows += 1;
        let decision = classify_three_state(state.input);
        if decision.action == ThreeStateAction::NoTrade {
            no_trade_rows += 1;
            continue;
        }
        let win = match decision.direction {
            ResearchDirection::Up => markout.raw_markout_bps > 0.0,
            ResearchDirection::Down => markout.raw_markout_bps < 0.0,
            ResearchDirection::None => false,
        };
        eligible.push(Outcome {
            sample_ts_ms: state.sample_ts_ms,
            action: decision.action,
            direction: decision.direction,
            result_r: EventContractPayoff::standard().realized_r(if win {
                EventOutcome::Win
            } else {
                EventOutcome::Loss
            }),
        });
    }

    let eligible_rows = eligible.len();
    eligible.sort_by_key(|outcome| outcome.sample_ts_ms);
    let clustered = cluster_outcomes(eligible);
    let split = ((clustered.len() as f64) * config.train_fraction).floor() as usize;
    ensure!(
        split > 0 && split < clustered.len(),
        "insufficient clustered samples for train/evaluation split: {}",
        clustered.len()
    );
    let train = performance_report(&clustered[..split]);
    let evaluation = performance_report(&clustered[split..]);

    Ok(ThreeStateBacktestReport {
        config,
        state_rows: states.len(),
        markout_rows: markouts.len(),
        joined_rows,
        no_trade_rows,
        eligible_rows,
        clustered_rows: clustered.len(),
        train,
        evaluation,
    })
}

fn cluster_outcomes(outcomes: Vec<Outcome>) -> Vec<Outcome> {
    let mut by_ten_minute = BTreeMap::new();
    for outcome in outcomes {
        by_ten_minute
            .entry(outcome.sample_ts_ms.div_euclid(600_000))
            .or_insert(outcome);
    }
    by_ten_minute.into_values().collect()
}

fn performance_report(outcomes: &[Outcome]) -> ThreeStatePerformanceReport {
    let mut grouped = BTreeMap::<(ThreeStateAction, ResearchDirection), Vec<&Outcome>>::new();
    for outcome in outcomes {
        grouped
            .entry((outcome.action, outcome.direction))
            .or_default()
            .push(outcome);
    }
    let action_reports = grouped
        .into_iter()
        .map(|((action, direction), rows)| performance_for_group(action, direction, rows))
        .collect();
    ThreeStatePerformanceReport {
        input_samples: outcomes.len(),
        clustered_samples: outcomes.len(),
        action_reports,
    }
}

fn performance_for_group(
    action: ThreeStateAction,
    direction: ResearchDirection,
    rows: Vec<&Outcome>,
) -> ThreeStateActionReport {
    let wins = rows.iter().filter(|row| row.result_r > 0.0).count();
    let cumulative_r = rows.iter().map(|row| row.result_r).sum::<f64>();
    let mut equity: f64 = 0.0;
    let mut peak: f64 = 0.0;
    let mut max_drawdown_r: f64 = 0.0;
    let mut losing_streak = 0;
    let mut max_losing_streak = 0;
    let mut windows = BTreeMap::<i64, f64>::new();
    for row in &rows {
        equity += row.result_r;
        peak = peak.max(equity);
        max_drawdown_r = max_drawdown_r.max(peak - equity);
        if row.result_r > 0.0 {
            losing_streak = 0;
        } else {
            losing_streak += 1;
            max_losing_streak = max_losing_streak.max(losing_streak);
        }
        *windows
            .entry(row.sample_ts_ms.div_euclid(7_200_000))
            .or_default() += row.result_r;
    }
    let positive_windows = windows.values().filter(|value| **value > 0.0).count();
    let samples = rows.len();
    ThreeStateActionReport {
        action,
        direction,
        samples,
        wins,
        win_rate: if samples == 0 {
            0.0
        } else {
            wins as f64 / samples as f64
        },
        expectancy_r: if samples == 0 {
            0.0
        } else {
            cumulative_r / samples as f64
        },
        cumulative_r,
        max_drawdown_r,
        max_losing_streak,
        two_hour_windows: windows.len(),
        positive_windows,
        positive_window_ratio: if windows.is_empty() {
            0.0
        } else {
            positive_windows as f64 / windows.len() as f64
        },
    }
}

fn format_performance(label: &str, report: &ThreeStatePerformanceReport) -> String {
    let mut output = format!("{label} | clusters={}\n", report.clustered_samples);
    for group in &report.action_reports {
        output.push_str(&format!(
            "  {:?} {:?} | n={} | win={:.1}% | EV={:+.3}R | cum={:+.2}R | maxDD={:.2}R | 连败={} | 2h={}/{}({:.1}%)\n",
            group.action,
            group.direction,
            group.samples,
            group.win_rate * 100.0,
            group.expectancy_r,
            group.cumulative_r,
            group.max_drawdown_r,
            group.max_losing_streak,
            group.positive_windows,
            group.two_hour_windows,
            group.positive_window_ratio * 100.0,
        ));
    }
    output
}

fn load_state_samples(paths: &[PathBuf]) -> anyhow::Result<HashMap<String, StateSample>> {
    let mut states = HashMap::new();
    for path in paths {
        let file = fs::File::open(path)
            .with_context(|| format!("failed to open state samples {}", path.display()))?;
        let mut lines = std::io::BufRead::lines(std::io::BufReader::new(file));
        let header = lines
            .next()
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("empty state samples {}", path.display()))?;
        let columns = split_csv_line(&header);
        let indexes = columns
            .iter()
            .enumerate()
            .map(|(index, value)| (value.as_str(), index))
            .collect::<HashMap<_, _>>();
        for (line_index, line) in lines.enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let fields = split_csv_line(&line);
            let sample_id = field(&fields, &indexes, "sample_id")?.to_string();
            if states.contains_key(&sample_id) {
                continue;
            }
            let sample_time = field(&fields, &indexes, "sample_time")?.to_string();
            let sample_ts_ms = parse_time_ms(&sample_time).with_context(|| {
                format!(
                    "invalid sample_time at {}:{}",
                    path.display(),
                    line_index + 2
                )
            })?;
            let input = ThreeStateInput {
                flow_state: parse_flow_state(field(&fields, &indexes, "flow_state")?),
                cvd_trend: parse_cvd(field(&fields, &indexes, "cvd_trend")?),
                depth_pressure: parse_depth(field(&fields, &indexes, "depth_pressure")?),
                data_ready: matches!(
                    field(&fields, &indexes, "data_confidence")?,
                    "High" | "Medium"
                ),
                execution_grade: parse_bool(field(&fields, &indexes, "execution_grade")?),
                latency_ms: optional_i64(&fields, &indexes, "max_latency_ms"),
                orderbook_age_ms: optional_i64(&fields, &indexes, "orderbook_age_ms"),
                price_change_60s_bps: optional_f64(&fields, &indexes, "price_change_60s_bps"),
                price_change_300s_bps: optional_f64(&fields, &indexes, "price_change_300s_bps"),
                price_change_600s_bps: optional_f64(&fields, &indexes, "price_change_600s_bps"),
                vp_position: parse_vp(field(&fields, &indexes, "vp_10m_position")?),
            };
            states.insert(
                sample_id,
                StateSample {
                    sample_time,
                    sample_ts_ms,
                    input,
                },
            );
        }
    }
    Ok(states)
}

fn load_markouts(paths: &[PathBuf]) -> anyhow::Result<Vec<MicrostructureMarkoutRecord>> {
    let mut records = Vec::new();
    for path in paths {
        let mut loaded =
            crate::research::microstructure_edge::load_microstructure_markouts_csv(path)
                .with_context(|| format!("failed to load markouts {}", path.display()))?;
        records.append(&mut loaded);
    }
    Ok(records)
}

fn field<'a>(
    fields: &'a [String],
    indexes: &HashMap<&str, usize>,
    name: &str,
) -> anyhow::Result<&'a str> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .map(String::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing state sample column `{name}`"))
}

fn optional_f64(fields: &[String], indexes: &HashMap<&str, usize>, name: &str) -> Option<f64> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| value.parse().ok())
}

fn optional_i64(fields: &[String], indexes: &HashMap<&str, usize>, name: &str) -> Option<i64> {
    indexes
        .get(name)
        .and_then(|index| fields.get(*index))
        .filter(|value| !value.trim().is_empty())
        .and_then(|value| value.parse().ok())
}

fn parse_bool(value: &str) -> bool {
    matches!(value, "true" | "TRUE" | "1")
}

fn parse_time_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc).timestamp_millis())
}

fn parse_flow_state(value: &str) -> MultiWindowFlowState {
    match value {
        "ImpulseOnly" => MultiWindowFlowState::ImpulseOnly,
        "EffectiveImpulse" => MultiWindowFlowState::EffectiveImpulse,
        "AbsorbedFlow" => MultiWindowFlowState::AbsorbedFlow,
        "AbsorptionConfirmed" => MultiWindowFlowState::AbsorptionConfirmed,
        "ContinuationFlow" => MultiWindowFlowState::ContinuationFlow,
        "ValidContinuation" => MultiWindowFlowState::ValidContinuation,
        "ExhaustedContinuation" => MultiWindowFlowState::ExhaustedContinuation,
        "LateChaseRisk" => MultiWindowFlowState::LateChaseRisk,
        "MeanReversionRisk" => MultiWindowFlowState::MeanReversionRisk,
        _ => MultiWindowFlowState::Unavailable,
    }
}

fn parse_cvd(value: &str) -> CvdTrend {
    match value {
        "Up" => CvdTrend::Up,
        "Down" => CvdTrend::Down,
        "Flat" => CvdTrend::Flat,
        _ => CvdTrend::Unavailable,
    }
}

fn parse_depth(value: &str) -> DepthPressure {
    match value {
        "BuyStrengthening" => DepthPressure::BuyStrengthening,
        "SellStrengthening" => DepthPressure::SellStrengthening,
        "Mixed" => DepthPressure::Mixed,
        _ => DepthPressure::Unavailable,
    }
}

fn parse_vp(value: &str) -> VolumeProfilePosition {
    match value {
        "BelowValueArea" => VolumeProfilePosition::BelowValueArea,
        "InsideValueArea" => VolumeProfilePosition::InsideValueArea,
        "AboveValueArea" => VolumeProfilePosition::AboveValueArea,
        _ => VolumeProfilePosition::Unknown,
    }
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
    use super::*;

    fn state(action: MultiWindowFlowState, cvd: CvdTrend) -> StateSample {
        StateSample {
            sample_time: "2026-07-11T00:00:00Z".to_string(),
            sample_ts_ms: 1_783_584_000_000,
            input: ThreeStateInput {
                flow_state: action,
                cvd_trend: cvd,
                depth_pressure: DepthPressure::SellStrengthening,
                data_ready: true,
                execution_grade: true,
                latency_ms: Some(100),
                orderbook_age_ms: Some(100),
                price_change_60s_bps: Some(-3.0),
                price_change_300s_bps: Some(-5.0),
                price_change_600s_bps: Some(-8.0),
                vp_position: VolumeProfilePosition::InsideValueArea,
            },
        }
    }

    fn markout(sample_id: &str, raw_bps: f64) -> MicrostructureMarkoutRecord {
        MicrostructureMarkoutRecord {
            schema: crate::research::microstructure_edge::MarkoutSchema::V2,
            schema_version: "microstructure.v2".to_string(),
            feature_version: "test".to_string(),
            run_id: "test-run".to_string(),
            observation_id: format!("test-run:{sample_id}"),
            event_cluster_id: format!("test-run:cluster:{sample_id}"),
            sample_id: sample_id.to_string(),
            sample_time: "2026-07-11T00:00:00Z".to_string(),
            target_markout_time: "2026-07-11T00:10:00Z".to_string(),
            actual_markout_time: "2026-07-11T00:10:00Z".to_string(),
            markout_lag_ms: Some(0),
            horizon_sec: 600,
            raw_markout_bps: raw_bps,
            sample_type: "periodic".to_string(),
            flow_state: "ValidContinuation".to_string(),
            cvd_trend: "Down".to_string(),
            depth_pressure: "SellStrengthening".to_string(),
            research_action: "Unknown".to_string(),
            research_direction: "None".to_string(),
            research_reason: "Unknown".to_string(),
            data_confidence: "High".to_string(),
            execution_grade: true,
            vp_10m_poc: Some(100.0),
            vp_10m_position: "InsideValueArea".to_string(),
            vp_10m_delta: Some(1.0),
            market_session: "Asia".to_string(),
            volatility_60s_bps: Some(3.0),
            sample_latency_ms: Some(100),
            sample_orderbook_age_ms: Some(100),
        }
    }

    #[test]
    fn backtest_relabels_state_and_calculates_drawdown_with_payout() {
        let mut states = HashMap::new();
        states.insert(
            "a".to_string(),
            state(MultiWindowFlowState::ValidContinuation, CvdTrend::Down),
        );
        states.insert(
            "b".to_string(),
            state(MultiWindowFlowState::ValidContinuation, CvdTrend::Down),
        );
        let mut second = state(MultiWindowFlowState::ValidContinuation, CvdTrend::Down);
        second.sample_ts_ms += 600_000;
        states.insert("b".to_string(), second);
        let report = build_three_state_backtest(
            &states,
            &[markout("a", -2.0), markout("b", 2.0)],
            ThreeStateBacktestConfig {
                train_fraction: 0.5,
                ..ThreeStateBacktestConfig::default()
            },
        )
        .expect("backtest report");

        assert_eq!(report.joined_rows, 2);
        assert_eq!(report.clustered_rows, 2);
        assert_eq!(report.train.action_reports[0].expectancy_r, 0.8);
        assert_eq!(report.evaluation.action_reports[0].expectancy_r, -1.0);
        assert_eq!(report.evaluation.action_reports[0].max_drawdown_r, 1.0);
    }
}
