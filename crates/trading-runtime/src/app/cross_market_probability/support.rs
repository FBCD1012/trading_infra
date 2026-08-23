use super::*;

pub(super) fn is_independent_signal(
    last_signal_ts_ms: Option<i64>,
    signal_ts_ms: i64,
    horizon_secs: u64,
) -> bool {
    let Some(last_signal_ts_ms) = last_signal_ts_ms else {
        return true;
    };
    signal_ts_ms.saturating_sub(last_signal_ts_ms)
        >= i64::try_from(horizon_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000)
}

#[derive(Debug)]
pub(super) struct RealtimeProbabilityContext {
    pub(super) fair: FairProbabilityContext,
    pub(super) flow_state: String,
    pub(super) cvd_trend: String,
    pub(super) depth_pressure: String,
    pub(super) vp_position: String,
    pub(super) market_regime: String,
    pub(super) execution_grade: bool,
    pub(super) price_change_60s_bps: Option<f64>,
    pub(super) price_change_300s_bps: Option<f64>,
}

pub(super) fn probability_context(
    decision: &MarketDecision,
    alpha_rule_id: String,
) -> RealtimeProbabilityContext {
    let payload = decision
        .liquidity_context
        .as_ref()
        .map(|snapshot| &snapshot.snapshot);
    let monitor = payload.and_then(|payload| {
        payload
            .liquidity_map
            .monitor
            .as_ref()
            .or(payload.monitor.as_ref())
    });
    let flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let flow_state = flow
        .map(|flow| flow.multi_window_flow_state)
        .unwrap_or(MultiWindowFlowState::Unavailable);
    let cvd = flow
        .map(|flow| flow.cvd_trend)
        .unwrap_or(CvdTrend::Unavailable);
    let depth = monitor
        .map(|monitor| monitor.depth_pressure)
        .unwrap_or(DepthPressure::Unavailable);
    let vp = monitor
        .and_then(|monitor| {
            monitor
                .volume_profiles
                .iter()
                .find(|profile| profile.window_secs == 600)
                .or_else(|| monitor.volume_profiles.first())
        })
        .map(|profile| profile.current_position)
        .unwrap_or(VolumeProfilePosition::Unknown);
    let market_regime = format!("{:?}", decision.features.market_regime.regime);
    let flow_state = format!("{flow_state:?}");
    let cvd_trend = format!("{cvd:?}");
    let depth_pressure = format!("{depth:?}");
    let vp_position = format!("{vp:?}");
    RealtimeProbabilityContext {
        fair: FairProbabilityContext {
            alpha_rule_id,
            flow_state: flow_state.clone(),
            cvd_trend: cvd_trend.clone(),
            depth_pressure: depth_pressure.clone(),
            vp_position: vp_position.clone(),
            market_regime: market_regime.clone(),
        },
        flow_state,
        cvd_trend,
        depth_pressure,
        vp_position,
        market_regime,
        execution_grade: payload.is_some_and(|payload| {
            payload.is_execution_grade && payload.latency.is_execution_grade
        }),
        price_change_60s_bps: flow.and_then(|flow| flow.price_change_60s_bps),
        price_change_300s_bps: flow.and_then(|flow| {
            flow.flow_windows
                .iter()
                .find(|window| window.window_secs == 300)
                .and_then(|window| window.price_change_bps)
        }),
    }
}

pub(super) fn load_alpha_fair_history(
    path: &Path,
) -> anyhow::Result<Vec<SettledProbabilityObservation>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let records = trading_infra::alpha_context_markout::load_alpha_context_markouts_csv(path)?;
    Ok(records
        .into_iter()
        .filter(|record| record.horizon_sec == SETTLEMENT_HORIZON_SECS)
        .filter_map(|record| {
            let signal_ts_ms = parse_time_ms(&record.sample_time)?;
            let settlement_horizon_ms = i64::try_from(SETTLEMENT_HORIZON_SECS)
                .unwrap_or(i64::MAX)
                .saturating_mul(1_000);
            let settled_ts_ms = signal_ts_ms
                .saturating_add(settlement_horizon_ms)
                .saturating_add(record.markout_lag_ms.unwrap_or_default().max(0));
            let up_win = if matches!(record.alpha_direction.as_str(), "Long" | "偏多") {
                record.win
            } else if matches!(record.alpha_direction.as_str(), "Short" | "偏空") {
                !record.win
            } else {
                return None;
            };
            Some(SettledProbabilityObservation {
                event_cluster_id: format!(
                    "{}:{}",
                    signal_ts_ms.div_euclid(settlement_horizon_ms),
                    record.alpha_rule_id
                ),
                signal_ts_ms,
                settled_ts_ms,
                up_win,
                alpha_rule_id: record.alpha_rule_id,
                flow_state: record.flow_state,
                cvd_trend: record.cvd_trend,
                depth_pressure: record.depth_pressure,
                vp_position: record.vp_10m_position,
                market_regime: record.pre_strategy_state,
            })
        })
        .collect())
}

type RestoredHistory = (
    Vec<SettledProbabilityObservation>,
    Vec<ConsensusCalibrationObservation>,
    HashSet<String>,
);

pub(super) fn load_cross_market_history(path: &Path) -> anyhow::Result<RestoredHistory> {
    if !path.exists() {
        return Ok((Vec::new(), Vec::new(), HashSet::new()));
    }
    let file = fs::File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok((Vec::new(), Vec::new(), HashSet::new()));
    };
    let columns = parse_line(&header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let mut fair = Vec::new();
    let mut consensus = Vec::new();
    let mut clusters = HashSet::new();
    for line in lines {
        let fields = parse_line(&line?);
        let get = |name: &str| -> Option<&str> {
            indexes
                .get(name)
                .and_then(|index| fields.get(*index))
                .map(String::as_str)
        };
        if get("schema_version") != Some(SIGNAL_SCHEMA)
            || get("settlement_price_source") != Some("AggTradeLast")
            || get("settlement_price_protocol")
                != Some(crate::event_contract::SETTLEMENT_PRICE_PROTOCOL)
            || get("timely") != Some("true")
            || !matches!(get("outcome"), Some("WIN" | "LOSS"))
        {
            continue;
        }
        let Some((cluster, signal_ts_ms, settled_ts_ms, up_win, raw_probability)) = (|| {
            Some((
                get("event_cluster_id")?.to_string(),
                parse_time_ms(get("signal_time")?)?,
                parse_time_ms(get("actual_markout_time")?)?,
                get("up_win")?.parse().ok()?,
                get("raw_market_up_probability")?.parse().ok()?,
            ))
        })() else {
            continue;
        };
        let Some((
            alpha_rule_id,
            flow_state,
            cvd_trend,
            depth_pressure,
            vp_position,
            market_regime,
        )) = (|| {
            Some((
                get("alpha_rule_id")?.to_string(),
                get("flow_state")?.to_string(),
                get("cvd_trend")?.to_string(),
                get("depth_pressure")?.to_string(),
                get("vp_position")?.to_string(),
                get("market_regime")?.to_string(),
            ))
        })()
        else {
            continue;
        };
        clusters.insert(cluster.clone());
        consensus.push(ConsensusCalibrationObservation {
            event_cluster_id: cluster.clone(),
            settled_ts_ms,
            raw_up_probability: raw_probability,
            up_win,
        });
        fair.push(SettledProbabilityObservation {
            event_cluster_id: cluster,
            signal_ts_ms,
            settled_ts_ms,
            up_win,
            alpha_rule_id,
            flow_state,
            cvd_trend,
            depth_pressure,
            vp_position,
            market_regime,
        });
    }
    Ok((fair, consensus, clusters))
}

pub(super) fn format_guidance(
    decision: &CrossMarketDecision,
    raw_market_up: f64,
    fair: &crate::alpha::ProbabilityEstimate,
    calibration_samples: usize,
) -> String {
    let body = format!(
        "状态={:?} | 指导={:?} | Poly原始多={:.1}% | 公平多={:.1}% | edge={:+.3} | EV={:+.3}R | 校准样本={} | 公平样本={}",
        decision.state,
        decision.action,
        raw_market_up * 100.0,
        fair.up_probability * 100.0,
        decision.edge,
        decision.expectancy_r,
        calibration_samples,
        fair.independent_samples,
    );
    let directional_candidate = decision.edge > 0.0
        && decision.direction.is_some()
        && matches!(
            decision.action,
            CrossMarketAction::Long | CrossMarketAction::Short
        );
    if !directional_candidate {
        return format!("[XPA-10M] {body}");
    }
    format!(
        "+-- [候选信号][XPA-10M] -----------------------------+\n\
         | 指导={:?} | 执行=NO\n\
         | Poly原始多={:.1}% | 公平多={:.1}%\n\
         | edge={:+.3} | EV={:+.3}R\n\
         | 研究指导，不下单\n\
         +----------------------------------------------------+",
        decision.action,
        raw_market_up * 100.0,
        fair.up_probability * 100.0,
        decision.edge,
        decision.expectancy_r,
    )
}

pub(super) fn parse_time_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
}

pub(super) fn format_time_ms(value: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(value)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub(super) fn optional_f64(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.8}")).unwrap_or_default()
}

pub(super) fn latest_quote_as_of<'a>(
    snapshot: &'a LatestQuoteSnapshotV1,
    asset_id: &str,
    sample_ts_ms: i64,
    max_age_ms: i64,
) -> Option<&'a LatestQuoteV1> {
    snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id)
        .filter(|quote| quote.event_at_ms <= sample_ts_ms)
        .filter(|quote| sample_ts_ms.saturating_sub(quote.event_at_ms) <= max_age_ms.max(0))
        .max_by_key(|quote| (quote.event_at_ms, quote.received_at_ms))
}

pub(super) fn build_directional_quotes(
    assets: &[PolymarketAssetConfig],
    snapshot: &LatestQuoteSnapshotV1,
    sample_ts_ms: i64,
    max_age_ms: i64,
) -> Vec<DirectionalContractQuote> {
    let mut groups =
        BTreeMap::<(String, Option<i64>, Option<u64>), Vec<&PolymarketAssetConfig>>::new();
    for asset in assets.iter().filter(|asset| {
        asset.contract_kind == PolymarketContractKind::Directional
            || asset.supports_direction.is_some()
    }) {
        groups
            .entry((
                asset.market_key.clone(),
                asset.contract_end_time_ms,
                asset.contract_horizon_secs,
            ))
            .or_default()
            .push(asset);
    }
    groups
        .into_values()
        .filter_map(|group| {
            let up_asset = group
                .iter()
                .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))?;
            let down_asset = group
                .iter()
                .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short))?;
            let up = latest_quote_as_of(snapshot, &up_asset.asset_id, sample_ts_ms, max_age_ms)?;
            let down =
                latest_quote_as_of(snapshot, &down_asset.asset_id, sample_ts_ms, max_age_ms)?;
            let end_ms = up_asset.contract_end_time_ms?;
            let remaining_secs = end_ms.saturating_sub(sample_ts_ms).div_euclid(1_000);
            if remaining_secs <= 0 {
                return None;
            }
            Some(DirectionalContractQuote {
                horizon_secs: up_asset.contract_horizon_secs?,
                remaining_secs,
                up_probability: up.mid_probability?,
                down_probability: down.mid_probability?,
                probability_change_10s: quote_change(snapshot, &up_asset.asset_id, up, 10_000),
                probability_change_30s: quote_change(snapshot, &up_asset.asset_id, up, 30_000),
                fresh: true,
                spread: up.spread?.max(down.spread?),
            })
        })
        .collect()
}

pub(super) fn build_target_points(
    assets: &[PolymarketAssetConfig],
    snapshot: &LatestQuoteSnapshotV1,
    sample_ts_ms: i64,
    max_age_ms: i64,
) -> Vec<TargetProbabilityPoint> {
    assets
        .iter()
        .filter(|asset| asset.outcome_label.eq_ignore_ascii_case("yes"))
        .filter_map(|asset| {
            let kind = match asset.contract_kind {
                PolymarketContractKind::TerminalAbove => TargetProbabilityKind::TerminalAbove,
                PolymarketContractKind::TerminalBelow => TargetProbabilityKind::TerminalBelow,
                PolymarketContractKind::Touch => TargetProbabilityKind::Touch,
                _ => return None,
            };
            let quote = latest_quote_as_of(snapshot, &asset.asset_id, sample_ts_ms, max_age_ms)?;
            Some(TargetProbabilityPoint {
                kind,
                strike_price: asset.target_price?,
                yes_probability: quote.mid_probability?,
                remaining_secs: asset
                    .contract_end_time_ms?
                    .saturating_sub(sample_ts_ms)
                    .div_euclid(1_000),
            })
        })
        .filter(|point| point.remaining_secs > 0)
        .collect()
}

pub(super) fn quote_change(
    snapshot: &LatestQuoteSnapshotV1,
    asset_id: &str,
    current: &LatestQuoteV1,
    horizon_ms: i64,
) -> Option<f64> {
    let cutoff = current.event_at_ms.saturating_sub(horizon_ms);
    let previous = snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms <= cutoff)
        .max_by_key(|quote| quote.event_at_ms)?;
    if cutoff.saturating_sub(previous.event_at_ms) > 2_000 {
        return None;
    }
    Some(current.mid_probability? - previous.mid_probability?)
}

pub(super) fn build_order_book_evidence(
    execution_grade: bool,
    flow_state: &str,
    cvd_trend: &str,
    depth_pressure: &str,
    price_change_60s_bps: Option<f64>,
    price_change_300s_bps: Option<f64>,
) -> OrderBookEvidence {
    let direction = match (cvd_trend, depth_pressure) {
        ("Up", "BuyStrengthening") => MarketDirection::Long,
        ("Down", "SellStrengthening") => MarketDirection::Short,
        _ => MarketDirection::Range,
    };
    let price_60 = price_change_60s_bps.unwrap_or_default();
    let price_300 = price_change_300s_bps.unwrap_or_default();
    let price_aligned = match direction {
        MarketDirection::Long => price_60 > 0.0 && price_300 > 0.0,
        MarketDirection::Short => price_60 < 0.0 && price_300 < 0.0,
        MarketDirection::Range => false,
    };
    let absorption = matches!(flow_state, "AbsorbedFlow" | "AbsorptionConfirmed");
    let late_chase = matches!(flow_state, "LateChaseRisk" | "ExhaustedContinuation");
    let persistent = matches!(flow_state, "ValidContinuation" | "ContinuationFlow")
        && price_aligned
        && !absorption
        && !late_chase;
    OrderBookEvidence {
        execution_grade,
        direction,
        persistent,
        absorption,
        late_chase,
        price_change_bps: price_60,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct GuidanceSettlement {
    pub(in crate::app) target_markout_ts_ms: i64,
    pub(in crate::app) actual_markout_ts_ms: i64,
    pub(in crate::app) lag_ms: i64,
    pub(in crate::app) timely: bool,
    pub(in crate::app) outcome: Option<EventOutcome>,
    pub(in crate::app) up_win: Option<bool>,
    pub(in crate::app) guidance_win: Option<bool>,
    pub(in crate::app) event_result_r: Option<f64>,
}

pub(in crate::app) fn format_settlement_message(
    _action: CrossMarketAction,
    direction: MarketDirection,
    settlement: GuidanceSettlement,
) -> String {
    if !settlement.timely {
        return format!(
            "[观察结算] XPA-10M | {} | 方向={direction:?} | 结果=INVALID_LATE | lag={}ms",
            format_time_ms(settlement.actual_markout_ts_ms),
            settlement.lag_ms,
        );
    }
    let guidance_win = settlement
        .guidance_win
        .expect("timely XPA settlement has directional outcome");
    let event_result_r = settlement
        .event_result_r
        .expect("timely XPA settlement has event result");
    format!(
        "[观察结算] XPA-10M | {} | 方向={direction:?} | 结果={} | EV结果={:+.1}R | lag={}ms",
        format_time_ms(settlement.actual_markout_ts_ms),
        if guidance_win { "WIN" } else { "LOSS" },
        event_result_r,
        settlement.lag_ms,
    )
}

pub(in crate::app) fn classify_guidance_settlement(
    signal_ts_ms: i64,
    horizon_secs: u64,
    actual_markout_ts_ms: i64,
    entry_price: f64,
    settle_price: f64,
    direction: MarketDirection,
    max_lag_ms: i64,
) -> GuidanceSettlement {
    let target_markout_ts_ms = signal_ts_ms.saturating_add(
        i64::try_from(horizon_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000),
    );
    let lag_ms = actual_markout_ts_ms
        .saturating_sub(target_markout_ts_ms)
        .max(0);
    let timely = actual_markout_ts_ms >= target_markout_ts_ms && lag_ms <= max_lag_ms.max(0);
    let (outcome, up_win, guidance_win, event_result_r) = if timely {
        let up_outcome = crate::event_contract::up_contract_outcome(entry_price, settle_price);
        let directional_outcome =
            crate::event_contract::directional_outcome(direction, entry_price, settle_price);
        (
            Some(up_outcome),
            Some(up_outcome == EventOutcome::Win),
            Some(directional_outcome == EventOutcome::Win),
            Some(EventContractPayoff::standard().realized_r(directional_outcome)),
        )
    } else {
        (None, None, None, None)
    };
    GuidanceSettlement {
        target_markout_ts_ms,
        actual_markout_ts_ms,
        lag_ms,
        timely,
        outcome,
        up_win,
        guidance_win,
        event_result_r,
    }
}

pub(in crate::app) fn outcome_label(outcome: Option<EventOutcome>) -> &'static str {
    match outcome {
        Some(EventOutcome::Win) => "WIN",
        Some(EventOutcome::Loss) => "LOSS",
        Some(EventOutcome::Flat) => "FLAT",
        None => "INVALID_LATE",
    }
}

pub(in crate::app) fn settlement_fields(
    sample: &PendingGuidanceSample,
    settlement: GuidanceSettlement,
    settle_price: f64,
) -> Vec<String> {
    vec![
        SIGNAL_SCHEMA.into(),
        sample.signal_id.clone(),
        sample.event_cluster_id.clone(),
        format_time_ms(sample.signal_ts_ms),
        format_time_ms(settlement.target_markout_ts_ms),
        format_time_ms(settlement.actual_markout_ts_ms),
        "AggTradeLast".to_string(),
        crate::event_contract::SETTLEMENT_PRICE_PROTOCOL.to_string(),
        settlement.lag_ms.to_string(),
        settlement.timely.to_string(),
        outcome_label(settlement.outcome).to_string(),
        sample.horizon_secs.to_string(),
        sample.alpha_rule_id.clone(),
        format!("{:?}", sample.alpha_direction),
        format!("{:?}", sample.state),
        format!("{:?}", sample.action),
        format!("{:?}", sample.research_direction),
        format!("{:.2}", sample.entry_price),
        format!("{settle_price:.2}"),
        settlement
            .up_win
            .map(|value| value.to_string())
            .unwrap_or_default(),
        settlement
            .guidance_win
            .map(|value| value.to_string())
            .unwrap_or_default(),
        settlement
            .event_result_r
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        format!("{:.8}", sample.raw_market_up_probability),
        format!("{:.8}", sample.calibrated_market_up_probability),
        sample.market_calibration_samples.to_string(),
        format!("{:.8}", sample.fair_up_probability),
        sample.fair_samples.to_string(),
        sample.fair_backoff.clone(),
        format!("{:.8}", sample.edge),
        format!("{:.8}", sample.expectancy_r),
        sample.flow_state.clone(),
        sample.cvd_trend.clone(),
        sample.depth_pressure.clone(),
        sample.vp_position.clone(),
        sample.market_regime.clone(),
        sample.execution_grade.to_string(),
        sample.terminal_target_count.to_string(),
        sample.touch_target_count.to_string(),
        sample.terminal_ladder_monotone.to_string(),
        optional_f64(sample.nearest_upper_target_probability),
        optional_f64(sample.nearest_lower_target_probability),
        sample.blockers.join(";"),
    ]
}
