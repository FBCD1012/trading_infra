use super::*;

pub fn estimate_fair_probability(
    observations: &[SettledProbabilityObservation],
    context: &FairProbabilityContext,
    decision_ts_ms: i64,
    config: FairProbabilityEstimatorConfig,
) -> ProbabilityEstimate {
    let mut eligible = observations
        .iter()
        .filter(|row| row.settled_ts_ms <= decision_ts_ms)
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.settled_ts_ms
            .cmp(&right.settled_ts_ms)
            .then_with(|| left.signal_ts_ms.cmp(&right.signal_ts_ms))
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let mut seen_clusters = HashSet::new();
    eligible.retain(|row| seen_clusters.insert(row.event_cluster_id.as_str()));

    if eligible.is_empty() {
        return ProbabilityEstimate {
            up_probability: 0.5,
            independent_samples: 0,
            effective_samples: 0.0,
            ready: false,
            backoff_level: "unavailable".into(),
        };
    }

    let global_wins = eligible.iter().filter(|row| row.up_win).count();
    let global_probability = global_wins as f64 / eligible.len() as f64;
    let levels: [(
        &str,
        fn(&SettledProbabilityObservation, &FairProbabilityContext) -> bool,
    ); 5] = [
        ("exact", exact_match),
        ("alpha_flow_cvd_depth", alpha_flow_cvd_depth_match),
        ("alpha_flow", alpha_flow_match),
        ("alpha", alpha_match),
        ("baseline", baseline_match),
    ];
    for (level, predicate) in levels {
        let matching = eligible
            .iter()
            .copied()
            .filter(|row| predicate(row, context))
            .collect::<Vec<_>>();
        if matching.len() < config.min_independent_samples.max(1) {
            continue;
        }
        let wins = matching.iter().filter(|row| row.up_win).count() as f64;
        let prior_strength = config.prior_strength.max(0.0);
        let denominator = matching.len() as f64 + prior_strength;
        let up_probability = if denominator <= f64::EPSILON {
            global_probability
        } else {
            (wins + prior_strength * global_probability) / denominator
        };
        let effective_samples = if prior_strength <= f64::EPSILON {
            matching.len() as f64
        } else {
            matching.len() as f64 * matching.len() as f64 / denominator
        };
        return ProbabilityEstimate {
            up_probability: up_probability.clamp(0.0, 1.0),
            independent_samples: matching.len(),
            effective_samples,
            ready: true,
            backoff_level: level.into(),
        };
    }

    ProbabilityEstimate {
        up_probability: global_probability,
        independent_samples: eligible.len(),
        effective_samples: eligible.len() as f64,
        ready: false,
        backoff_level: "baseline_insufficient".into(),
    }
}

pub(super) fn exact_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    alpha_flow_cvd_depth_match(row, context)
        && row.vp_position == context.vp_position
        && row.market_regime == context.market_regime
}

pub(super) fn alpha_flow_cvd_depth_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    alpha_flow_match(row, context)
        && row.cvd_trend == context.cvd_trend
        && row.depth_pressure == context.depth_pressure
}

pub(super) fn alpha_flow_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    alpha_match(row, context) && row.flow_state == context.flow_state
}

pub(super) fn alpha_match(
    row: &SettledProbabilityObservation,
    context: &FairProbabilityContext,
) -> bool {
    row.alpha_rule_id == context.alpha_rule_id
}

pub(super) fn baseline_match(
    _row: &SettledProbabilityObservation,
    _context: &FairProbabilityContext,
) -> bool {
    true
}
