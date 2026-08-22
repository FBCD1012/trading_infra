use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn sample_fields(
    run_id: &str,
    sample_id: &str,
    event_cluster_id: &str,
    phase: SamplePhase,
    sample_time_ms: i64,
    strike_price: f64,
    current_price: f64,
    intermediate_price: Option<f64>,
    pair: &PolyTwoLegPairV1,
    channels: &ProbabilityChannelSnapshot,
    pricing_context: Option<&TenMinutePricingContextV1>,
) -> anyhow::Result<Vec<String>> {
    let mut fields = vec![
        SAMPLE_SCHEMA_VERSION.into(),
        run_id.into(),
        sample_id.into(),
        event_cluster_id.into(),
        phase_label(phase).into(),
        timestamp(sample_time_ms),
        timestamp(pair.protocol.window_start_ms),
        timestamp(pair.protocol.settlement_ms),
        format!("{strike_price:.8}"),
        format!("{current_price:.8}"),
        format_optional(intermediate_price),
    ];
    append_leg_fields(
        &mut fields,
        pair.first_leg_contract.as_ref(),
        pair.first_leg_status,
        pair.first_leg_quote.as_ref(),
    );
    append_leg_fields(
        &mut fields,
        pair.second_leg_contract.as_ref(),
        pair.second_leg_status,
        pair.second_leg_quote.as_ref(),
    );
    fields.extend([
        active_leg_ready(pair, phase).to_string(),
        (pair.first_leg_contract.is_some() && pair.second_leg_contract.is_some()).to_string(),
        format_optional(channels.poly_path_up_probability),
        channels.poly_path_ready.to_string(),
        channels.poly_backoff_level.clone(),
        format_optional(channels.binance_raw_up_probability),
        format_optional(channels.binance_fair_up_probability),
        channels.binance_ready.to_string(),
        format_optional(channels.fused_up_probability),
        format_optional(channels.fused_uncertainty),
        channels.fused_ready.to_string(),
        channels.fused_backoff_level.clone(),
        PROTOCOL_VERSION.into(),
        FEATURE_VERSION.into(),
        channels.markov_model_version.clone(),
        channels.binance_model_version.clone(),
        channels.fusion_model_version.clone(),
        channels.blockers.join(";"),
        pair.blockers.join(";"),
        format_optional(active_leg_quote(pair, phase).map(|quote| quote.up_probability)),
        format_optional(pricing_context.and_then(|context| context.base.z_to_strike)),
        active_leg_quote(pair, phase)
            .map(|quote| quote.quote_age_ms.to_string())
            .unwrap_or_default(),
        format_optional(active_leg_quote(pair, phase).map(|quote| quote.spread)),
        format_optional(pricing_context.and_then(|context| context.base.remaining_volatility_bps)),
        format_optional(
            pricing_context.and_then(|context| context.cross_market.probability_change_10s),
        ),
        format_optional(
            pricing_context.and_then(|context| context.cross_market.probability_change_30s),
        ),
        pricing_context
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
        serde_json::to_string(pair)?,
    ]);
    Ok(fields)
}

fn append_leg_fields(
    fields: &mut Vec<String>,
    identity: Option<&DirectionalContractIdentity>,
    status: LegStatus,
    quote: Option<&AsOfDirectionalQuote>,
) {
    fields.extend([
        identity
            .map(|identity| identity.market_key.clone())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.contract_start_ms.to_string())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.contract_end_ms.to_string())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.up_asset_id.clone())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.down_asset_id.clone())
            .unwrap_or_default(),
        format!("{status:?}"),
        quote
            .map(|quote| quote.quote_event_ms.to_string())
            .unwrap_or_default(),
        quote
            .map(|quote| quote.received_ms.to_string())
            .unwrap_or_default(),
        quote
            .map(|quote| quote.quote_age_ms.to_string())
            .unwrap_or_default(),
        quote
            .map(|quote| format!("{:.8}", quote.up_probability))
            .unwrap_or_default(),
        quote
            .map(|quote| format!("{:.8}", quote.down_probability))
            .unwrap_or_default(),
        quote
            .map(|quote| format!("{:.8}", quote.spread))
            .unwrap_or_default(),
    ]);
}

#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn markout_fields(
    pending: &PendingPolyTwoLegSample,
    actual_ms: i64,
    lag_ms: i64,
    timely: bool,
    settlement_price: f64,
    up_win: Option<bool>,
    outcome: &str,
    up_result_r: Option<f64>,
) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        MARKOUT_SCHEMA_VERSION.into(),
        settlement_id(pending),
        pending.run_id.clone(),
        pending.sample_id.clone(),
        pending.event_cluster_id.clone(),
        phase_label(pending.phase).into(),
        timestamp(pending.sample_time_ms),
        timestamp(pending.target_settlement_ms),
        timestamp(actual_ms),
        "AggTradeLast".into(),
        SETTLEMENT_PRICE_PROTOCOL.into(),
        lag_ms.to_string(),
        timely.to_string(),
        format!("{:.8}", pending.strike_price),
        format!("{settlement_price:.8}"),
        up_win.map(|value| value.to_string()).unwrap_or_default(),
        outcome.into(),
        up_result_r
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        format!("{:.8}", pending.entry_price),
        format!(
            "{:.6}",
            log_return_bps(pending.entry_price, settlement_price)
        ),
        format!(
            "{:.6}",
            log_return_bps(pending.entry_price, pending.best_price)
        ),
        format!(
            "{:.6}",
            log_return_bps(pending.entry_price, pending.worst_price)
        ),
        format_optional(pending.intermediate_price),
        format_optional(pending.probability_channels.poly_path_up_probability),
        pending.probability_channels.poly_path_ready.to_string(),
        pending.probability_channels.poly_backoff_level.clone(),
        format_optional(pending.probability_channels.binance_raw_up_probability),
        format_optional(pending.probability_channels.binance_fair_up_probability),
        pending.probability_channels.binance_ready.to_string(),
        format_optional(pending.probability_channels.fused_up_probability),
        format_optional(pending.probability_channels.fused_uncertainty),
        pending.probability_channels.fused_ready.to_string(),
        pending.probability_channels.fused_backoff_level.clone(),
        pending.probability_channels.markov_model_version.clone(),
        pending.probability_channels.binance_model_version.clone(),
        pending.probability_channels.fusion_model_version.clone(),
        pending.probability_channels.blockers.join(";"),
        PROTOCOL_VERSION.into(),
        FEATURE_VERSION.into(),
        format_optional(
            active_leg_quote(&pending.pair, pending.phase).map(|quote| quote.up_probability),
        ),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.base.z_to_strike),
        ),
        active_leg_quote(&pending.pair, pending.phase)
            .map(|quote| quote.quote_age_ms.to_string())
            .unwrap_or_default(),
        format_optional(active_leg_quote(&pending.pair, pending.phase).map(|quote| quote.spread)),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.base.remaining_volatility_bps),
        ),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.cross_market.probability_change_10s),
        ),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.cross_market.probability_change_30s),
        ),
        pending
            .pricing_context
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
        serde_json::to_string(&pending.pair)?,
    ])
}
