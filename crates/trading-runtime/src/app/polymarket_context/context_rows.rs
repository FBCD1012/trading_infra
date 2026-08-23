use super::*;
pub(super) fn merge_assets(
    assets: &mut Vec<crate::config::PolymarketAssetConfig>,
    discovered: Vec<crate::config::PolymarketAssetConfig>,
) {
    for asset in discovered {
        if let Some(existing) = assets
            .iter_mut()
            .find(|existing| existing.asset_id.trim() == asset.asset_id.trim())
        {
            *existing = asset;
        } else if !asset.asset_id.trim().is_empty() {
            assets.push(asset);
        }
    }
}

pub(super) fn is_directional_asset(asset: &crate::config::PolymarketAssetConfig) -> bool {
    asset.contract_kind == crate::config::PolymarketContractKind::Directional
        || asset.supports_direction.is_some()
}

pub(super) fn contract_is_active_at(
    asset: &crate::config::PolymarketAssetConfig,
    sample_ts_ms: i64,
) -> bool {
    let started = asset
        .contract_start_time_ms
        .is_none_or(|start| sample_ts_ms >= start);
    let not_ended = asset
        .contract_end_time_ms
        .is_none_or(|end| sample_ts_ms < end);
    started && not_ended
}

pub(super) fn join_rows(
    sample: &ResearchSampleRef,
    target_asset_ids: &[String],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    max_quote_age_ms: i64,
) -> Vec<PolymarketContextRow> {
    let quotes = snapshot
        .map(|snapshot| snapshot.quotes.as_slice())
        .unwrap_or(&[]);
    target_asset_ids
        .iter()
        .map(|asset_id| {
            let matching_quotes = quotes
                .iter()
                .filter(|quote| quote.asset_id == *asset_id)
                .collect::<Vec<_>>();
            let quote = matching_quotes
                .iter()
                .copied()
                .filter(|quote| quote.event_at_ms <= sample.sample_ts_ms)
                .max_by_key(|quote| quote.event_at_ms)
                .or_else(|| {
                    matching_quotes
                        .iter()
                        .copied()
                        .min_by_key(|quote| quote.event_at_ms)
                });
            let Some(quote) = quote else {
                return PolymarketContextRow {
                    target_asset_id: asset_id.clone(),
                    target_label: String::new(),
                    market: String::new(),
                    quote_source: String::new(),
                    join_status: "no_quote".into(),
                    quote_event_at_ms: None,
                    quote_received_at_ms: None,
                    quote_age_ms: None,
                    best_bid: None,
                    best_ask: None,
                    mid_probability: None,
                    spread: None,
                    probability_change_10s: None,
                    probability_change_30s: None,
                    supports_direction: String::new(),
                    contract_horizon_secs: None,
                    contract_end_time_ms: None,
                    contract_end_time_source: String::new(),
                    remaining_secs: None,
                    horizon_overlap: None,
                    time_bucket: String::new(),
                    probability_state: String::new(),
                    alpha_alignment: String::new(),
                    liquidity_state: String::new(),
                    combined_state: String::new(),
                };
            };
            let age_ms = sample.sample_ts_ms - quote.event_at_ms;
            let join_status = if age_ms < 0 {
                "future_quote"
            } else if age_ms > max_quote_age_ms {
                "stale_quote"
            } else {
                "matched"
            };
            let valid = join_status == "matched";
            PolymarketContextRow {
                target_asset_id: asset_id.clone(),
                target_label: quote.label.clone(),
                market: quote.market.clone(),
                quote_source: quote.source.clone(),
                join_status: join_status.into(),
                quote_event_at_ms: Some(quote.event_at_ms),
                quote_received_at_ms: Some(quote.received_at_ms),
                quote_age_ms: Some(age_ms),
                best_bid: valid.then_some(quote.best_bid).flatten(),
                best_ask: valid.then_some(quote.best_ask).flatten(),
                mid_probability: valid.then_some(quote.mid_probability).flatten(),
                spread: valid.then_some(quote.spread).flatten(),
                probability_change_10s: valid
                    .then(|| {
                        snapshot.and_then(|snapshot| {
                            probability_change_at_horizon(
                                snapshot,
                                asset_id,
                                quote.event_at_ms,
                                10_000,
                            )
                        })
                    })
                    .flatten(),
                probability_change_30s: valid
                    .then(|| {
                        snapshot.and_then(|snapshot| {
                            probability_change_at_horizon(
                                snapshot,
                                asset_id,
                                quote.event_at_ms,
                                30_000,
                            )
                        })
                    })
                    .flatten(),
                supports_direction: String::new(),
                contract_horizon_secs: None,
                contract_end_time_ms: None,
                contract_end_time_source: String::new(),
                remaining_secs: None,
                horizon_overlap: None,
                time_bucket: String::new(),
                probability_state: String::new(),
                alpha_alignment: String::new(),
                liquidity_state: String::new(),
                combined_state: String::new(),
            }
        })
        .collect()
}

pub(super) fn optional_integer(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

pub(super) fn optional_number(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.8}")).unwrap_or_default()
}
