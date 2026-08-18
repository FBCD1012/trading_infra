use super::*;

pub fn admit_future_row(
    row: &PolyTwoLegReportRow,
    identity: &Lead5mFutureIdentityV1,
) -> Result<Lead5mFutureEventV1, Lead5mFutureRejectionReasonV1> {
    use Lead5mFutureRejectionReasonV1 as Rejection;

    if row.sample_phase != "M0" {
        return Err(Rejection::NonM0);
    }
    if row.target_markout_ms <= identity.frozen_at_ms {
        return Err(Rejection::TargetNotStrictlyFuture);
    }
    if row.sample_time_ms <= identity.frozen_at_ms {
        return Err(Rejection::SignalNotStrictlyFuture);
    }
    if identity.horizon_ms <= 0 || row.window_start_ms.rem_euclid(identity.horizon_ms) != 0 {
        return Err(Rejection::InvalidWindow);
    }
    if row.target_markout_ms != row.window_start_ms.saturating_add(identity.horizon_ms) {
        return Err(Rejection::TargetMismatch);
    }
    if row.sample_time_ms < row.window_start_ms
        || row.sample_time_ms
            > row
                .window_start_ms
                .saturating_add(identity.max_capture_delay_ms)
    {
        return Err(Rejection::CaptureDelay);
    }
    if row.settlement_price_source != identity.settlement_price_source
        || row.settlement_price_protocol != identity.settlement_price_protocol
    {
        return Err(Rejection::SettlementProtocolMismatch);
    }
    if row.protocol_version != identity.protocol_version {
        return Err(Rejection::ProtocolVersionMismatch);
    }
    if row.feature_version != identity.feature_version {
        return Err(Rejection::FeatureVersionMismatch);
    }
    if !row.timely {
        return Err(Rejection::Untimely);
    }
    let actual_up = match row.outcome.as_str() {
        "FLAT" => return Err(Rejection::Flat),
        "WIN" if row.up_win => 1.0,
        "LOSS" if !row.up_win => 0.0,
        _ => return Err(Rejection::Unresolved),
    };
    let active_leg_up_probability = row
        .active_leg_up_probability
        .ok_or(Rejection::MissingActiveQuote)?;
    if !finite_inside(active_leg_up_probability, 0.0, 1.0) {
        return Err(Rejection::InvalidActiveQuote);
    }
    let active_leg_quote_age_ms = row
        .active_leg_quote_age_ms
        .ok_or(Rejection::MissingQuoteAge)?;
    if active_leg_quote_age_ms < 0 {
        return Err(Rejection::InvalidQuoteAge);
    }
    let quote_event_time_ms = row
        .sample_time_ms
        .checked_sub(active_leg_quote_age_ms)
        .ok_or(Rejection::InvalidQuoteAge)?;
    if quote_event_time_ms <= identity.frozen_at_ms {
        return Err(Rejection::QuoteNotStrictlyFuture);
    }
    if active_leg_quote_age_ms > identity.max_quote_age_ms {
        return Err(Rejection::StaleQuote);
    }
    let active_leg_spread = row.active_leg_spread.ok_or(Rejection::MissingSpread)?;
    if !active_leg_spread.is_finite() || active_leg_spread < 0.0 {
        return Err(Rejection::InvalidSpread);
    }
    if active_leg_spread > identity.max_spread {
        return Err(Rejection::WideSpread);
    }
    let raw_structural_up_probability = row
        .binance_raw_up_probability
        .ok_or(Rejection::MissingRawStructuralProbability)?;
    if !finite_inside(raw_structural_up_probability, 0.0, 1.0) {
        return Err(Rejection::InvalidRawStructuralProbability);
    }
    let remaining_volatility_bps = row
        .remaining_volatility_bps
        .ok_or(Rejection::MissingVolatility)?;
    if !remaining_volatility_bps.is_finite() || remaining_volatility_bps < 0.0 {
        return Err(Rejection::InvalidVolatility);
    }
    let session = match row.target_markout_ms.div_euclid(3_600_000).rem_euclid(24) {
        0..=7 => Lead5mFutureSessionV1::Asia,
        8..=15 => Lead5mFutureSessionV1::Europe,
        _ => Lead5mFutureSessionV1::Us,
    };
    let volatility_bucket = if remaining_volatility_bps <= identity.volatility_low_upper_bps {
        Lead5mFutureVolatilityBucketV1::Low
    } else if remaining_volatility_bps <= identity.volatility_mid_upper_bps {
        Lead5mFutureVolatilityBucketV1::Mid
    } else {
        Lead5mFutureVolatilityBucketV1::High
    };

    Ok(Lead5mFutureEventV1 {
        schema_version: "ten_minute_m0_lead5m_future_event.v1".into(),
        canonical_event_id: format!("{}:{}", row.window_start_ms, row.target_markout_ms),
        source_sample_id: row.sample_id.clone(),
        source_event_cluster_id: row.event_cluster_id.clone(),
        window_start_ms: row.window_start_ms,
        sample_time_ms: row.sample_time_ms,
        quote_event_time_ms,
        target_ms: row.target_markout_ms,
        actual_up,
        active_leg_up_probability,
        raw_structural_up_probability,
        frozen_training_rate: identity.frozen_training_rate,
        active_leg_quote_age_ms,
        active_leg_spread,
        remaining_volatility_bps,
        session,
        volatility_bucket,
        settlement_price_protocol: row.settlement_price_protocol.clone(),
        protocol_version: row.protocol_version.clone(),
        feature_version: row.feature_version.clone(),
    })
}
