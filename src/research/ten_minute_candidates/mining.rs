use std::collections::BTreeMap;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use crate::{
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_SECS, STANDARD_WIN_R},
    research::ten_minute_candidates::{
        calibration::{MarketSession, market_session},
        features::{
            CandidateFeature, CandidateObservation, CandidatePredicate, FeatureValue,
            FrozenFeatureBins, NumericBucket, predicates_for_observation, stable_hash,
        },
    },
};

const CANDIDATE_SCHEMA_VERSION: &str = "ten-minute-candidate.v2";
const BLOCK_MS: i64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy)]
pub struct CandidateWindowConfig {
    pub max_interaction_order: usize,
    pub max_candidates: usize,
    pub min_samples: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TenMinuteCandidateSignature {
    pub schema_version: String,
    pub feature_version: String,
    pub protocol_hash: String,
    pub bin_hash: String,
    pub direction: CandidateDirection,
    pub predicates: Vec<CandidatePredicate>,
    pub horizon_secs: u64,
    pub payout_r: f64,
}

impl TenMinuteCandidateSignature {
    pub fn canonical(&self) -> String {
        let predicates = self
            .predicates
            .iter()
            .map(CandidatePredicate::canonical)
            .collect::<Vec<_>>()
            .join("&");
        format!(
            "{}|{}|{}|{}|{:?}|{}|{}|{:.8}",
            self.schema_version,
            self.feature_version,
            self.protocol_hash,
            self.bin_hash,
            self.direction,
            predicates,
            self.horizon_secs,
            self.payout_r
        )
    }

    pub fn condition_hash(&self) -> String {
        stable_hash(&self.canonical())
    }

    pub fn family_hash(&self) -> String {
        let features = self
            .predicates
            .iter()
            .map(|predicate| format!("{:?}", predicate.feature))
            .collect::<Vec<_>>()
            .join("&");
        stable_hash(&format!(
            "{}|{}|{}|{}|{:?}|{}|{}|{:.8}",
            self.schema_version,
            self.feature_version,
            self.protocol_hash,
            self.bin_hash,
            self.direction,
            features,
            self.horizon_secs,
            self.payout_r
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateBlockEvidence {
    pub block_start_ms: i64,
    pub samples: usize,
    pub wins: usize,
    pub condition_payoff_sum_r: f64,
    pub phase_baseline_samples: usize,
    pub phase_baseline_wins: usize,
    pub phase_baseline_payoff_sum_r: f64,
    pub phase_edge_eligible: bool,
    pub regime_baseline_samples: usize,
    pub regime_baseline_wins: usize,
    pub regime_baseline_payoff_sum_r: f64,
    pub regime_edge_eligible: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateWindowMetric {
    pub signature: TenMinuteCandidateSignature,
    pub samples: usize,
    pub wins: usize,
    pub condition_ev_r: f64,
    pub phase_baseline_samples: usize,
    pub phase_baseline_wins: usize,
    pub phase_baseline_ev_r: Option<f64>,
    pub edge_vs_phase_r: Option<f64>,
    pub phase_p_value: Option<f64>,
    pub phase_fdr_q_value: Option<f64>,
    pub regime_baseline_samples: usize,
    pub regime_baseline_wins: usize,
    pub regime_baseline_ev_r: Option<f64>,
    pub edge_vs_regime_r: Option<f64>,
    pub regime_p_value: Option<f64>,
    pub regime_fdr_q_value: Option<f64>,
    pub blocks: Vec<CandidateBlockEvidence>,
}

#[derive(Debug, Clone)]
struct EventResult {
    target_markout_ms: i64,
    sample_minute: String,
    market_session: MarketSession,
    remaining_volatility_bucket: Option<NumericBucket>,
    up_win: bool,
    flat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BaselineStratum {
    features: Vec<CandidateFeature>,
    sample_minute: String,
    market_session: Option<MarketSession>,
    remaining_volatility_bucket: Option<NumericBucket>,
}

#[derive(Default)]
struct CandidateAccumulator {
    signature: Option<TenMinuteCandidateSignature>,
    events: BTreeMap<String, EventResult>,
}

pub fn build_candidate_window_metrics(
    observations: &[CandidateObservation],
    bins: &FrozenFeatureBins,
    protocol_hash: &str,
    config: CandidateWindowConfig,
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<Vec<CandidateWindowMetric>> {
    ensure!(window_end_ms > window_start_ms, "candidate window is empty");
    ensure!(
        (1..=3).contains(&config.max_interaction_order),
        "max interaction order must be between one and three"
    );
    ensure!(config.max_candidates > 0, "max candidates must be positive");

    let mut eligible = observations
        .iter()
        .filter(|observation| {
            observation.sample_time_ms >= window_start_ms
                && observation.sample_time_ms < window_end_ms
                && observation.sample_time_ms > bins.calibrated_through_ms
        })
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.sample_time_ms
            .cmp(&right.sample_time_ms)
            .then_with(|| left.sample_id.cmp(&right.sample_id))
    });
    let mut accumulators = BTreeMap::<String, CandidateAccumulator>::new();
    for observation in &eligible {
        let predicates = predicates_for_observation(observation, bins);
        let sample_minute = observation_sample_minute(observation).unwrap_or("unknown");
        let remaining_volatility_bucket =
            observation_numeric_bucket(observation, bins, CandidateFeature::RemainingVolatilityBps);
        for order in 1..=config.max_interaction_order.min(predicates.len()) {
            for combination in predicate_combinations(&predicates, order) {
                for direction in [CandidateDirection::Up, CandidateDirection::Down] {
                    let signature = TenMinuteCandidateSignature {
                        schema_version: CANDIDATE_SCHEMA_VERSION.to_string(),
                        feature_version: bins.feature_version.clone(),
                        protocol_hash: protocol_hash.to_string(),
                        bin_hash: bins.bin_hash.clone(),
                        direction,
                        predicates: combination.clone(),
                        horizon_secs: SETTLEMENT_HORIZON_SECS,
                        payout_r: STANDARD_WIN_R,
                    };
                    let hash = signature.condition_hash();
                    let accumulator = accumulators.entry(hash).or_default();
                    accumulator.signature.get_or_insert(signature);
                    accumulator
                        .events
                        .entry(observation.event_cluster_id.clone())
                        .or_insert(EventResult {
                            target_markout_ms: observation.target_markout_ms,
                            sample_minute: sample_minute.to_string(),
                            market_session: market_session(observation.sample_time_ms),
                            remaining_volatility_bucket,
                            up_win: observation.up_win,
                            flat: observation.flat,
                        });
                    ensure!(
                        accumulators.len() <= config.max_candidates,
                        "candidate capacity exceeded during generation: generated={} capacity={}",
                        accumulators.len(),
                        config.max_candidates
                    );
                }
            }
        }
    }

    let mut phase_baseline_cache =
        BTreeMap::<BaselineStratum, BTreeMap<String, EventResult>>::new();
    let mut regime_baseline_cache =
        BTreeMap::<BaselineStratum, BTreeMap<String, EventResult>>::new();
    let mut metrics = Vec::new();
    for accumulator in accumulators.into_values() {
        let Some(signature) = accumulator.signature else {
            continue;
        };
        if accumulator.events.len() < config.min_samples {
            continue;
        }
        let mut required_features = signature
            .predicates
            .iter()
            .map(|predicate| predicate.feature)
            .collect::<Vec<_>>();
        required_features.sort();
        required_features.dedup();
        let phase_baseline_events = matched_control_events(
            &eligible,
            bins,
            &required_features,
            &accumulator.events,
            &mut phase_baseline_cache,
            false,
        );
        let regime_baseline_events = matched_control_events(
            &eligible,
            bins,
            &required_features,
            &accumulator.events,
            &mut regime_baseline_cache,
            true,
        );
        let samples = accumulator.events.len();
        let wins = directional_wins(accumulator.events.values(), signature.direction);
        let phase_baseline_samples = phase_baseline_events.len();
        let phase_baseline_wins =
            directional_wins(phase_baseline_events.values(), signature.direction);
        let regime_baseline_samples = regime_baseline_events.len();
        let regime_baseline_wins =
            directional_wins(regime_baseline_events.values(), signature.direction);
        let condition_ev_r = expectancy_from_counts(samples, wins);
        let phase_available = phase_baseline_samples == samples && samples > 0;
        let phase_baseline_ev_r = phase_available
            .then(|| expectancy_from_counts(phase_baseline_samples, phase_baseline_wins));
        let edge_vs_phase_r = phase_baseline_ev_r.map(|value| condition_ev_r - value);
        let phase_p_value = phase_available.then(|| {
            fisher_exact_upper_tail(samples, wins, phase_baseline_samples, phase_baseline_wins)
        });
        let regime_available = regime_baseline_samples == samples && samples > 0;
        let regime_baseline_ev_r = regime_available
            .then(|| expectancy_from_counts(regime_baseline_samples, regime_baseline_wins));
        let edge_vs_regime_r = regime_baseline_ev_r.map(|value| condition_ev_r - value);
        let regime_p_value = regime_available.then(|| {
            fisher_exact_upper_tail(samples, wins, regime_baseline_samples, regime_baseline_wins)
        });
        let blocks = block_evidence(
            accumulator.events.values(),
            phase_baseline_events.values(),
            regime_baseline_events.values(),
            signature.direction,
            phase_available,
            regime_available,
        );
        metrics.push(CandidateWindowMetric {
            signature,
            samples,
            wins,
            condition_ev_r,
            phase_baseline_samples,
            phase_baseline_wins,
            phase_baseline_ev_r,
            edge_vs_phase_r,
            phase_p_value,
            phase_fdr_q_value: None,
            regime_baseline_samples,
            regime_baseline_wins,
            regime_baseline_ev_r,
            edge_vs_regime_r,
            regime_p_value,
            regime_fdr_q_value: None,
            blocks,
        });
    }

    ensure!(
        metrics.len() <= config.max_candidates,
        "candidate capacity exceeded: tested={} capacity={}",
        metrics.len(),
        config.max_candidates
    );
    let phase_adjusted = benjamini_yekutieli(
        &metrics
            .iter()
            .map(|metric| metric.phase_p_value.unwrap_or(1.0))
            .collect::<Vec<_>>(),
    );
    let regime_adjusted = benjamini_yekutieli(
        &metrics
            .iter()
            .map(|metric| metric.regime_p_value.unwrap_or(1.0))
            .collect::<Vec<_>>(),
    );
    for ((metric, phase_q), regime_q) in metrics.iter_mut().zip(phase_adjusted).zip(regime_adjusted)
    {
        metric.phase_fdr_q_value = metric.phase_p_value.map(|_| phase_q);
        metric.regime_fdr_q_value = metric.regime_p_value.map(|_| regime_q);
    }
    metrics.sort_by(|left, right| {
        left.regime_fdr_q_value
            .unwrap_or(1.0)
            .total_cmp(&right.regime_fdr_q_value.unwrap_or(1.0))
            .then_with(|| {
                right
                    .edge_vs_regime_r
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&left.edge_vs_regime_r.unwrap_or(f64::NEG_INFINITY))
            })
            .then_with(|| right.samples.cmp(&left.samples))
            .then_with(|| {
                left.signature
                    .condition_hash()
                    .cmp(&right.signature.condition_hash())
            })
    });
    Ok(metrics)
}

pub fn benjamini_yekutieli(p_values: &[f64]) -> Vec<f64> {
    if p_values.is_empty() {
        return Vec::new();
    }
    let mut ranked = p_values
        .iter()
        .enumerate()
        .map(|(index, value)| (index, value.clamp(0.0, 1.0)))
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| left.1.total_cmp(&right.1).then(left.0.cmp(&right.0)));
    let total = ranked.len() as f64;
    let dependence_factor = (1..=ranked.len())
        .map(|rank| 1.0 / rank as f64)
        .sum::<f64>();
    let mut adjusted = vec![1.0; ranked.len()];
    let mut running = 1.0_f64;
    for rank_index in (0..ranked.len()).rev() {
        let (original_index, p_value) = ranked[rank_index];
        let rank = (rank_index + 1) as f64;
        running = running.min((p_value * total * dependence_factor / rank).min(1.0));
        adjusted[original_index] = running;
    }
    adjusted
}

fn predicate_combinations(
    predicates: &[CandidatePredicate],
    order: usize,
) -> Vec<Vec<CandidatePredicate>> {
    fn recurse(
        predicates: &[CandidatePredicate],
        order: usize,
        start: usize,
        current: &mut Vec<CandidatePredicate>,
        output: &mut Vec<Vec<CandidatePredicate>>,
    ) {
        if current.len() == order {
            output.push(current.clone());
            return;
        }
        for index in start..predicates.len() {
            current.push(predicates[index].clone());
            recurse(predicates, order, index + 1, current, output);
            current.pop();
        }
    }

    let mut output = Vec::new();
    recurse(predicates, order, 0, &mut Vec::new(), &mut output);
    output
}

fn availability_matched_events(
    observations: &[&CandidateObservation],
    bins: &FrozenFeatureBins,
    stratum: &BaselineStratum,
) -> BTreeMap<String, EventResult> {
    let mut events = BTreeMap::new();
    for observation in observations {
        let sample_minute_matches = observation_sample_minute(observation)
            .is_some_and(|sample_minute| sample_minute == stratum.sample_minute.as_str());
        let session_matches = stratum
            .market_session
            .is_none_or(|session| market_session(observation.sample_time_ms) == session);
        let volatility_matches = stratum.remaining_volatility_bucket.is_none_or(|bucket| {
            observation_numeric_bucket(observation, bins, CandidateFeature::RemainingVolatilityBps)
                == Some(bucket)
        });
        if sample_minute_matches
            && session_matches
            && volatility_matches
            && stratum
                .features
                .iter()
                .all(|feature| observation.values.contains_key(feature))
        {
            events
                .entry(observation.event_cluster_id.clone())
                .or_insert(EventResult {
                    target_markout_ms: observation.target_markout_ms,
                    sample_minute: stratum.sample_minute.clone(),
                    market_session: market_session(observation.sample_time_ms),
                    remaining_volatility_bucket: stratum.remaining_volatility_bucket,
                    up_win: observation.up_win,
                    flat: observation.flat,
                });
        }
    }
    events
}

fn matched_control_events(
    observations: &[&CandidateObservation],
    bins: &FrozenFeatureBins,
    required_features: &[CandidateFeature],
    condition_events: &BTreeMap<String, EventResult>,
    cache: &mut BTreeMap<BaselineStratum, BTreeMap<String, EventResult>>,
    match_regime: bool,
) -> BTreeMap<String, EventResult> {
    let mut conditions = condition_events.iter().collect::<Vec<_>>();
    conditions.sort_by(|left, right| {
        left.1
            .target_markout_ms
            .cmp(&right.1.target_markout_ms)
            .then_with(|| left.0.cmp(right.0))
    });
    let mut selected = std::collections::BTreeSet::new();
    let mut controls = BTreeMap::new();
    for (_, condition) in conditions {
        let stratum = BaselineStratum {
            features: required_features.to_vec(),
            sample_minute: condition.sample_minute.clone(),
            market_session: match_regime.then_some(condition.market_session),
            remaining_volatility_bucket: if match_regime {
                condition.remaining_volatility_bucket
            } else {
                None
            },
        };
        let pool = cache
            .entry(stratum.clone())
            .or_insert_with(|| availability_matched_events(observations, bins, &stratum));
        let control = pool
            .iter()
            .filter(|(event_id, _)| {
                !condition_events.contains_key(*event_id) && !selected.contains(*event_id)
            })
            .min_by(|left, right| {
                left.1
                    .target_markout_ms
                    .abs_diff(condition.target_markout_ms)
                    .cmp(
                        &right
                            .1
                            .target_markout_ms
                            .abs_diff(condition.target_markout_ms),
                    )
                    .then_with(|| left.0.cmp(right.0))
            });
        if let Some((event_id, result)) = control {
            selected.insert(event_id.clone());
            controls.insert(event_id.clone(), result.clone());
        }
    }
    controls
}

fn observation_sample_minute(observation: &CandidateObservation) -> Option<&str> {
    match observation.values.get(&CandidateFeature::SampleMinute) {
        Some(FeatureValue::Category(value)) => Some(value.as_str()),
        _ => None,
    }
}

fn observation_numeric_bucket(
    observation: &CandidateObservation,
    bins: &FrozenFeatureBins,
    feature: CandidateFeature,
) -> Option<NumericBucket> {
    let FeatureValue::Numeric(value) = observation.values.get(&feature)? else {
        return None;
    };
    let boundaries = bins.numeric.get(&feature)?;
    Some(numeric_bucket(*value, boundaries))
}

fn numeric_bucket(value: f64, boundaries: &super::features::NumericTertile) -> NumericBucket {
    if value <= boundaries.low_upper {
        NumericBucket::Low
    } else if value <= boundaries.mid_upper {
        NumericBucket::Mid
    } else {
        NumericBucket::High
    }
}

fn directional_wins<'a>(
    events: impl Iterator<Item = &'a EventResult>,
    direction: CandidateDirection,
) -> usize {
    events
        .filter(|event| match direction {
            CandidateDirection::Up => !event.flat && event.up_win,
            CandidateDirection::Down => !event.flat && !event.up_win,
        })
        .count()
}

fn expectancy_from_counts(samples: usize, wins: usize) -> f64 {
    if samples == 0 {
        return 0.0;
    }
    let payoff = EventContractPayoff::standard();
    let losses = samples.saturating_sub(wins);
    (wins as f64 * payoff.realized_r(EventOutcome::Win)
        + losses as f64 * payoff.realized_r(EventOutcome::Loss))
        / samples as f64
}

fn block_evidence<'a>(
    condition_events: impl Iterator<Item = &'a EventResult>,
    phase_baseline_events: impl Iterator<Item = &'a EventResult>,
    regime_baseline_events: impl Iterator<Item = &'a EventResult>,
    direction: CandidateDirection,
    phase_edge_eligible: bool,
    regime_edge_eligible: bool,
) -> Vec<CandidateBlockEvidence> {
    let payoff = EventContractPayoff::standard();
    let mut blocks = BTreeMap::<i64, CandidateBlockEvidence>::new();
    for event in condition_events {
        let block_start_ms = event.target_markout_ms.div_euclid(BLOCK_MS) * BLOCK_MS;
        let won = match direction {
            CandidateDirection::Up => !event.flat && event.up_win,
            CandidateDirection::Down => !event.flat && !event.up_win,
        };
        let result = payoff.realized_r(if won {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        });
        let block = blocks
            .entry(block_start_ms)
            .or_insert(CandidateBlockEvidence {
                block_start_ms,
                samples: 0,
                wins: 0,
                condition_payoff_sum_r: 0.0,
                phase_baseline_samples: 0,
                phase_baseline_wins: 0,
                phase_baseline_payoff_sum_r: 0.0,
                phase_edge_eligible,
                regime_baseline_samples: 0,
                regime_baseline_wins: 0,
                regime_baseline_payoff_sum_r: 0.0,
                regime_edge_eligible,
            });
        block.samples += 1;
        block.wins += usize::from(won);
        block.condition_payoff_sum_r += result;
    }
    for event in phase_baseline_events {
        let block_start_ms = event.target_markout_ms.div_euclid(BLOCK_MS) * BLOCK_MS;
        let won = match direction {
            CandidateDirection::Up => !event.flat && event.up_win,
            CandidateDirection::Down => !event.flat && !event.up_win,
        };
        let result = payoff.realized_r(if won {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        });
        let block = blocks
            .entry(block_start_ms)
            .or_insert(CandidateBlockEvidence {
                block_start_ms,
                samples: 0,
                wins: 0,
                condition_payoff_sum_r: 0.0,
                phase_baseline_samples: 0,
                phase_baseline_wins: 0,
                phase_baseline_payoff_sum_r: 0.0,
                phase_edge_eligible,
                regime_baseline_samples: 0,
                regime_baseline_wins: 0,
                regime_baseline_payoff_sum_r: 0.0,
                regime_edge_eligible,
            });
        block.phase_baseline_samples += 1;
        block.phase_baseline_wins += usize::from(won);
        block.phase_baseline_payoff_sum_r += result;
    }
    for event in regime_baseline_events {
        let block_start_ms = event.target_markout_ms.div_euclid(BLOCK_MS) * BLOCK_MS;
        let won = match direction {
            CandidateDirection::Up => !event.flat && event.up_win,
            CandidateDirection::Down => !event.flat && !event.up_win,
        };
        let result = payoff.realized_r(if won {
            EventOutcome::Win
        } else {
            EventOutcome::Loss
        });
        let block = blocks
            .entry(block_start_ms)
            .or_insert(CandidateBlockEvidence {
                block_start_ms,
                samples: 0,
                wins: 0,
                condition_payoff_sum_r: 0.0,
                phase_baseline_samples: 0,
                phase_baseline_wins: 0,
                phase_baseline_payoff_sum_r: 0.0,
                phase_edge_eligible,
                regime_baseline_samples: 0,
                regime_baseline_wins: 0,
                regime_baseline_payoff_sum_r: 0.0,
                regime_edge_eligible,
            });
        block.regime_baseline_samples += 1;
        block.regime_baseline_wins += usize::from(won);
        block.regime_baseline_payoff_sum_r += result;
    }
    blocks.into_values().collect()
}

fn fisher_exact_upper_tail(
    condition_samples: usize,
    condition_wins: usize,
    baseline_samples: usize,
    baseline_wins: usize,
) -> f64 {
    let total_samples = condition_samples + baseline_samples;
    let total_wins = condition_wins + baseline_wins;
    if condition_samples == 0 || baseline_samples == 0 || total_wins == 0 {
        return 1.0;
    }
    let max_wins = condition_samples.min(total_wins);
    let min_wins = condition_samples.saturating_sub(total_samples.saturating_sub(total_wins));
    if condition_wins < min_wins || condition_wins > max_wins {
        return 1.0;
    }
    let denominator = log_binomial_coefficient(total_samples, condition_samples);
    (condition_wins..=max_wins)
        .map(|wins| {
            let losses = condition_samples - wins;
            (log_binomial_coefficient(total_wins, wins)
                + log_binomial_coefficient(total_samples - total_wins, losses)
                - denominator)
                .exp()
        })
        .sum::<f64>()
        .clamp(0.0, 1.0)
}

fn log_binomial_coefficient(samples: usize, successes: usize) -> f64 {
    let successes = successes.min(samples.saturating_sub(successes));
    (1..=successes)
        .map(|offset| ((samples - successes + offset) as f64).ln() - (offset as f64).ln())
        .sum()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::research::ten_minute_candidates::{
        features::{
            CandidateFeature, CandidateObservation, FeatureValue, FrozenFeatureBins, NumericTertile,
        },
        mining::{
            CandidateDirection, CandidateWindowConfig, benjamini_yekutieli,
            build_candidate_window_metrics,
        },
    };

    fn bins() -> FrozenFeatureBins {
        FrozenFeatureBins {
            schema_version: "ten-minute-candidate-bins.v2".to_string(),
            feature_version: "tmp-candidate-v1".to_string(),
            calibrated_through_ms: -1,
            calibration_events: 10,
            numeric: BTreeMap::from([
                (
                    CandidateFeature::ZToStrike,
                    NumericTertile {
                        low_upper: 0.0,
                        mid_upper: 1.0,
                    },
                ),
                (
                    CandidateFeature::MicropriceOffsetBps,
                    NumericTertile {
                        low_upper: 0.0,
                        mid_upper: 1.0,
                    },
                ),
                (
                    CandidateFeature::RemainingVolatilityBps,
                    NumericTertile {
                        low_upper: 20.0,
                        mid_upper: 40.0,
                    },
                ),
            ]),
            profile: Default::default(),
            bin_hash: "bins-v1".to_string(),
        }
    }

    fn observation(
        sample: &str,
        event: &str,
        time_ms: i64,
        up_win: bool,
        z: f64,
        microprice: Option<f64>,
    ) -> CandidateObservation {
        let mut values = BTreeMap::from([
            (
                CandidateFeature::SampleMinute,
                FeatureValue::Category("M0".to_string()),
            ),
            (CandidateFeature::ZToStrike, FeatureValue::Numeric(z)),
            (
                CandidateFeature::RemainingVolatilityBps,
                FeatureValue::Numeric(30.0),
            ),
        ]);
        if let Some(value) = microprice {
            values.insert(
                CandidateFeature::MicropriceOffsetBps,
                FeatureValue::Numeric(value),
            );
        }
        CandidateObservation {
            sample_id: sample.to_string(),
            event_cluster_id: event.to_string(),
            sample_time_ms: time_ms,
            target_markout_ms: time_ms + 600_000,
            up_win,
            flat: false,
            values,
        }
    }

    #[test]
    fn candidate_metrics_deduplicate_events_and_generate_both_directions() {
        let rows = vec![
            observation("s1", "e1", 0, true, -1.0, None),
            observation("s1-dup", "e1", 30_000, true, -1.0, None),
            observation("s2", "e2", 600_000, false, -0.5, None),
            observation("s3", "e3", 1_200_000, true, 2.0, None),
        ];
        let metrics = build_candidate_window_metrics(
            &rows,
            &bins(),
            "protocol-v2",
            CandidateWindowConfig {
                max_interaction_order: 2,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            2_000_000,
        )
        .expect("metrics");

        assert!(
            metrics
                .iter()
                .all(|metric| metric.signature.predicates.len() <= 2)
        );
        let low_up = metrics
            .iter()
            .find(|metric| {
                metric.signature.direction == CandidateDirection::Up
                    && metric.signature.predicates.len() == 1
                    && metric.signature.predicates[0].feature == CandidateFeature::ZToStrike
                    && metric.signature.predicates[0]
                        .numeric_bucket
                        .is_some_and(|bucket| format!("{bucket:?}") == "Low")
            })
            .expect("low up");
        assert_eq!(low_up.samples, 2);
        assert_eq!(low_up.wins, 1);
        assert!((low_up.condition_ev_r + 0.1).abs() < 1e-12);
        assert!(metrics.iter().any(|metric| {
            metric.signature.direction == CandidateDirection::Down
                && metric.signature.predicates == low_up.signature.predicates
        }));
    }

    #[test]
    fn baseline_matches_candidate_feature_availability() {
        let rows = vec![
            observation("s1", "e1", 0, true, -1.0, Some(-1.0)),
            observation("s2", "e2", 600_000, false, 2.0, Some(2.0)),
            observation("s3", "e3", 1_200_000, false, 2.0, None),
        ];
        let metrics = build_candidate_window_metrics(
            &rows,
            &bins(),
            "protocol-v2",
            CandidateWindowConfig {
                max_interaction_order: 1,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            2_000_000,
        )
        .expect("metrics");
        let microprice_low_up = metrics
            .iter()
            .find(|metric| {
                metric.signature.direction == CandidateDirection::Up
                    && metric.signature.predicates.len() == 1
                    && metric.signature.predicates[0].feature
                        == CandidateFeature::MicropriceOffsetBps
            })
            .expect("microprice candidate");

        assert_eq!(microprice_low_up.samples, 1);
        assert_eq!(microprice_low_up.phase_baseline_samples, 1);
        assert_eq!(microprice_low_up.phase_baseline_ev_r, Some(-1.0));
        assert_eq!(microprice_low_up.edge_vs_phase_r, Some(1.8));
    }

    #[test]
    fn sample_phase_interaction_uses_controls_from_the_same_phase() {
        let mut condition = observation("s1", "e1", 0, true, -1.0, None);
        condition.values.insert(
            CandidateFeature::SampleMinute,
            FeatureValue::Category("M8".to_string()),
        );
        let wrong_phase = observation("s2", "e2", 600_000, false, 2.0, None);
        let mut matched_control = observation("s3", "e3", 1_200_000, false, 2.0, None);
        matched_control.values.insert(
            CandidateFeature::SampleMinute,
            FeatureValue::Category("M8".to_string()),
        );

        let metrics = build_candidate_window_metrics(
            &[condition, wrong_phase, matched_control],
            &bins(),
            "protocol-v2",
            CandidateWindowConfig {
                max_interaction_order: 2,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            2_000_000,
        )
        .expect("metrics");
        let candidate = metrics
            .iter()
            .find(|metric| {
                metric.signature.direction == CandidateDirection::Up
                    && metric.signature.predicates.len() == 2
                    && metric
                        .signature
                        .predicates
                        .iter()
                        .any(|predicate| predicate.feature == CandidateFeature::SampleMinute)
                    && metric
                        .signature
                        .predicates
                        .iter()
                        .any(|predicate| predicate.feature == CandidateFeature::ZToStrike)
                    && metric.samples == 1
            })
            .expect("phase interaction");

        assert_eq!(candidate.phase_baseline_samples, 1);
        assert_eq!(candidate.phase_baseline_wins, 0);
    }

    #[test]
    fn regime_baseline_matches_session_and_remaining_volatility_bucket() {
        let mut condition = observation("s1", "e1", 0, true, -1.0, None);
        condition.values.insert(
            CandidateFeature::RemainingVolatilityBps,
            FeatureValue::Numeric(50.0),
        );
        let mut wrong_regime = observation("s2", "e2", 8 * 3_600_000, false, 2.0, None);
        wrong_regime.values.insert(
            CandidateFeature::RemainingVolatilityBps,
            FeatureValue::Numeric(10.0),
        );
        let mut matched_regime = observation("s3", "e3", 24 * 3_600_000, true, 2.0, None);
        matched_regime.values.insert(
            CandidateFeature::RemainingVolatilityBps,
            FeatureValue::Numeric(50.0),
        );

        let metrics = build_candidate_window_metrics(
            &[condition, wrong_regime, matched_regime],
            &bins(),
            "protocol-v4",
            CandidateWindowConfig {
                max_interaction_order: 1,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            25 * 3_600_000,
        )
        .expect("metrics");
        let candidate = metrics
            .iter()
            .find(|metric| {
                metric.signature.direction == CandidateDirection::Up
                    && metric.signature.predicates.len() == 1
                    && metric.signature.predicates[0].feature == CandidateFeature::ZToStrike
                    && metric.signature.predicates[0].numeric_bucket
                        == Some(
                            crate::research::ten_minute_candidates::features::NumericBucket::Low,
                        )
            })
            .expect("low-z candidate");

        assert_eq!(candidate.phase_baseline_samples, 1);
        assert_eq!(candidate.phase_baseline_wins, 0);
        assert_eq!(candidate.regime_baseline_samples, 1);
        assert_eq!(candidate.regime_baseline_wins, 1);
        assert_eq!(candidate.edge_vs_phase_r, Some(1.8));
        assert_eq!(candidate.edge_vs_regime_r, Some(0.0));
    }

    #[test]
    fn missing_controls_are_none_instead_of_zero_edge() {
        let metrics = build_candidate_window_metrics(
            &[observation("s1", "e1", 0, true, -1.0, None)],
            &bins(),
            "protocol-v4",
            CandidateWindowConfig {
                max_interaction_order: 1,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            600_000,
        )
        .expect("metrics");
        let candidate = metrics
            .iter()
            .find(|metric| {
                metric.signature.direction == CandidateDirection::Up
                    && metric.signature.predicates.len() == 1
                    && metric.signature.predicates[0].feature == CandidateFeature::ZToStrike
            })
            .expect("candidate");

        assert_eq!(candidate.phase_baseline_ev_r, None);
        assert_eq!(candidate.edge_vs_phase_r, None);
        assert_eq!(candidate.phase_fdr_q_value, None);
        assert_eq!(candidate.regime_baseline_ev_r, None);
        assert_eq!(candidate.edge_vs_regime_r, None);
        assert_eq!(candidate.regime_fdr_q_value, None);
    }

    #[test]
    fn every_candidate_uses_controls_from_its_actual_trigger_phase() {
        let mut condition = observation("s1", "e1", 480_000, true, -1.0, None);
        condition.values.insert(
            CandidateFeature::SampleMinute,
            FeatureValue::Category("M8".to_string()),
        );
        let wrong_phase = observation("s2", "e2", 600_000, true, 2.0, None);
        let mut matched_control = observation("s3", "e3", 1_680_000, false, 2.0, None);
        matched_control.values.insert(
            CandidateFeature::SampleMinute,
            FeatureValue::Category("M8".to_string()),
        );

        let metrics = build_candidate_window_metrics(
            &[condition, wrong_phase, matched_control],
            &bins(),
            "protocol-v2",
            CandidateWindowConfig {
                max_interaction_order: 1,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            2_000_000,
        )
        .expect("metrics");
        let candidate = metrics
            .iter()
            .find(|metric| {
                metric.signature.direction == CandidateDirection::Up
                    && metric.signature.predicates.len() == 1
                    && metric.signature.predicates[0].feature == CandidateFeature::ZToStrike
                    && metric.samples == 1
            })
            .expect("z candidate");

        assert_eq!(candidate.phase_baseline_samples, 1);
        assert_eq!(candidate.phase_baseline_wins, 0);
    }

    #[test]
    fn flat_event_is_a_loss_for_both_directions() {
        let mut flat = observation("flat", "flat-event", 0, false, -1.0, None);
        flat.flat = true;
        let rows = vec![
            flat,
            observation("control", "control-event", 600_000, true, 2.0, None),
        ];

        let metrics = build_candidate_window_metrics(
            &rows,
            &bins(),
            "protocol-v2",
            CandidateWindowConfig {
                max_interaction_order: 1,
                max_candidates: 100,
                min_samples: 1,
            },
            0,
            2_000_000,
        )
        .expect("metrics");
        let low = metrics
            .iter()
            .filter(|metric| {
                metric.signature.predicates.len() == 1
                    && metric.signature.predicates[0].feature == CandidateFeature::ZToStrike
                    && metric.signature.predicates[0].numeric_bucket
                        == Some(
                            crate::research::ten_minute_candidates::features::NumericBucket::Low,
                        )
            })
            .collect::<Vec<_>>();
        assert_eq!(low.len(), 2);
        assert!(low.iter().all(|metric| metric.wins == 0));
        assert!(low.iter().all(|metric| metric.condition_ev_r == -1.0));
    }

    #[test]
    fn candidate_capacity_rejects_the_whole_window_instead_of_ranking_out_losers() {
        let rows = vec![
            observation("s1", "e1", 0, true, -1.0, None),
            observation("s2", "e2", 600_000, false, 2.0, None),
        ];
        let error = build_candidate_window_metrics(
            &rows,
            &bins(),
            "protocol-v2",
            CandidateWindowConfig {
                max_interaction_order: 2,
                max_candidates: 1,
                min_samples: 1,
            },
            0,
            2_000_000,
        )
        .expect_err("candidate overflow must reject the window");

        assert!(error.to_string().contains("candidate capacity"));
    }

    #[test]
    fn benjamini_yekutieli_is_monotone_and_accounts_for_dependence() {
        let adjusted = benjamini_yekutieli(&[0.01, 0.04, 0.03]);
        assert!((adjusted[0] - 0.055).abs() < 1e-12);
        assert!((adjusted[1] - (0.04 * 11.0 / 6.0)).abs() < 1e-12);
        assert!((adjusted[2] - (0.04 * 11.0 / 6.0)).abs() < 1e-12);
    }
}
