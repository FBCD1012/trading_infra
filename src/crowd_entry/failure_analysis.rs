use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::crowd_entry::monte_carlo::MONTE_CARLO_VERSION;
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row, initialize_csv};

pub const FAILURE_ANALYSIS_VERSION: &str = "crowd_entry_failure_analysis.v1";
const ANALYSIS_SAMPLE_HEADER: &str = "schema_version,settlement_id,signal_ts_ms,target_ts_ms,timely,simulation_version,raw_p_up,final_p_up,event_up,features_json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailureFeatureSnapshotV1 {
    pub absorption: f64,
    pub oi_change_pct: Option<f64>,
    pub price_change_60s_bps: Option<f64>,
    pub short_flow_net_qty: f64,
    pub long_flow_net_qty: f64,
    pub bid_change_pct_30s: Option<f64>,
    pub ask_change_pct_30s: Option<f64>,
    pub remaining_volatility_bps: f64,
    pub previous_settlement_target_ts_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityAnalysisSampleV1 {
    pub settlement_id: String,
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
    pub timely: bool,
    pub simulation_version: String,
    pub raw_p_up: f64,
    pub final_p_up: f64,
    pub event_up: Option<bool>,
    pub features: FailureFeatureSnapshotV1,
}

impl ProbabilityAnalysisSampleV1 {
    pub fn failed(&self) -> Option<bool> {
        if !self.timely
            || self.simulation_version != MONTE_CARLO_VERSION
            || self.event_up.is_none()
            || !valid_probability(self.final_p_up)
            || (self.final_p_up - 0.5).abs() <= 1e-12
        {
            return None;
        }
        Some((self.final_p_up > 0.5) != self.event_up?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FailurePatternIdV1 {
    HighAbsorption,
    FlowPriceConflict,
    OiDecline,
    DepthAgainstPrediction,
    FlowReversal,
    HighConfidenceLowVolatility,
    RapidRearm,
    HighAbsorptionAndOiDecline,
    FlowPriceConflictAndDepthAgainst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FailurePatternStatusV1 {
    Insufficient,
    Candidate,
    InitiallyConfirmed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailurePatternStatsV1 {
    pub pattern_id: FailurePatternIdV1,
    pub sample_count: usize,
    pub failure_count: usize,
    pub failure_rate: f64,
    pub baseline_failure_rate: f64,
    pub failure_rate_lift: f64,
    pub confidence_interval_low: f64,
    pub confidence_interval_high: f64,
    pub independent_window_count: usize,
    pub status: FailurePatternStatusV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailurePatternReportV1 {
    pub version: String,
    pub eligible_sample_count: usize,
    pub baseline_failure_count: usize,
    pub baseline_failure_rate: f64,
    pub patterns: Vec<FailurePatternStatsV1>,
}

#[derive(Debug)]
pub struct ProbabilityAnalysisStoreV1 {
    samples_path: PathBuf,
    report_path: PathBuf,
    samples: Vec<ProbabilityAnalysisSampleV1>,
    settlement_ids: HashSet<String>,
    report: FailurePatternReportV1,
}

impl ProbabilityAnalysisStoreV1 {
    pub fn open(
        samples_path: impl AsRef<Path>,
        report_path: impl AsRef<Path>,
    ) -> anyhow::Result<Self> {
        let samples_path = samples_path.as_ref().to_path_buf();
        let report_path = report_path.as_ref().to_path_buf();
        initialize_csv(
            &samples_path,
            ANALYSIS_SAMPLE_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        let samples = load_samples(&samples_path)?;
        let settlement_ids = samples
            .iter()
            .map(|sample| sample.settlement_id.clone())
            .collect();
        let report = analyze_failure_patterns(&samples);
        persist_report(&report_path, &report)?;
        Ok(Self {
            samples_path,
            report_path,
            samples,
            settlement_ids,
            report,
        })
    }

    pub fn append(&mut self, sample: ProbabilityAnalysisSampleV1) -> anyhow::Result<bool> {
        if self.settlement_ids.contains(&sample.settlement_id) {
            return Ok(false);
        }
        let fields = sample_fields(&sample)?;
        append_csv_row(
            &self.samples_path,
            ANALYSIS_SAMPLE_HEADER,
            &fields,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        )?;
        self.settlement_ids.insert(sample.settlement_id.clone());
        self.samples.push(sample);
        self.samples.sort_by_key(|sample| sample.target_ts_ms);
        self.report = analyze_failure_patterns(&self.samples);
        persist_report(&self.report_path, &self.report)?;
        Ok(true)
    }

    pub fn samples(&self) -> &[ProbabilityAnalysisSampleV1] {
        &self.samples
    }

    pub fn report(&self) -> &FailurePatternReportV1 {
        &self.report
    }
}

pub fn analyze_failure_patterns(samples: &[ProbabilityAnalysisSampleV1]) -> FailurePatternReportV1 {
    let eligible = samples
        .iter()
        .filter_map(|sample| sample.failed().map(|failed| (sample, failed)))
        .collect::<Vec<_>>();
    let baseline_failure_count = eligible.iter().filter(|(_, failed)| *failed).count();
    let baseline_failure_rate = ratio(baseline_failure_count, eligible.len());
    let patterns = all_patterns()
        .into_iter()
        .map(|pattern_id| pattern_stats(pattern_id, &eligible, baseline_failure_rate))
        .collect();
    FailurePatternReportV1 {
        version: FAILURE_ANALYSIS_VERSION.to_owned(),
        eligible_sample_count: eligible.len(),
        baseline_failure_count,
        baseline_failure_rate,
        patterns,
    }
}

pub fn matched_patterns(sample: &ProbabilityAnalysisSampleV1) -> Vec<FailurePatternIdV1> {
    all_patterns()
        .into_iter()
        .filter(|pattern| matches_pattern(*pattern, sample))
        .collect()
}

fn pattern_stats(
    pattern_id: FailurePatternIdV1,
    eligible: &[(&ProbabilityAnalysisSampleV1, bool)],
    baseline_failure_rate: f64,
) -> FailurePatternStatsV1 {
    let matching = eligible
        .iter()
        .filter(|(sample, _)| matches_pattern(pattern_id, sample))
        .copied()
        .collect::<Vec<_>>();
    let sample_count = matching.len();
    let failure_count = matching.iter().filter(|(_, failed)| *failed).count();
    let failure_rate = ratio(failure_count, sample_count);
    let (confidence_interval_low, confidence_interval_high) =
        wilson_interval(failure_count, sample_count);
    let independent_window_count = matching
        .iter()
        .map(|(sample, _)| sample.target_ts_ms.div_euclid(7_200_000))
        .collect::<HashSet<_>>()
        .len();
    let status = if sample_count < 20 || failure_count < 5 {
        FailurePatternStatusV1::Insufficient
    } else if sample_count >= 50
        && independent_window_count >= 3
        && confidence_interval_low > baseline_failure_rate
    {
        FailurePatternStatusV1::InitiallyConfirmed
    } else {
        FailurePatternStatusV1::Candidate
    };
    FailurePatternStatsV1 {
        pattern_id,
        sample_count,
        failure_count,
        failure_rate,
        baseline_failure_rate,
        failure_rate_lift: failure_rate - baseline_failure_rate,
        confidence_interval_low,
        confidence_interval_high,
        independent_window_count,
        status,
    }
}

fn matches_pattern(pattern: FailurePatternIdV1, sample: &ProbabilityAnalysisSampleV1) -> bool {
    let features = &sample.features;
    let high_absorption = features.absorption >= 0.85;
    let oi_decline = features.oi_change_pct.is_some_and(|value| value < 0.0);
    let flow_price_conflict = features.price_change_60s_bps.is_some_and(|price| {
        price.abs() >= 0.5
            && features.short_flow_net_qty.abs() > 1e-9
            && price.signum() != features.short_flow_net_qty.signum()
    });
    let predicted_up = sample.final_p_up > 0.5;
    let depth_against = if predicted_up {
        features.bid_change_pct_30s.is_some_and(|value| value < 0.0)
            || features.ask_change_pct_30s.is_some_and(|value| value > 0.0)
    } else {
        features.ask_change_pct_30s.is_some_and(|value| value < 0.0)
            || features.bid_change_pct_30s.is_some_and(|value| value > 0.0)
    };
    let flow_reversal = features.short_flow_net_qty.abs() > 1e-9
        && features.long_flow_net_qty.abs() > 1e-9
        && features.short_flow_net_qty.signum() != features.long_flow_net_qty.signum();
    let high_confidence_low_volatility = sample.final_p_up.max(1.0 - sample.final_p_up) >= 0.65
        && features.remaining_volatility_bps <= 5.0;
    let rapid_rearm = features
        .previous_settlement_target_ts_ms
        .is_some_and(|previous| {
            let gap = sample.signal_ts_ms - previous;
            (0..60_000).contains(&gap)
        });
    match pattern {
        FailurePatternIdV1::HighAbsorption => high_absorption,
        FailurePatternIdV1::FlowPriceConflict => flow_price_conflict,
        FailurePatternIdV1::OiDecline => oi_decline,
        FailurePatternIdV1::DepthAgainstPrediction => depth_against,
        FailurePatternIdV1::FlowReversal => flow_reversal,
        FailurePatternIdV1::HighConfidenceLowVolatility => high_confidence_low_volatility,
        FailurePatternIdV1::RapidRearm => rapid_rearm,
        FailurePatternIdV1::HighAbsorptionAndOiDecline => high_absorption && oi_decline,
        FailurePatternIdV1::FlowPriceConflictAndDepthAgainst => {
            flow_price_conflict && depth_against
        }
    }
}

fn all_patterns() -> [FailurePatternIdV1; 9] {
    [
        FailurePatternIdV1::HighAbsorption,
        FailurePatternIdV1::FlowPriceConflict,
        FailurePatternIdV1::OiDecline,
        FailurePatternIdV1::DepthAgainstPrediction,
        FailurePatternIdV1::FlowReversal,
        FailurePatternIdV1::HighConfidenceLowVolatility,
        FailurePatternIdV1::RapidRearm,
        FailurePatternIdV1::HighAbsorptionAndOiDecline,
        FailurePatternIdV1::FlowPriceConflictAndDepthAgainst,
    ]
}

fn wilson_interval(successes: usize, total: usize) -> (f64, f64) {
    if total == 0 {
        return (0.0, 0.0);
    }
    let z = 1.959_963_984_540_054;
    let n = total as f64;
    let p = successes as f64 / n;
    let denominator = 1.0 + z * z / n;
    let center = (p + z * z / (2.0 * n)) / denominator;
    let margin = z * ((p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt()) / denominator;
    ((center - margin).max(0.0), (center + margin).min(1.0))
}

fn ratio(numerator: usize, denominator: usize) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn sample_fields(sample: &ProbabilityAnalysisSampleV1) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        FAILURE_ANALYSIS_VERSION.to_owned(),
        sample.settlement_id.clone(),
        sample.signal_ts_ms.to_string(),
        sample.target_ts_ms.to_string(),
        sample.timely.to_string(),
        sample.simulation_version.clone(),
        sample.raw_p_up.to_string(),
        sample.final_p_up.to_string(),
        sample
            .event_up
            .map(|value| value.to_string())
            .unwrap_or_default(),
        serde_json::to_string(&sample.features)?,
    ])
}

fn load_samples(path: &Path) -> anyhow::Result<Vec<ProbabilityAnalysisSampleV1>> {
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(Vec::new());
    };
    let headers = trading_infra::storage::csv::parse_line(&header);
    let index = |name: &str| {
        headers
            .iter()
            .position(|field| field == name)
            .ok_or_else(|| anyhow::anyhow!("analysis CSV missing {name}"))
    };
    let settlement_id = index("settlement_id")?;
    let signal_ts_ms = index("signal_ts_ms")?;
    let target_ts_ms = index("target_ts_ms")?;
    let timely = index("timely")?;
    let simulation_version = index("simulation_version")?;
    let raw_p_up = index("raw_p_up")?;
    let final_p_up = index("final_p_up")?;
    let event_up = index("event_up")?;
    let features_json = index("features_json")?;
    let mut samples = Vec::new();
    let mut seen = HashSet::new();
    for line in lines {
        let fields = trading_infra::storage::csv::parse_line(&line?);
        let field = |position: usize| {
            fields
                .get(position)
                .map(String::as_str)
                .ok_or_else(|| anyhow::anyhow!("analysis CSV row is truncated"))
        };
        let id = field(settlement_id)?.to_owned();
        if !seen.insert(id.clone()) {
            continue;
        }
        samples.push(ProbabilityAnalysisSampleV1 {
            settlement_id: id,
            signal_ts_ms: field(signal_ts_ms)?.parse()?,
            target_ts_ms: field(target_ts_ms)?.parse()?,
            timely: field(timely)?.parse()?,
            simulation_version: field(simulation_version)?.to_owned(),
            raw_p_up: field(raw_p_up)?.parse()?,
            final_p_up: field(final_p_up)?.parse()?,
            event_up: match field(event_up)? {
                "" => None,
                value => Some(value.parse()?),
            },
            features: serde_json::from_str(field(features_json)?)?,
        });
    }
    samples.sort_by_key(|sample| sample.target_ts_ms);
    Ok(samples)
}

fn persist_report(path: &Path, report: &FailurePatternReportV1) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create failure report directory {}", parent.display()))?;
    }
    let mut temporary = path.as_os_str().to_os_string();
    temporary.push(format!(".tmp-{}", std::process::id()));
    let temporary = PathBuf::from(temporary);
    fs::write(&temporary, serde_json::to_vec_pretty(report)?)
        .with_context(|| format!("write failure report {}", temporary.display()))?;
    fs::rename(&temporary, path)
        .with_context(|| format!("publish failure report {}", path.display()))?;
    Ok(())
}
