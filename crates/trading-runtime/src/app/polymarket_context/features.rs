use super::*;
pub(super) fn build_ten_minute_cross_market_features(
    assets: &[crate::config::PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    as_of_ms: i64,
    target_settlement_ms: i64,
    max_quote_age_ms: i64,
) -> TenMinuteCrossMarketFeaturesV1 {
    let mut features = TenMinuteCrossMarketFeaturesV1 {
        generated_at_ms: as_of_ms,
        blockers: Vec::new(),
        ..Default::default()
    };
    let Some(snapshot) = snapshot else {
        features
            .blockers
            .push("cross_market_snapshot_unavailable".into());
        return features;
    };
    let mut groups = BTreeMap::<(String, i64), Vec<&crate::config::PolymarketAssetConfig>>::new();
    for asset in assets.iter().filter(|asset| {
        contract_is_active_at(asset, as_of_ms)
            && asset.supports_direction.is_some()
            && asset.contract_end_time_ms.is_some()
    }) {
        groups
            .entry((
                asset.market_key.clone(),
                asset.contract_end_time_ms.expect("filtered contract end"),
            ))
            .or_default()
            .push(asset);
    }
    let selected = groups
        .into_iter()
        .filter(|(_, assets)| {
            assets
                .iter()
                .any(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))
                && assets
                    .iter()
                    .any(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short))
        })
        .min_by_key(|((_, end_ms), _)| end_ms.saturating_sub(target_settlement_ms).abs());
    let Some(((market_key, contract_end_ms), selected_assets)) = selected else {
        features
            .blockers
            .push("cross_market_directional_pair_unavailable".into());
        return features;
    };
    let up_asset = selected_assets
        .iter()
        .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))
        .copied()
        .expect("selected pair has up asset");
    let down_asset = selected_assets
        .iter()
        .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short))
        .copied()
        .expect("selected pair has down asset");
    let alignment_ms = contract_end_ms.saturating_sub(target_settlement_ms);
    let expected_start_ms = target_settlement_ms.saturating_sub(600_000);
    let contract_start_ms = up_asset.contract_start_time_ms;
    features.source_market_key = market_key;
    features.source_contract_horizon_secs = up_asset.contract_horizon_secs;
    features.source_contract_start_time_ms = contract_start_ms;
    features.source_contract_end_time_ms = Some(contract_end_ms);
    features.window_start_alignment_ms =
        contract_start_ms.map(|start_ms| start_ms.saturating_sub(expected_start_ms));
    features.settlement_alignment_ms = Some(alignment_ms);
    features.remaining_secs = Some(contract_end_ms.saturating_sub(as_of_ms).div_euclid(1_000));
    if alignment_ms.abs() > 1_000 {
        features
            .blockers
            .push("cross_market_horizon_mismatch".into());
    }
    if down_asset.contract_start_time_ms != contract_start_ms {
        features
            .blockers
            .push("cross_market_pair_start_mismatch".into());
    }
    match features.window_start_alignment_ms {
        Some(start_alignment_ms) if start_alignment_ms.abs() > 1_000 => features
            .blockers
            .push("cross_market_window_start_mismatch".into()),
        None => features
            .blockers
            .push("cross_market_contract_start_missing".into()),
        Some(_) => {}
    }

    let up_quote = latest_as_of_quote(snapshot, &up_asset.asset_id, as_of_ms);
    let down_quote = latest_as_of_quote(snapshot, &down_asset.asset_id, as_of_ms);
    let up_age = up_quote.map(|quote| as_of_ms.saturating_sub(quote.event_at_ms));
    let down_age = down_quote.map(|quote| as_of_ms.saturating_sub(quote.event_at_ms));
    features.quote_age_ms = up_age.into_iter().chain(down_age).max();
    if up_quote.is_none() || down_quote.is_none() {
        features
            .blockers
            .push("cross_market_asof_quote_missing".into());
    }
    if features
        .quote_age_ms
        .is_some_and(|age_ms| age_ms < 0 || age_ms > max_quote_age_ms)
    {
        features.blockers.push("cross_market_quote_stale".into());
    }
    let quotes_fresh = features
        .quote_age_ms
        .is_some_and(|age_ms| age_ms >= 0 && age_ms <= max_quote_age_ms);
    let up_probability = up_quote.and_then(|quote| valid_probability(quote.mid_probability));
    let down_probability = down_quote.and_then(|quote| valid_probability(quote.mid_probability));
    if up_probability.is_none() || down_probability.is_none() {
        features
            .blockers
            .push("cross_market_probability_missing".into());
    }
    if let (Some(up), Some(down)) = (up_probability, down_probability) {
        let closure = up + down;
        if (closure - 1.0).abs() > MAX_BINARY_PROBABILITY_CLOSURE_GAP {
            features
                .blockers
                .push("cross_market_probability_not_closed".into());
        } else if quotes_fresh && closure > f64::EPSILON {
            features.market_up_probability = Some(up / closure);
            features.spread = up_quote
                .and_then(|quote| quote.spread)
                .into_iter()
                .chain(down_quote.and_then(|quote| quote.spread))
                .filter(|spread| spread.is_finite() && *spread >= 0.0)
                .max_by(f64::total_cmp);
            if let Some(up_quote) = up_quote {
                features.probability_change_10s = probability_change_at_horizon(
                    snapshot,
                    &up_asset.asset_id,
                    up_quote.event_at_ms,
                    10_000,
                );
                features.probability_change_30s = probability_change_at_horizon(
                    snapshot,
                    &up_asset.asset_id,
                    up_quote.event_at_ms,
                    30_000,
                );
            }
        }
    }
    features.blockers.sort();
    features.blockers.dedup();
    features.ready = features.blockers.is_empty() && features.market_up_probability.is_some();
    features
}

fn latest_as_of_quote<'a>(
    snapshot: &'a LatestQuoteSnapshotV1,
    asset_id: &str,
    as_of_ms: i64,
) -> Option<&'a crate::app::polymarket_probability::LatestQuoteV1> {
    snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms <= as_of_ms)
        .max_by_key(|quote| quote.event_at_ms)
}

pub(super) fn valid_probability(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
}
