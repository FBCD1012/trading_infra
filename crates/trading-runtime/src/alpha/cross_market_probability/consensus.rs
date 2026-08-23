use super::*;

pub fn normalize_binary_probability(up: f64, down: f64) -> Option<f64> {
    if !up.is_finite() || !down.is_finite() || up < 0.0 || down < 0.0 {
        return None;
    }
    let total = up + down;
    if total <= f64::EPSILON {
        return None;
    }
    Some((up / total).clamp(0.0, 1.0))
}

pub fn build_raw_ten_minute_consensus(
    directional_quotes: &[DirectionalContractQuote],
    targets: &[TargetProbabilityPoint],
    current_price: f64,
    max_spread: f64,
) -> Option<RawTenMinuteConsensus> {
    let usable = directional_quotes
        .iter()
        .filter_map(|quote| {
            if !quote.fresh
                || !quote.spread.is_finite()
                || quote.spread < 0.0
                || quote.spread > max_spread
                || quote.remaining_secs <= 0
            {
                return None;
            }
            let normalized =
                normalize_binary_probability(quote.up_probability, quote.down_probability)?;
            let overlap = quote.remaining_secs.clamp(0, 600) as f64 / 600.0;
            let horizon = quote.horizon_secs.max(1) as f64;
            let horizon_alignment = 1.0 - (horizon - 600.0).abs() / horizon.max(600.0);
            let weight = overlap * horizon_alignment.max(0.10);
            (weight > 0.0).then_some((quote, normalized, weight))
        })
        .collect::<Vec<_>>();
    let total_weight = usable.iter().map(|(_, _, weight)| weight).sum::<f64>();
    if total_weight <= f64::EPSILON {
        return None;
    }
    let raw_up_probability = usable
        .iter()
        .map(|(_, probability, weight)| probability * weight)
        .sum::<f64>()
        / total_weight;
    let probability_change_10s =
        weighted_optional_change(&usable, |quote| quote.probability_change_10s);
    let probability_change_30s =
        weighted_optional_change(&usable, |quote| quote.probability_change_30s);

    let mut terminal_targets = targets
        .iter()
        .filter(|point| {
            matches!(
                point.kind,
                TargetProbabilityKind::TerminalAbove | TargetProbabilityKind::TerminalBelow
            ) && valid_target(point)
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut touch_targets = targets
        .iter()
        .filter(|point| point.kind == TargetProbabilityKind::Touch && valid_target(point))
        .cloned()
        .collect::<Vec<_>>();
    terminal_targets.sort_by(|left, right| left.strike_price.total_cmp(&right.strike_price));
    touch_targets.sort_by(|left, right| left.strike_price.total_cmp(&right.strike_price));
    let terminal_ladder_monotone = terminal_ladder_is_monotone(&terminal_targets);
    let nearest_upper_target_probability = terminal_targets
        .iter()
        .filter(|point| {
            point.kind == TargetProbabilityKind::TerminalAbove && point.strike_price > current_price
        })
        .min_by(|left, right| left.strike_price.total_cmp(&right.strike_price))
        .map(|point| point.yes_probability);
    let nearest_lower_target_probability = terminal_targets
        .iter()
        .filter(|point| {
            point.kind == TargetProbabilityKind::TerminalBelow && point.strike_price < current_price
        })
        .max_by(|left, right| left.strike_price.total_cmp(&right.strike_price))
        .map(|point| point.yes_probability);

    Some(RawTenMinuteConsensus {
        raw_up_probability: raw_up_probability.clamp(0.0, 1.0),
        probability_change_10s,
        probability_change_30s,
        quality: ProbabilityQuality {
            fresh: true,
            horizon_aligned: usable.iter().any(|(quote, _, _)| {
                matches!(quote.horizon_secs, 300 | 600 | 900) && quote.remaining_secs <= 900
            }),
            binary_closed: true,
            spread_acceptable: true,
            near_expiry_locked: usable
                .iter()
                .all(|(quote, _, _)| quote.remaining_secs <= 60),
        },
        terminal_targets,
        touch_targets,
        terminal_ladder_monotone,
        nearest_upper_target_probability,
        nearest_lower_target_probability,
    })
}

pub fn calibrate_market_consensus(
    raw_up_probability: f64,
    observations: &[ConsensusCalibrationObservation],
    decision_ts_ms: i64,
    config: ConsensusCalibrationConfig,
) -> MarketConsensusEstimate {
    let half_width = config.probability_bin_width.clamp(0.001, 1.0) / 2.0;
    let mut eligible = observations
        .iter()
        .filter(|row| row.settled_ts_ms <= decision_ts_ms)
        .filter(|row| row.raw_up_probability.is_finite())
        .filter(|row| (row.raw_up_probability - raw_up_probability).abs() <= half_width)
        .collect::<Vec<_>>();
    eligible.sort_by(|left, right| {
        left.settled_ts_ms
            .cmp(&right.settled_ts_ms)
            .then_with(|| left.event_cluster_id.cmp(&right.event_cluster_id))
    });
    let mut clusters = HashSet::new();
    eligible.retain(|row| clusters.insert(row.event_cluster_id.as_str()));
    if eligible.len() < config.min_independent_samples.max(1) {
        return MarketConsensusEstimate {
            raw_up_probability,
            calibrated_up_probability: raw_up_probability,
            independent_samples: eligible.len(),
            ready: false,
        };
    }
    let wins = eligible.iter().filter(|row| row.up_win).count() as f64;
    let prior_strength = config.prior_strength.max(0.0);
    let calibrated =
        (wins + prior_strength * raw_up_probability) / (eligible.len() as f64 + prior_strength);
    MarketConsensusEstimate {
        raw_up_probability,
        calibrated_up_probability: calibrated.clamp(0.0, 1.0),
        independent_samples: eligible.len(),
        ready: true,
    }
}

pub(super) fn weighted_optional_change(
    usable: &[(&DirectionalContractQuote, f64, f64)],
    value: impl Fn(&DirectionalContractQuote) -> Option<f64>,
) -> Option<f64> {
    let available = usable
        .iter()
        .filter_map(|(quote, _, weight)| value(quote).map(|change| (change, *weight)))
        .collect::<Vec<_>>();
    let weight = available.iter().map(|(_, weight)| weight).sum::<f64>();
    (weight > f64::EPSILON).then(|| {
        available
            .iter()
            .map(|(change, weight)| change * weight)
            .sum::<f64>()
            / weight
    })
}

pub(super) fn valid_target(point: &TargetProbabilityPoint) -> bool {
    point.strike_price.is_finite()
        && point.strike_price > 0.0
        && point.yes_probability.is_finite()
        && (0.0..=1.0).contains(&point.yes_probability)
        && point.remaining_secs > 0
}

pub(super) fn terminal_ladder_is_monotone(points: &[TargetProbabilityPoint]) -> bool {
    for kind in [
        TargetProbabilityKind::TerminalAbove,
        TargetProbabilityKind::TerminalBelow,
    ] {
        let selected = points
            .iter()
            .filter(|point| point.kind == kind)
            .collect::<Vec<_>>();
        for pair in selected.windows(2) {
            let monotone = match kind {
                TargetProbabilityKind::TerminalAbove => {
                    pair[0].yes_probability >= pair[1].yes_probability
                }
                TargetProbabilityKind::TerminalBelow => {
                    pair[0].yes_probability <= pair[1].yes_probability
                }
                TargetProbabilityKind::Touch => true,
            };
            if !monotone {
                return false;
            }
        }
    }
    true
}
