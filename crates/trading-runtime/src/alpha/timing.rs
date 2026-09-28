use serde::{Deserialize, Serialize};

use crate::types::{MarketDecision, MarketDirection};

use super::AlphaDecision;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaTimingAssessment {
    pub score: u32,
    pub state: AlphaTimingState,
    pub label: String,
    pub reasons: Vec<String>,
    pub hard_block: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlphaTimingState {
    EarlyCandidate,
    CandidateConfirmed,
    BestConfirmation,
    LateChase,
    ExtremeChase,
}

impl AlphaTimingState {
    pub fn label(self) -> &'static str {
        match self {
            AlphaTimingState::EarlyCandidate => "早期候选",
            AlphaTimingState::CandidateConfirmed => "候选确认",
            AlphaTimingState::BestConfirmation => "最佳确认",
            AlphaTimingState::LateChase => "偏晚追尾",
            AlphaTimingState::ExtremeChase => "极端追尾",
        }
    }
}

pub fn assess_alpha_timing(
    decision: &MarketDecision,
    alpha: &AlphaDecision,
) -> AlphaTimingAssessment {
    let mut score = 72_i32;
    let mut reasons = Vec::new();
    let mut early_points = 0_u32;
    let mut late_points = 0_u32;

    if decision.scan_minute <= 1 {
        early_points += 1;
        score -= 6;
        reasons.push(format!("窗口第{}分钟：偏早", decision.scan_minute));
    } else if (3..=7).contains(&decision.scan_minute) {
        score += 8;
        reasons.push(format!("窗口第{}分钟：确认区", decision.scan_minute));
    } else if decision.scan_minute >= 9 {
        late_points += 1;
        score -= 10;
        reasons.push(format!("窗口第{}分钟：临近结算", decision.scan_minute));
    }

    if let Some(position) = decision.features.kline_structure.position_in_range {
        match alpha.signal.direction {
            MarketDirection::Short => {
                if position < 0.0 {
                    late_points += 2;
                    score -= 22;
                    reasons.push(format!("价格跌出35K区间(position={position:.2})"));
                } else if position < 0.08 {
                    late_points += 1;
                    score -= 10;
                    reasons.push(format!("价格靠近35K下沿(position={position:.2})"));
                } else if position <= 0.45 {
                    score += 8;
                    reasons.push(format!("空头位置合适(position={position:.2})"));
                } else if position > 0.85 {
                    early_points += 1;
                    score -= 6;
                    reasons.push(format!("空头仍偏高位候选(position={position:.2})"));
                }
            }
            MarketDirection::Long => {
                if position > 1.0 {
                    late_points += 2;
                    score -= 22;
                    reasons.push(format!("价格突破35K区间上方(position={position:.2})"));
                } else if position > 0.92 {
                    late_points += 1;
                    score -= 10;
                    reasons.push(format!("价格靠近35K上沿(position={position:.2})"));
                } else if position >= 0.55 {
                    score += 8;
                    reasons.push(format!("多头位置合适(position={position:.2})"));
                } else if position < 0.15 {
                    early_points += 1;
                    score -= 6;
                    reasons.push(format!("多头仍偏低位候选(position={position:.2})"));
                }
            }
            MarketDirection::Range => {
                score -= 20;
                reasons.push("区间方向不适合时机评分".to_string());
            }
        }
    }

    let st_distance = match alpha.signal.direction {
        MarketDirection::Long => decision.features.supertrend_1m.distance_bps,
        MarketDirection::Short => decision.features.supertrend_1m.distance_bps,
        MarketDirection::Range => None,
    };
    if let Some(distance) = st_distance {
        if distance > 90.0 {
            late_points += 2;
            score -= 18;
            reasons.push(format!("1m Supertrend距离过远({distance:.1}bps)"));
        } else if distance > 60.0 {
            late_points += 1;
            score -= 9;
            reasons.push(format!("1m Supertrend距离偏远({distance:.1}bps)"));
        } else if (8.0..=45.0).contains(&distance) {
            score += 8;
            reasons.push(format!("1m Supertrend距离适中({distance:.1}bps)"));
        } else if distance < 8.0 {
            early_points += 1;
            score -= 5;
            reasons.push(format!("1m Supertrend距离过近({distance:.1}bps)"));
        }
    }

    if alpha.signal.direction == MarketDirection::Short {
        if let Some(flow) = decision
            .liquidity_context
            .as_ref()
            .and_then(|snapshot| {
                snapshot.snapshot.monitor.as_ref().or(snapshot
                    .snapshot
                    .liquidity_map
                    .monitor
                    .as_ref())
            })
            .and_then(|monitor| monitor.liquidation_flow.as_ref())
        {
            let net = flow.window_10m.net_long_minus_short_usdt;
            if flow.window_10m.long_liq_usdt >= 10_000_000.0 && net >= 5_000_000.0 {
                late_points += 2;
                score -= 22;
                reasons.push(format!(
                    "10m多爆极端({:.2}M)，警惕下杀尾端",
                    flow.window_10m.long_liq_usdt / 1_000_000.0
                ));
            } else if flow.window_10m.long_liq_usdt >= 3_000_000.0 && net >= 1_000_000.0 {
                late_points += 1;
                score -= 8;
                reasons.push(format!(
                    "10m多爆偏大({:.2}M)，追空需谨慎",
                    flow.window_10m.long_liq_usdt / 1_000_000.0
                ));
            }
        }
    }

    let hard_block = late_points >= 4;
    let state = if hard_block {
        AlphaTimingState::ExtremeChase
    } else if late_points >= 2 {
        AlphaTimingState::LateChase
    } else if early_points >= 2 {
        AlphaTimingState::EarlyCandidate
    } else if early_points == 1 {
        AlphaTimingState::CandidateConfirmed
    } else {
        AlphaTimingState::BestConfirmation
    };
    let score = score.clamp(0, 100) as u32;
    AlphaTimingAssessment {
        score,
        state,
        label: state.label().to_string(),
        reasons,
        hard_block,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        alpha::{
            AlphaExpectancyGrade, AlphaPositionPlan, AlphaRuleId, AlphaSignal, types::AlphaDecision,
        },
        liquidity::domain::types::{
            CurrentPriceSource, LiquidationFlowSummary, LiquidationWindowFlow, LiquidityMap,
            LiquidityStatus, MonitorSnapshot,
        },
        liquidity::service::contracts::{
            HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
            LiquiditySnapshotPayloadV1, MarketClockSnapshot,
        },
        types::{
            AlertSeverity, DataConfidence, DataHealth, DepthPressure, FeatureSnapshot,
            KlineStructureBias, KlineStructureSnapshot, MarketAdvice, MarketDirection, MarketGrade,
            MarketState, OiState, OrderBookStatus, SupertrendSnapshot,
        },
    };
    use chrono::Utc;

    #[test]
    fn timing_marks_mid_window_short_as_best_confirmation() {
        let decision = market_decision(5, 0.25, 28.0, None);
        let alpha = short_alpha_decision();

        let timing = assess_alpha_timing(&decision, &alpha);

        assert_eq!(timing.state, AlphaTimingState::BestConfirmation);
        assert!(timing.score >= 85);
        assert!(!timing.hard_block);
    }

    #[test]
    fn timing_marks_extreme_liquidation_and_far_supertrend_as_chase() {
        let decision = market_decision(1, 0.03, 105.0, Some(15_500_000.0));
        let alpha = short_alpha_decision();

        let timing = assess_alpha_timing(&decision, &alpha);

        assert_eq!(timing.state, AlphaTimingState::ExtremeChase);
        assert!(timing.hard_block);
        assert!(
            timing
                .reasons
                .iter()
                .any(|reason| reason.contains("10m多爆极端"))
        );
    }

    fn short_alpha_decision() -> AlphaDecision {
        AlphaDecision {
            signal: AlphaSignal {
                rule_id: AlphaRuleId::R2sHq,
                rule_label: AlphaRuleId::R2sHq.label().to_string(),
                direction: MarketDirection::Short,
                score: 88,
                expectancy_grade: AlphaExpectancyGrade::A,
                win_rate: 0.70,
                expectancy_r: 0.28,
                min_liquidity_score: 60,
                matched: true,
                reasons: Vec::new(),
            },
            liquidity: None,
            plan: Some(AlphaPositionPlan {
                entry_price: 100.0,
                entry_zone_low: 99.0,
                entry_zone_high: 101.0,
            }),
            shadow_only: true,
            execution_allowed: false,
            blockers: Vec::new(),
        }
    }

    fn market_decision(
        scan_minute: u32,
        position: f64,
        st_distance: f64,
        long_liq_10m: Option<f64>,
    ) -> MarketDecision {
        let now = Utc::now();
        let liquidity_context = long_liq_10m.map(|long_liq| LiquidityApiSnapshotV1 {
            agg_trade_transport: None,
            schema_version: "1".to_string(),
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map: LiquidityMap {
                    status: LiquidityStatus::Ready,
                    orderbook_status: OrderBookStatus::Ready,
                    current_price: 100.0,
                    current_price_source: CurrentPriceSource::AggTradeLast,
                    range_high: Some(101.0),
                    range_low: Some(99.0),
                    window_open: 100.0,
                    window_high: Some(101.0),
                    window_low: Some(99.0),
                    orderbook_summary: None,
                    above: Vec::new(),
                    below: Vec::new(),
                    structure_profiles: Vec::new(),
                    monitor: Some(MonitorSnapshot {
                        data_confidence: DataConfidence::High,
                        orderbook_age_ms: Some(50),
                        trade_flow: None,
                        tick_volume_profile: None,
                        volume_profiles: Vec::new(),
                        liquidation_flow: Some(LiquidationFlowSummary {
                            window_1m: LiquidationWindowFlow::default(),
                            window_5m: LiquidationWindowFlow::default(),
                            window_10m: LiquidationWindowFlow {
                                long_liq_usdt: long_liq,
                                short_liq_usdt: 0.0,
                                net_long_minus_short_usdt: long_liq,
                                event_count: 8,
                            },
                            largest_liq_usdt_5m: long_liq,
                            largest_liq_usdt_10m: long_liq,
                            last_side: Some("SELL".to_string()),
                            last_notional_usdt: Some(long_liq),
                            last_age_ms: Some(1_000),
                        }),
                        estimated_liquidation_map: None,
                        retail_crowding: None,
                        depth_bands: Vec::new(),
                        depth_pressure: DepthPressure::SellStrengthening,
                        wall_events: Vec::new(),
                    }),
                },
                monitor: None,
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status: OrderBookStatus::Ready,
                data_confidence: DataConfidence::High,
                latency: LiquidityLatencySnapshot {
                    depth: None,
                    agg_trade: None,
                    book_ticker: None,
                    freshest: None,
                    max_total_latency_ms: Some(100),
                    max_orderbook_age_ms: Some(50),
                    is_execution_grade: true,
                },
                market_clock: MarketClockSnapshot {
                    latest_exchange_event_time: Some(now),
                    latest_transaction_time: Some(now),
                    latest_local_received_at: Some(now),
                    engine_processed_at: now,
                    emitted_at: now,
                },
                closed_kline_health: Default::default(),
                recent_agg_trades: Vec::new(),
                depth_behavior: None,
                depth_behavior_health: Default::default(),
                open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
                ten_minute_pricing: None,
                signal_age_ms: Some(100),
                is_execution_grade: true,
            },
        });
        MarketDecision {
            ts: 1_000,
            window_start: 0,
            scan_minute,
            data_health: DataHealth::Ready,
            grade: MarketGrade::A,
            state: MarketState::TrendDown,
            direction: MarketDirection::Short,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Info,
            score: 85,
            oi_state: OiState::Unknown,
            reasons: Vec::new(),
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
            market_structure_context: None,
            liquidity_context,
            features: FeatureSnapshot {
                kline_structure: KlineStructureSnapshot {
                    ready: true,
                    bias: KlineStructureBias::Short,
                    position_in_range: Some(position),
                    ..KlineStructureSnapshot::default()
                },
                supertrend_1m: SupertrendSnapshot {
                    ready: true,
                    direction: MarketDirection::Short,
                    distance_bps: Some(st_distance),
                    ..SupertrendSnapshot::default()
                },
                ..FeatureSnapshot::default()
            },
        }
    }
}
