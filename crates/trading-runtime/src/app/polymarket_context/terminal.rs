use super::*;
pub(super) fn format_terminal_horizon(
    assets: &[crate::config::PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    horizon_secs: u64,
    now_ms: i64,
    max_quote_age_ms: i64,
) -> String {
    let active_assets = assets
        .iter()
        .filter(|asset| {
            is_directional_asset(asset)
                && asset.contract_horizon_secs == Some(horizon_secs)
                && contract_is_active_at(asset, now_ms)
        })
        .collect::<Vec<_>>();
    let remaining_secs = active_assets
        .iter()
        .filter_map(|asset| asset.contract_end_time_ms)
        .map(|end_ms| end_ms.saturating_sub(now_ms).div_euclid(1_000).max(0))
        .min();
    let Some(contract_assets) = select_terminal_contract_pair(&active_assets) else {
        return format!(
            "{} 合约错期 ({})",
            format_contract_horizon(horizon_secs),
            format_remaining_time(remaining_secs),
        );
    };
    let up = terminal_quote_for_direction(
        &contract_assets,
        snapshot,
        PolymarketSignalDirection::Long,
        now_ms,
    );
    let down = terminal_quote_for_direction(
        &contract_assets,
        snapshot,
        PolymarketSignalDirection::Short,
        now_ms,
    );
    let ranking = classify_terminal_probability_ranking(up, down, max_quote_age_ms);
    if let (Some((most_direction, most_probability)), Some((least_direction, least_probability))) =
        (ranking.most_likely, ranking.least_likely)
    {
        return format!(
            "{} {most_direction} {} > {least_direction} {} ({})",
            format_contract_horizon(horizon_secs),
            format_probability(Some(most_probability)),
            format_probability(Some(least_probability)),
            format_remaining_time(remaining_secs),
        );
    }
    let unavailable = match ranking.constraint {
        "报价陈旧" => format!("报价陈旧 age={}", format_terminal_age(ranking.age_ms)),
        constraint => format!("{}:{constraint}", ranking.state),
    };
    format!(
        "{} {unavailable} ({})",
        format_contract_horizon(horizon_secs),
        format_remaining_time(remaining_secs),
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TerminalProbabilityRanking {
    pub(super) most_likely: Option<(&'static str, f64)>,
    pub(super) least_likely: Option<(&'static str, f64)>,
    pub(super) age_ms: Option<i64>,
    pub(super) state: &'static str,
    pub(super) constraint: &'static str,
}

pub(super) fn classify_terminal_probability_ranking(
    up: Option<(f64, i64)>,
    down: Option<(f64, i64)>,
    max_quote_age_ms: i64,
) -> TerminalProbabilityRanking {
    let age_ms = up
        .map(|(_, age_ms)| age_ms)
        .into_iter()
        .chain(down.map(|(_, age_ms)| age_ms))
        .max();
    let (Some((up_probability, _)), Some((down_probability, _))) = (up, down) else {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "等待报价",
            constraint: if up.is_none() && down.is_none() {
                "双边缺失"
            } else {
                "单边缺失"
            },
        };
    };
    if age_ms.is_none_or(|age_ms| age_ms > max_quote_age_ms) {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "陈旧",
            constraint: "报价陈旧",
        };
    }
    if (up_probability + down_probability - 1.0).abs() > MAX_BINARY_PROBABILITY_CLOSURE_GAP {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "实时",
            constraint: "概率不闭合",
        };
    }
    if (up_probability - down_probability).abs() <= MIN_TERMINAL_PROBABILITY_RANK_GAP {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "实时",
            constraint: "概率持平",
        };
    }
    let (most_likely, least_likely) = if up_probability >= down_probability {
        (("Up", up_probability), ("Down", down_probability))
    } else {
        (("Down", down_probability), ("Up", up_probability))
    };
    TerminalProbabilityRanking {
        most_likely: Some(most_likely),
        least_likely: Some(least_likely),
        age_ms,
        state: "实时",
        constraint: "通过",
    }
}

pub(super) fn select_terminal_contract_pair<'a>(
    active_assets: &[&'a crate::config::PolymarketAssetConfig],
) -> Option<Vec<&'a crate::config::PolymarketAssetConfig>> {
    active_assets
        .iter()
        .filter(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))
        .filter_map(|up| {
            let down = active_assets.iter().find(|down| {
                down.supports_direction == Some(PolymarketSignalDirection::Short)
                    && down.contract_start_time_ms == up.contract_start_time_ms
                    && down.contract_end_time_ms == up.contract_end_time_ms
            })?;
            Some((
                up.contract_start_time_ms.unwrap_or(i64::MIN),
                vec![*up, *down],
            ))
        })
        .max_by_key(|(start_time_ms, _)| *start_time_ms)
        .map(|(_, pair)| pair)
}

fn terminal_quote_for_direction(
    active_assets: &[&crate::config::PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    direction: PolymarketSignalDirection,
    now_ms: i64,
) -> Option<(f64, i64)> {
    let snapshot = snapshot?;
    active_assets
        .iter()
        .filter(|asset| asset.supports_direction == Some(direction))
        .flat_map(|asset| {
            snapshot
                .quotes
                .iter()
                .filter(move |quote| quote.asset_id == asset.asset_id)
        })
        .filter(|quote| quote.event_at_ms <= now_ms)
        .filter_map(|quote| {
            quote
                .mid_probability
                .filter(|probability| probability.is_finite() && (0.0..=1.0).contains(probability))
                .map(|probability| (quote.event_at_ms, probability))
        })
        .max_by_key(|(event_at_ms, _)| *event_at_ms)
        .map(|(event_at_ms, probability)| (probability, now_ms.saturating_sub(event_at_ms)))
}

fn format_contract_horizon(horizon_secs: u64) -> String {
    if horizon_secs.is_multiple_of(60) {
        format!("{}m", horizon_secs / 60)
    } else {
        format!("{horizon_secs}s")
    }
}

fn format_probability(probability: Option<f64>) -> String {
    probability
        .map(|probability| format!("{:.1}%", probability * 100.0))
        .unwrap_or_else(|| "--".into())
}

fn format_terminal_age(age_ms: Option<i64>) -> String {
    match age_ms {
        Some(age_ms) if age_ms < 1_000 => format!("{age_ms}ms"),
        Some(age_ms) => format!("{:.1}s", age_ms as f64 / 1_000.0),
        None => "--".into(),
    }
}

pub(super) fn format_remaining_time(remaining_secs: Option<i64>) -> String {
    remaining_secs
        .map(|remaining_secs| format!("{}m{}s", remaining_secs / 60, remaining_secs % 60))
        .unwrap_or_else(|| "--".into())
}
